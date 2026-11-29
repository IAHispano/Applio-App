//! Model discovery, metadata and management without a Node API dependency.
use crate::{
    engine::NativeEngine,
    engine_runtime::EngineRuntime,
    metadata_cache::MetadataCache,
    process::ManagedProcess,
    processing_routes::{path_string, string, Error},
    uploads,
};
use anyhow::{bail, Context, Result};
use axum::{
    extract::{Path as RoutePath, Query, Request, State},
    http::StatusCode,
    routing::{delete, get, post},
    Json, Router,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct Models {
    engine: Arc<NativeEngine>,
    cache: MetadataCache,
}
pub fn router(engine: Arc<NativeEngine>) -> Router {
    Router::new()
        .route("/api/models", get(list))
        .route("/api/models/voices", get(voices))
        .route("/api/models/audios", get(audios))
        .route("/api/models/library", get(library))
        .route("/api/models/dashboard", get(dashboard))
        .route("/api/models/inspect", post(inspect))
        .route("/api/models/preload", post(preload))
        .route("/api/models/publish", post(publish))
        .route("/api/models/speakers", get(speakers))
        .route("/api/models/{name}", delete(remove))
        .with_state(Arc::new(Models {
            engine,
            cache: MetadataCache::default(),
        }))
}
fn visit_files(
    root: &Path,
    extensions: &[&str],
    visit: &mut impl FnMut(&Path, &OsStr),
) -> Result<()> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        if kind.is_dir() {
            let folder = name.to_string_lossy();
            let exporting = folder
                .get(..".onnx-export-".len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(".onnx-export-"));
            if !folder.eq_ignore_ascii_case(".onnx-cache") && !exporting {
                visit_files(&root.join(&name), extensions, visit)?;
            }
        } else if kind.is_file()
            && Path::new(&name)
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    extensions
                        .iter()
                        .any(|supported| extension.eq_ignore_ascii_case(supported))
                })
        {
            visit(root, &name);
        }
    }
    Ok(())
}
pub(crate) fn scan(root: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut all = Vec::new();
    visit_files(root, &["pth", "onnx", "index"], &mut |folder, name| {
        all.push(folder.join(name));
    })?;
    // Component ordering preserves the original sorted depth-first scan for index matching.
    all.sort_unstable();
    let (mut models, mut indexes) = (Vec::new(), Vec::new());
    for file in all {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        if file
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("index"))
        {
            if !name.contains("trained") {
                indexes.push(file);
            }
        } else if !name.starts_with("G_") && !name.starts_with("D_") {
            models.push(file);
        }
    }
    Ok((models, indexes))
}
pub(crate) fn scan_runtime(runtime: &EngineRuntime) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut seen_roots = std::collections::HashSet::new();
    let mut seen_files = std::collections::HashSet::new();
    let (mut models, mut indexes) = (Vec::new(), Vec::new());
    for root in [&runtime.models, &runtime.training, &runtime.logs] {
        let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if !seen_roots.insert(key) {
            continue;
        }
        let (found_models, found_indexes) = scan(root)?;
        for model in found_models {
            let key = std::fs::canonicalize(&model).unwrap_or_else(|_| model.clone());
            if seen_files.insert(key) {
                models.push(model);
            }
        }
        for index in found_indexes {
            let key = std::fs::canonicalize(&index).unwrap_or_else(|_| index.clone());
            if seen_files.insert(key) {
                indexes.push(index);
            }
        }
    }
    Ok((models, indexes))
}
fn visit_samples(runtime: &EngineRuntime, visit: &mut impl FnMut(&Path, &OsStr)) -> Result<()> {
    let mut seen_roots = std::collections::HashSet::new();
    let mut seen_files = std::collections::HashSet::new();
    let uploads =
        std::fs::canonicalize(&runtime.uploads).unwrap_or_else(|_| runtime.uploads.clone());
    let legacy = runtime.data.join("assets/audios");
    for root in [&runtime.outputs, &legacy] {
        let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if !seen_roots.insert(key) {
            continue;
        }
        visit_files(root, uploads::AUDIO_EXTENSIONS, &mut |folder, name| {
            let folder_canon =
                std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
            if folder_canon == uploads || folder_canon.starts_with(&uploads) {
                return;
            }
            if folder
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case("_uploads"))
            {
                return;
            }
            let full = folder.join(name);
            let file_key = std::fs::canonicalize(&full).unwrap_or_else(|_| full);
            if seen_files.insert(file_key) {
                visit(folder, name);
            }
        })?;
    }
    Ok(())
}

fn sample_paths(runtime: &EngineRuntime) -> Result<Vec<String>> {
    let mut audios = Vec::new();
    visit_samples(runtime, &mut |folder, name| {
        audios.push(runtime.model_relative(&folder.join(name)));
    })?;
    audios.sort_unstable();
    Ok(audios)
}

async fn list(State(state): State<Arc<Models>>) -> Result<Json<Value>, Error> {
    let runtime = state.engine.runtime.clone();
    tokio::task::spawn_blocking(move || -> Result<Json<Value>> {
        let VoiceLists { models, indexes } = voice_lists(&runtime)?;
        let audios = sample_paths(&runtime)?;
        Ok(Json(
            json!({"models":models,"indexes":indexes,"audios":audios,"root":runtime.data}),
        ))
    })
    .await
    .map_err(Error::internal)?
    .map_err(Error::internal)
}

fn relative_paths(runtime: &EngineRuntime, paths: Vec<PathBuf>) -> Vec<String> {
    let mut paths: Vec<_> = paths
        .iter()
        .map(|path| runtime.model_relative(path))
        .collect();
    paths.sort_unstable();
    paths
}

#[derive(Serialize)]
struct VoiceLists {
    models: Vec<String>,
    indexes: Vec<String>,
}

fn voice_lists(runtime: &EngineRuntime) -> Result<VoiceLists> {
    let (models, indexes) = scan_runtime(runtime)?;
    Ok(VoiceLists {
        models: relative_paths(runtime, models),
        indexes: relative_paths(runtime, indexes),
    })
}

async fn voices(State(state): State<Arc<Models>>) -> Result<Json<VoiceLists>, Error> {
    let runtime = state.engine.runtime.clone();
    tokio::task::spawn_blocking(move || voice_lists(&runtime))
        .await
        .map_err(Error::internal)?
        .map(Json)
        .map_err(Error::internal)
}

#[derive(Serialize)]
struct SampleList {
    audios: Vec<String>,
}

async fn audios(State(state): State<Arc<Models>>) -> Result<Json<SampleList>, Error> {
    let runtime = state.engine.runtime.clone();
    tokio::task::spawn_blocking(move || -> Result<SampleList> {
        Ok(SampleList {
            audios: sample_paths(&runtime)?,
        })
    })
    .await
    .map_err(Error::internal)?
    .map(Json)
    .map_err(Error::internal)
}
#[derive(Serialize)]
struct ModelLibrary {
    models: Vec<LibraryModel>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelDashboard {
    model_count: usize,
    audio_count: usize,
    recent_models: Vec<LibraryModel>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryModel {
    id: String,
    name: String,
    pth_path: String,
    pth_size: u64,
    index_path: Option<String>,
    index_size: Option<u64>,
    modified_at: String,
    folder: String,
}

struct LibraryIndex<'a> {
    path: &'a Path,
    folded_stem: String,
    details: Option<(String, u64)>,
}

impl LibraryIndex<'_> {
    fn details(&mut self, runtime: &EngineRuntime) -> Result<(String, u64)> {
        let details = match &self.details {
            Some(details) => details,
            None => self.details.insert((
                runtime.model_relative(self.path),
                self.path.metadata()?.len(),
            )),
        };
        Ok(details.clone())
    }
}

fn library_models(
    runtime: &EngineRuntime,
    models: Vec<PathBuf>,
    indexes: &[PathBuf],
    limit: usize,
) -> Result<Vec<LibraryModel>> {
    let mut models = models
        .into_iter()
        .map(|model| {
            let metadata = model.metadata()?;
            let modified_at = chrono::DateTime::<chrono::Utc>::from(metadata.modified()?);
            Ok((model, metadata.len(), modified_at))
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    // Keep scan order for modification times that display as the same millisecond.
    models.sort_by_key(|(_, _, modified_at)| std::cmp::Reverse(modified_at.timestamp_millis()));
    models.truncate(limit);

    let mut first_index_by_folder = HashMap::new();
    let mut candidates: Vec<_> = indexes
        .iter()
        .enumerate()
        .map(|(position, path)| {
            first_index_by_folder
                .entry(path.parent())
                .or_insert(position);
            LibraryIndex {
                path,
                folded_stem: path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
                details: None,
            }
        })
        .collect();

    let mut results = Vec::with_capacity(models.len());
    for (model, pth_size, modified_at) in models {
        let name = model.file_stem().unwrap_or_default().to_string_lossy();
        let folded_stem = name.to_lowercase();
        let parent = model.parent();
        let first_local = first_index_by_folder
            .get(&parent)
            .copied()
            .unwrap_or(candidates.len());
        // The scan's first match wins. A name match in an earlier folder can
        // take precedence over the first index in the model's own folder.
        let position = candidates[..first_local]
            .iter()
            .position(|index| {
                index.folded_stem.contains(&folded_stem) || folded_stem.contains(&index.folded_stem)
            })
            .unwrap_or(first_local);
        let (index_path, index_size) = candidates
            .get_mut(position)
            .map(|index| index.details(runtime))
            .transpose()?
            .unzip();
        let relative = runtime.model_relative(&model);
        let parent = parent.context("Model has no parent folder")?;
        let folder = [&runtime.models, &runtime.training, &runtime.logs]
            .into_iter()
            .find_map(|root| parent.strip_prefix(root).ok())
            .unwrap_or(parent)
            .to_string_lossy()
            .replace('\\', "/");
        results.push(LibraryModel {
            id: relative.clone(),
            name: name.into_owned(),
            pth_path: relative,
            pth_size,
            index_path,
            index_size,
            modified_at: modified_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            folder: if folder.is_empty() {
                "root".into()
            } else {
                folder
            },
        });
    }
    Ok(results)
}

fn model_library(runtime: &EngineRuntime) -> Result<ModelLibrary> {
    let (models, indexes) = scan_runtime(runtime)?;
    let limit = models.len();
    Ok(ModelLibrary {
        models: library_models(runtime, models, &indexes, limit)?,
    })
}

fn model_dashboard(runtime: &EngineRuntime) -> Result<ModelDashboard> {
    let (models, indexes) = scan_runtime(runtime)?;
    let mut audio_count = 0;
    visit_samples(runtime, &mut |_, _| audio_count += 1)?;
    Ok(ModelDashboard {
        model_count: models.len(),
        audio_count,
        recent_models: library_models(runtime, models, &indexes, 4)?,
    })
}

async fn dashboard(State(state): State<Arc<Models>>) -> Result<Json<ModelDashboard>, Error> {
    let runtime = state.engine.runtime.clone();
    tokio::task::spawn_blocking(move || model_dashboard(&runtime))
        .await
        .map_err(Error::internal)?
        .map(Json)
        .map_err(Error::internal)
}

async fn library(State(state): State<Arc<Models>>) -> Result<Json<ModelLibrary>, Error> {
    let runtime = state.engine.runtime.clone();
    tokio::task::spawn_blocking(move || model_library(&runtime))
        .await
        .map_err(Error::internal)?
        .map(Json)
        .map_err(Error::internal)
}
fn model_path(runtime: &EngineRuntime, value: &str) -> Result<PathBuf, Error> {
    if value.is_empty() {
        return Err(Error::input("pthPath is required"));
    }
    let path = runtime.resolve_user_path(value).map_err(|error| {
        if Path::new(value).is_absolute() && !Path::new(value).exists() {
            Error(
                StatusCode::NOT_FOUND,
                json!({"error":format!("File not found: {value}")}),
            )
        } else {
            Error::input(error)
        }
    })?;
    if !path.is_file() {
        return Err(Error(
            StatusCode::NOT_FOUND,
            json!({"error":format!("File not found: {value}")}),
        ));
    }
    Ok(path)
}
async fn metadata(state: &Models, path: &Path) -> Result<(Value, bool)> {
    state
        .cache
        .get(path, || async {
            let engine = &state.engine;
            let shutdown = engine.cancellation_token();
            let id = format!("inspect-{}", Uuid::new_v4());
            loop {
                let token = shutdown.child_token();
                let Some(lease) = engine.scheduler.acquire_background_gpu(&id, &token).await?
                else {
                    if shutdown.is_cancelled() {
                        bail!("Applio is shutting down");
                    }
                    continue;
                };
                let result: Result<Value> = async {
                    let value = match engine
                        .worker
                        .request(
                            json!({"command":"inspect_model","pthPath":path}),
                            &token,
                            |_| {},
                        )
                        .await
                    {
                        Ok(response) => response["metadata"].clone(),
                        Err(error) => {
                            if token.is_cancelled() {
                                bail!("Applio is shutting down");
                            }
                            engine.worker.stop().await?;
                            let spec = engine.runtime.python_command([
                                "-c",
                                INSPECT_CODE,
                                &path_string(path),
                            ])?;
                            let result = ManagedProcess::run(&spec, &token, |_, _| {}).await?;
                            result.ensure_success().with_context(|| {
                                format!("Checkpoint reader fallback after {error}")
                            })?;
                            let json = result
                                .stdout
                                .lines()
                                .rev()
                                .find_map(|line| {
                                    line.split_once("APPLIO_JSON:").map(|(_, json)| json)
                                })
                                .context("Checkpoint reader did not report metadata")?;
                            serde_json::from_str(json)?
                        }
                    };
                    Ok(value)
                }
                .await;
                drop(lease);
                if token.is_cancelled() && !shutdown.is_cancelled() {
                    // Let the requested action finish admission before retrying
                    // this optional read; foreground GPU work stays ahead.
                    tokio::select! {
                        _ = shutdown.cancelled() => bail!("Applio is shutting down"),
                        _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {},
                    }
                    continue;
                }
                let value = result?;
                if !value.is_object() {
                    bail!("Checkpoint reader returned invalid metadata");
                }
                return Ok(value);
            }
        })
        .await
}
fn inspection_error(error: anyhow::Error, speakers: bool) -> Error {
    let message = format!("{error:#}");
    if let Some((_, detail)) = message.split_once("LOAD_FAILED:") {
        let limit = if speakers { 300 } else { 500 };
        let detail: String = detail.trim().chars().take(limit).collect();
        let prefix = if speakers {
            "Could not read checkpoint"
        } else {
            "Could not read checkpoint (file may be corrupted or not an RVC checkpoint)"
        };
        Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({"error":format!("{prefix}: {detail}")}),
        )
    } else {
        Error::internal(message)
    }
}
async fn inspect(State(state): State<Arc<Models>>, request: Request) -> Result<Json<Value>, Error> {
    let input = uploads::parse(request, &state.engine.runtime.uploads, &[]).await?;
    let path = model_path(&state.engine.runtime, &string(&input.body, "pthPath"))?;
    let (metadata, cached) = metadata(&state, &path)
        .await
        .map_err(|error| inspection_error(error, false))?;
    Ok(Json(json!({"ok":true,"metadata":metadata,"cached":cached})))
}
async fn speakers(
    State(state): State<Arc<Models>>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Error> {
    let value = query
        .get("pthPath")
        .filter(|value| !value.is_empty())
        .context("Provide 'pthPath'.")?;
    let path = model_path(&state.engine.runtime, value)?;
    let (metadata, _) = metadata(&state, &path)
        .await
        .map_err(|error| inspection_error(error, true))?;
    let count = match &metadata["speakers_id"] {
        Value::Number(value) => value.as_f64().unwrap_or_default(),
        Value::String(value) => value.trim().parse::<f64>().unwrap_or_default(),
        Value::Bool(true) => 1.0,
        _ => 0.0,
    };
    let count = if count.is_nan() { 0.0 } else { count.trunc() };
    if !count.is_finite() || count.abs() > 9_007_199_254_740_991.0 || count > 65536.0 {
        return Err(Error::internal("Invalid speaker count in checkpoint"));
    }
    let ids: Vec<_> = if count > 0.0 {
        (0..count as u32).collect()
    } else {
        vec![0]
    };
    Ok(Json(json!({"speakers":ids})))
}
async fn preload(State(state): State<Arc<Models>>, request: Request) -> Result<Json<Value>, Error> {
    let input = uploads::parse(request, &state.engine.runtime.uploads, &[]).await?;
    let path = model_path(&state.engine.runtime, &string(&input.body, "pthPath"))?;
    let sid = match input.body.get("sid") {
        None | Some(Value::Null) => Some(0.0),
        Some(Value::Number(value)) => value.as_f64(),
        Some(Value::String(value)) => {
            if value.trim().is_empty() {
                Some(0.0)
            } else {
                value.trim().parse().ok()
            }
        }
        Some(Value::Bool(value)) => Some(if *value { 1.0 } else { 0.0 }),
        _ => None,
    };
    let sid = sid
        .filter(|sid| sid.is_finite() && sid.fract() == 0.0)
        .ok_or_else(|| Error::input("pthPath is required"))?;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    // Optional background conversion that warms the rest of the pipeline:
    // embedder, F0 models, retrieval index and the device kernels.
    let wants_prime = input
        .body
        .get("prime")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let prime_params = input
        .body
        .get("params")
        .filter(|_| wants_prime)
        .cloned()
        .filter(Value::is_object);
    let engine = state.engine.clone();
    let id = format!("preload-{}", Uuid::new_v4());
    let token = engine.cancellation_token();
    if let Some(lease) = engine.scheduler.try_background_gpu(&id, &token) {
        let background = engine.clone();
        engine
            .spawn_background(async move {
                let _lease = lease;
                let loaded = background
                    .worker
                    .request(
                        json!({"command":"preload_model","pthPath":path,"sid":sid}),
                        &token,
                        |_| {},
                    )
                    .await;
                if let Err(error) = loaded {
                    if !token.is_cancelled() {
                        eprintln!("Model preload: {error}");
                    }
                    return;
                }
                let Some(params) = prime_params else {
                    return;
                };
                if let Err(error) = warm_pipeline(&background, params, path, sid, &token).await {
                    if !token.is_cancelled() {
                        eprintln!("Model prime: {error}");
                    }
                }
            })
            .await
            .map_err(Error::internal)?;
    }
    Ok(Json(json!({"ok":true,"preloading":name})))
}
async fn warm_pipeline(
    engine: &Arc<NativeEngine>,
    mut params: Value,
    path: PathBuf,
    sid: f64,
    token: &CancellationToken,
) -> Result<()> {
    params["pthPath"] = json!(path_string(&path));
    params["sid"] = json!(sid);
    // The output is discarded; never pay for format conversion.
    params["exportFormat"] = json!("WAV");
    let index = params
        .get("indexPath")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !index.is_empty() {
        params["indexPath"] = match engine.runtime.require_file(&index) {
            Ok(resolved) => json!(path_string(&resolved)),
            Err(_) => json!(""),
        };
    }
    let input = prime_audio()?;
    let output = std::env::temp_dir().join(format!("applio-prime-{}.wav", Uuid::new_v4()));
    let result = engine
        .worker
        .request(
            json!({
                "command": "infer",
                "params": params,
                "inputPath": path_string(&input),
                "outputPath": path_string(&output),
            }),
            token,
            |_| {},
        )
        .await;
    let _ = std::fs::remove_file(&output);
    result.map(|_| ())
}
/// One second of a quiet 16 kHz tone that exercises the full conversion path.
fn prime_audio() -> Result<PathBuf> {
    let path = std::env::temp_dir().join("applio-prime-input.wav");
    if std::fs::metadata(&path)
        .map(|meta| meta.len() > 44)
        .unwrap_or(false)
    {
        return Ok(path);
    }
    const SAMPLE_RATE: u32 = 16_000;
    const SAMPLES: u32 = SAMPLE_RATE;
    let data_len = SAMPLES * 2;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for n in 0..SAMPLES {
        let phase = 2.0 * std::f64::consts::PI * 220.0 * f64::from(n) / f64::from(SAMPLE_RATE);
        let sample = (0.2 * phase.sin() * 32767.0) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(&path, bytes).with_context(|| format!("Write {}", path.display()))?;
    Ok(path)
}
fn delete_path(root_dir: &Path, name: impl AsRef<Path>) -> Result<PathBuf> {
    let name = name.as_ref();
    if name.as_os_str().is_empty()
        || name
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        bail!("Invalid model path: escapes models directory");
    }
    let root = std::fs::canonicalize(root_dir)?;
    let candidate = root_dir.join(name);
    // Check the lexical path before following links, then check the resolved
    // path too. Deletes are confined to the selected storage directory.
    let mut lexical = PathBuf::new();
    for part in candidate.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            part => lexical.push(part.as_os_str()),
        }
    }
    let mut lexical_root = PathBuf::new();
    for part in root_dir.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical_root.pop();
            }
            part => lexical_root.push(part.as_os_str()),
        }
    }
    if lexical == lexical_root || !lexical.starts_with(&lexical_root) {
        bail!("Invalid model path: escapes models directory");
    }
    if candidate.exists() {
        let resolved = std::fs::canonicalize(&candidate)?;
        if resolved == root || !resolved.starts_with(&root) {
            bail!("Invalid model path: escapes models directory");
        }
    }
    Ok(candidate)
}
fn is_model_checkpoint(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension.to_lowercase().as_str(), "pth" | "onnx"))
        && !name.starts_with("G_")
        && !name.starts_with("D_")
}
fn prune_model_directory(directory: &Path) -> Result<()> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries.collect::<std::io::Result<Vec<_>>>()?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if entries.iter().any(|entry| {
        entry.file_type().is_ok_and(|kind| kind.is_file()) && is_model_checkpoint(&entry.path())
    }) {
        return Ok(());
    }
    // Indexes are shared by all checkpoints in a training folder, so keep them
    // until the last inference model is gone.
    for entry in &entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("index"))
            && !name.contains("trained")
        {
            std::fs::remove_file(path)?;
        }
    }
    if std::fs::read_dir(directory)?.next().is_none() {
        std::fs::remove_dir(directory)?;
    }
    Ok(())
}
fn remove_model_file(logs: &Path, target: &Path) -> Result<()> {
    std::fs::remove_file(target)?;
    if let Some(parent) = target.parent().filter(|parent| *parent != logs) {
        prune_model_directory(parent)?;
    }
    Ok(())
}
fn remove_target(logs: &Path, target: &Path) -> Result<(), Error> {
    // Folders contain every checkpoint from a training run. Only remove the
    // file the user selected.
    if target.is_dir() {
        return Err(Error::input(
            "Select a model checkpoint to delete, not a folder",
        ));
    }
    remove_model_file(logs, target).map_err(Error::internal)
}
fn delete_target(runtime: &EngineRuntime, name: &str) -> Result<(PathBuf, PathBuf)> {
    let trimmed = crate::storage_paths::trim_logical_input(name);
    if Path::new(trimmed).is_absolute() {
        for root in [&runtime.models, &runtime.training, &runtime.logs] {
            if let Ok(target) = delete_path(root, trimmed) {
                return Ok((root.clone(), target));
            }
        }
        bail!("Invalid model path: escapes models directory");
    }
    let crate::storage_paths::LogicalPath { root, relative } =
        crate::storage_paths::parse_logical_path(name).map_err(|err| anyhow::anyhow!(err))?;
    if relative.as_os_str().is_empty() {
        bail!("Invalid model path: missing file path");
    }
    match root {
        Some(crate::storage_paths::StorageRoot::Models) => Ok((
            runtime.models.clone(),
            delete_path(&runtime.models, &relative)?,
        )),
        Some(crate::storage_paths::StorageRoot::Training) => Ok((
            runtime.training.clone(),
            delete_path(&runtime.training, &relative)?,
        )),
        Some(crate::storage_paths::StorageRoot::Logs) => {
            for candidate_root in [&runtime.logs, &runtime.models, &runtime.training] {
                let candidate = delete_path(candidate_root, &relative)?;
                if candidate.exists() {
                    return Ok((candidate_root.clone(), candidate));
                }
            }
            Ok((runtime.logs.clone(), delete_path(&runtime.logs, &relative)?))
        }
        None => {
            for candidate_root in [&runtime.models, &runtime.training, &runtime.logs] {
                let candidate = delete_path(candidate_root, &relative)?;
                if candidate.exists() {
                    return Ok((candidate_root.clone(), candidate));
                }
            }
            Ok((
                runtime.models.clone(),
                delete_path(&runtime.models, &relative)?,
            ))
        }
        Some(
            crate::storage_paths::StorageRoot::Weights
            | crate::storage_paths::StorageRoot::Outputs
            | crate::storage_paths::StorageRoot::LegacyAudios
            | crate::storage_paths::StorageRoot::LegacyEngineModels,
        ) => bail!("Invalid model path: must be under models/, training/, or logs/"),
    }
}
async fn remove(
    State(state): State<Arc<Models>>,
    RoutePath(name): RoutePath<String>,
) -> Result<Json<Value>, Error> {
    let runtime = state.engine.runtime.clone();
    let (_, target) = delete_target(&runtime, &name)?;
    let removed = target.clone();
    let display = name.clone();
    tokio::task::spawn_blocking(move || -> Result<(), Error> {
        if !target.exists() {
            return Err(Error(
                StatusCode::NOT_FOUND,
                json!({"error":format!("Model not found: {display}")}),
            ));
        }
        // Recheck immediately before removing anything.
        let (root, target) = delete_target(&runtime, &path_string(&target))?;
        remove_target(&root, &target)?;
        Ok(())
    })
    .await
    .map_err(Error::internal)??;
    state.cache.invalidate(&removed);
    Ok(Json(json!({"ok":true,"message":format!("Deleted {name}")})))
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PublishResponse {
    ok: bool,
    pth_path: String,
    index_path: Option<String>,
}

fn validate_folder_name(raw: &str, field: &str) -> Result<String, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::input(format!("{field} is required")));
    }
    let mut components = Path::new(trimmed).components();
    if trimmed.contains(['/', '\\', ':', '\0'])
        || !matches!(components.next(), Some(Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(Error::input(format!("Invalid {field}")));
    }
    Ok(trimmed.to_owned())
}

fn confined_file_in_folder(root: &Path, folder_name: &str, candidate: &Path) -> Result<bool> {
    if !root.exists() {
        return Ok(false);
    }
    let meta = match std::fs::symlink_metadata(candidate) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(false);
    }
    let folder = root.join(folder_name);
    let folder_meta = match std::fs::symlink_metadata(&folder) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if folder_meta.file_type().is_symlink() || !folder_meta.is_dir() {
        return Ok(false);
    }
    let canon_root = std::fs::canonicalize(root)?;
    let canon_folder = std::fs::canonicalize(&folder)?;
    let canon_file = std::fs::canonicalize(candidate)?;
    Ok(canon_folder.starts_with(&canon_root) && canon_file.starts_with(&canon_folder))
}

fn resolve_publish_pth(
    runtime: &EngineRuntime,
    model_name: &str,
    pth_path: Option<&str>,
) -> Result<(PathBuf, PathBuf), Error> {
    let source_roots = [&runtime.training, &runtime.logs];
    let Some(raw) = pth_path.map(str::trim).filter(|value| !value.is_empty()) else {
        for root in source_roots {
            let folder = root.join(model_name);
            if !folder.is_dir() {
                continue;
            }
            if let Some(best) = crate::training_artifacts::best_checkpoint(&folder, model_name)
                .map_err(Error::internal)?
            {
                if confined_file_in_folder(root, model_name, &best).map_err(Error::internal)? {
                    return Ok((root.clone(), best));
                }
            }
        }
        return Err(Error(
            StatusCode::NOT_FOUND,
            json!({"error":format!("No publishable checkpoint found for {model_name}")}),
        ));
    };

    let parsed = crate::storage_paths::parse_logical_path(raw)
        .map_err(|_| Error::input("Invalid pthPath"))?;
    let candidate_roots: &[&PathBuf] = match parsed.root {
        Some(crate::storage_paths::StorageRoot::Training) => &[&runtime.training],
        Some(crate::storage_paths::StorageRoot::Logs) => &[&runtime.logs],
        None => &[&runtime.training, &runtime.logs],
        Some(
            crate::storage_paths::StorageRoot::Models
            | crate::storage_paths::StorageRoot::Weights
            | crate::storage_paths::StorageRoot::Outputs
            | crate::storage_paths::StorageRoot::LegacyAudios
            | crate::storage_paths::StorageRoot::LegacyEngineModels,
        ) => return Err(Error::input("pthPath must be under training/ or logs/")),
    };

    let clean_parts: Vec<String> = parsed
        .relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    if clean_parts.is_empty() {
        return Err(Error::input("Invalid pthPath"));
    }
    let relative = if clean_parts.len() == 1 {
        PathBuf::from(model_name).join(&clean_parts[0])
    } else {
        if clean_parts[0] != model_name {
            return Err(Error::input(
                "pthPath must belong to the requested modelName",
            ));
        }
        clean_parts.iter().collect::<PathBuf>()
    };

    let file_name = relative.file_name().unwrap_or_default().to_string_lossy();
    if !Path::new(file_name.as_ref())
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pth"))
    {
        return Err(Error::input("Only .pth checkpoints can be published"));
    }
    if file_name.starts_with("G_") || file_name.starts_with("D_") {
        return Err(Error::input(
            "Training checkpoints (G_/D_) cannot be published",
        ));
    }

    for &root in candidate_roots {
        let candidate = root.join(&relative);
        if candidate.exists() {
            if !confined_file_in_folder(root, model_name, &candidate).map_err(Error::internal)?
                || candidate.metadata().map_err(Error::internal)?.len() == 0
            {
                return Err(Error::input("Invalid checkpoint file"));
            }
            return Ok((root.clone(), candidate));
        }
    }
    Err(Error(
        StatusCode::NOT_FOUND,
        json!({"error":format!("Checkpoint not found: {raw}")}),
    ))
}

fn atomic_copy_file(source: &Path, destination: &Path) -> Result<()> {
    let parent = destination
        .parent()
        .context("Publish destination has no parent folder")?;
    std::fs::create_dir_all(parent)?;
    if destination.exists() && std::fs::canonicalize(source)? == std::fs::canonicalize(destination)?
    {
        return Ok(());
    }
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut std::fs::File::open(source)?, &mut staged)?;
    staged.as_file().sync_all()?;
    let temp_path = staged.into_temp_path();
    let result = crate::storage::replace_file(&temp_path, destination);
    let _ = temp_path.close();
    result?;
    Ok(())
}

fn first_usable_index_in_dir(
    root: &Path,
    folder_name: &str,
    directory: &Path,
) -> Result<Option<PathBuf>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut indexes = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if Path::new(&name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("index"))
            && !name.to_ascii_lowercase().contains("trained")
            && confined_file_in_folder(root, folder_name, &path)?
            && path.metadata()?.len() > 0
        {
            indexes.push(path);
        }
    }
    indexes.sort_unstable();
    Ok(indexes.into_iter().next())
}

fn find_companion_index(
    runtime: &EngineRuntime,
    source_root: &Path,
    source_dir: &Path,
    model_name: &str,
    target_name: &str,
    dest_dir: &Path,
) -> Result<Option<PathBuf>> {
    let expected = format!("{model_name}.index");
    let direct_candidates = [
        (source_root, model_name, source_dir.join(&expected)),
        (
            &runtime.training,
            model_name,
            runtime.training.join(model_name).join(&expected),
        ),
        (
            &runtime.logs,
            model_name,
            runtime.logs.join(model_name).join(&expected),
        ),
    ];
    for (root, folder, candidate) in direct_candidates {
        if confined_file_in_folder(root, folder, &candidate)? && candidate.metadata()?.len() > 0 {
            return Ok(Some(candidate));
        }
    }
    if let Some(found) = first_usable_index_in_dir(source_root, model_name, source_dir)? {
        return Ok(Some(found));
    }
    let model_root_candidates = [
        (
            &runtime.models,
            model_name,
            runtime.models.join(model_name).join(&expected),
        ),
        (
            &runtime.models,
            target_name,
            dest_dir.join(format!("{target_name}.index")),
        ),
    ];
    for (root, folder, candidate) in model_root_candidates {
        if confined_file_in_folder(root, folder, &candidate)? && candidate.metadata()?.len() > 0 {
            return Ok(Some(candidate));
        }
    }
    first_usable_index_in_dir(&runtime.models, target_name, dest_dir)
}

fn publish_model(
    runtime: &EngineRuntime,
    raw_model_name: &str,
    raw_pth_path: Option<&str>,
    raw_target_name: Option<&str>,
) -> Result<(PublishResponse, PathBuf), Error> {
    let model_name = validate_folder_name(raw_model_name, "modelName")?;
    let target_name = match raw_target_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(target) => validate_folder_name(target, "targetName")?,
        None => model_name.clone(),
    };
    let (source_root, source_pth) = resolve_publish_pth(runtime, &model_name, raw_pth_path)?;
    let source_dir = source_pth
        .parent()
        .context("Checkpoint has no parent directory")
        .map_err(Error::internal)?;

    std::fs::create_dir_all(&runtime.models).map_err(Error::internal)?;
    let dest_dir = runtime.models.join(&target_name);
    if let Ok(meta) = std::fs::symlink_metadata(&dest_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(Error::input("Invalid destination model folder"));
        }
    }
    std::fs::create_dir_all(&dest_dir).map_err(Error::internal)?;
    let canon_models = std::fs::canonicalize(&runtime.models).map_err(Error::internal)?;
    let canon_dest = std::fs::canonicalize(&dest_dir).map_err(Error::internal)?;
    if !canon_dest.starts_with(&canon_models) {
        return Err(Error::input("Destination folder escapes models directory"));
    }

    let pth_filename = source_pth
        .file_name()
        .context("Checkpoint has no filename")
        .map_err(Error::internal)?;
    let dest_pth = dest_dir.join(pth_filename);
    atomic_copy_file(&source_pth, &dest_pth).map_err(Error::internal)?;

    let index_path = if let Some(source_index) = find_companion_index(
        runtime,
        &source_root,
        source_dir,
        &model_name,
        &target_name,
        &dest_dir,
    )
    .map_err(Error::internal)?
    {
        let idx_filename = source_index
            .file_name()
            .context("Index has no filename")
            .map_err(Error::internal)?;
        let dest_index = dest_dir.join(idx_filename);
        atomic_copy_file(&source_index, &dest_index).map_err(Error::internal)?;
        Some(runtime.model_relative(&dest_index))
    } else {
        None
    };

    for (root, candidate) in [
        (&source_root, source_dir.join("model_info.json")),
        (
            &runtime.training,
            runtime.training.join(&model_name).join("model_info.json"),
        ),
        (
            &runtime.logs,
            runtime.logs.join(&model_name).join("model_info.json"),
        ),
    ] {
        if confined_file_in_folder(root, &model_name, &candidate).map_err(Error::internal)? {
            atomic_copy_file(&candidate, &dest_dir.join("model_info.json"))
                .map_err(Error::internal)?;
            break;
        }
    }

    Ok((
        PublishResponse {
            ok: true,
            pth_path: runtime.model_relative(&dest_pth),
            index_path,
        },
        dest_pth,
    ))
}

async fn publish(
    State(state): State<Arc<Models>>,
    request: Request,
) -> Result<Json<PublishResponse>, Error> {
    let input = uploads::parse(request, &state.engine.runtime.uploads, &[]).await?;
    let model_name = string(&input.body, "modelName");
    let pth_path = string(&input.body, "pthPath");
    let target_name = string(&input.body, "targetName");
    let runtime = state.engine.runtime.clone();
    let (response, dest_pth) = tokio::task::spawn_blocking(move || {
        publish_model(
            &runtime,
            &model_name,
            (!pth_path.trim().is_empty()).then_some(pth_path.as_str()),
            (!target_name.trim().is_empty()).then_some(target_name.as_str()),
        )
    })
    .await
    .map_err(Error::internal)??;
    state.cache.invalidate(&dest_pth);
    Ok(Json(response))
}
const INSPECT_CODE:&str="import sys,json; from rvc.lib.tools.inspect_checkpoint import inspect_checkpoint; print('APPLIO_JSON:'+json.dumps(inspect_checkpoint(sys.argv[1])))";
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"checkpoint").unwrap();
    }

    #[test]
    fn library_preserves_the_first_matching_index_and_model_aliases() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let logs = root.join("moved models");
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::write(
            root.join("assets/config_template.json"),
            json!({"logs_dir": logs}).to_string(),
        )
        .unwrap();
        write(&root.join("backend/applio/rvc/configs/config.py"));
        let runtime = EngineRuntime::open(&crate::ApiConfig {
            code_root: root.into(),
            data_root: root.join("data"),
            config_dir: root.join("config"),
        })
        .unwrap();

        for (position, file) in [
            "a/älva.index",
            "b/000-fallback.index",
            "b/voice.index",
            "b/ÄLVA_100s.pth",
            "b/voice_100s.pth",
            "b/voice_200s.ONNX",
            "c/added_IVF_Zola.index",
            "d/zola.pth",
            "plain.pth",
        ]
        .into_iter()
        .enumerate()
        {
            let path = logs.join(file);
            write(&path);
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs(position as u64),
                )
                .unwrap();
        }
        write(&runtime.outputs.join("sample.wav"));
        write(&runtime.outputs.join("nested/upper.MP3"));
        write(&runtime.uploads.join("temp_upload.wav"));
        write(&runtime.outputs.join(".ONNX-CACHE/ignored.wav"));
        write(&runtime.outputs.join(".Onnx-Export-12/ignored.wav"));
        write(&runtime.outputs.join("ignored.jpg"));
        write(&runtime.data.join("assets/audios/legacy_clip.flac"));
        assert_eq!(
            sample_paths(&runtime).unwrap(),
            [
                "assets/audios/legacy_clip.flac",
                "outputs/nested/upper.MP3",
                "outputs/sample.wav",
            ]
        );

        let library = model_library(&runtime).unwrap();
        let entries: HashMap<_, _> = library
            .models
            .iter()
            .map(|model| (model.pth_path.as_str(), model))
            .collect();
        let cases = [
            ("logs/b/ÄLVA_100s.pth", Some("logs/a/älva.index")),
            ("logs/b/voice_100s.pth", Some("logs/b/000-fallback.index")),
            ("logs/b/voice_200s.ONNX", Some("logs/b/000-fallback.index")),
            ("logs/d/zola.pth", Some("logs/c/added_IVF_Zola.index")),
            ("logs/plain.pth", None),
        ];
        assert_eq!(entries.len(), cases.len());
        for (path, expected_index) in cases {
            let entry = entries[path];
            assert_eq!(entry.id, path);
            assert_eq!(entry.index_path.as_deref(), expected_index);
            assert_eq!(entry.index_size, expected_index.map(|_| 10));
        }

        let dashboard = model_dashboard(&runtime).unwrap();
        assert_eq!(dashboard.model_count, 5);
        assert_eq!(dashboard.audio_count, 3);
        assert_eq!(dashboard.recent_models.len(), 4);
        assert_eq!(dashboard.recent_models[0].pth_path, "logs/plain.pth");
        assert_eq!(
            serde_json::to_value(&dashboard.recent_models).unwrap(),
            serde_json::to_value(&library.models[..4]).unwrap()
        );
    }

    #[test]
    fn deleting_one_checkpoint_keeps_snapshots_and_shared_index() {
        let temp = tempfile::tempdir().unwrap();
        let logs = temp.path().join("logs");
        let folder = logs.join("voice");
        let first = folder.join("voice_10e_100s.pth");
        let second = folder.join("voice_20e_200s.pth");
        let index = folder.join("voice.index");
        let training = folder.join("G_2333333.pth");
        for file in [&first, &second, &index, &training] {
            write(file);
        }

        remove_model_file(&logs, &first).unwrap();
        assert!(!first.exists());
        assert!(second.exists());
        assert!(index.exists());
        assert!(training.exists());

        remove_model_file(&logs, &second).unwrap();
        assert!(!second.exists());
        assert!(!index.exists());
        assert!(training.exists());
        assert!(folder.exists());
    }

    #[test]
    fn deleting_the_last_checkpoint_removes_the_index_and_empty_folder() {
        let temp = tempfile::tempdir().unwrap();
        let logs = temp.path().join("logs");
        let folder = logs.join("voice");
        let model = folder.join("voice.pth");
        let index = folder.join("voice.index");
        write(&model);
        write(&index);

        remove_model_file(&logs, &model).unwrap();
        assert!(!model.exists());
        assert!(!index.exists());
        assert!(!folder.exists());
    }

    #[test]
    fn deleting_a_folder_is_rejected_without_touching_its_files() {
        let temp = tempfile::tempdir().unwrap();
        let logs = temp.path().join("logs");
        let folder = logs.join("voice");
        let first = folder.join("voice_10e_100s.pth");
        let second = folder.join("voice_20e_200s.pth");
        write(&first);
        write(&second);

        let error = remove_target(&logs, &folder).unwrap_err();
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert!(first.exists());
        assert!(second.exists());
    }

    #[test]
    fn library_and_delete_cover_models_training_and_legacy_logs_roots() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::write(root.join("assets/config_template.json"), "{}").unwrap();
        write(&root.join("backend/applio/rvc/configs/config.py"));
        let runtime = EngineRuntime::open(&crate::ApiConfig {
            code_root: root.into(),
            data_root: root.join("data"),
            config_dir: root.join("config"),
        })
        .unwrap();

        let imported = runtime.models.join("aria/aria.pth");
        let imported_index = runtime.models.join("aria/aria.index");
        let trained = runtime.training.join("nova/nova_20e_200s.pth");
        let legacy = runtime.logs.join("classic/classic.pth");
        for path in [&imported, &imported_index, &trained, &legacy] {
            write(path);
        }

        let library = model_library(&runtime).unwrap();
        let by_id: HashMap<_, _> = library
            .models
            .iter()
            .map(|entry| (entry.id.as_str(), entry))
            .collect();
        assert_eq!(by_id.len(), 3);
        assert_eq!(by_id["models/aria/aria.pth"].folder, "aria");
        assert_eq!(
            by_id["models/aria/aria.pth"].index_path.as_deref(),
            Some("models/aria/aria.index")
        );
        assert_eq!(by_id["training/nova/nova_20e_200s.pth"].folder, "nova");
        assert_eq!(by_id["logs/classic/classic.pth"].folder, "classic");

        let (del_root, target) = delete_target(&runtime, "logs/aria/aria.pth").unwrap();
        assert_eq!(del_root, runtime.models);
        remove_model_file(&del_root, &target).unwrap();
        assert!(!imported.exists());
        assert!(!imported_index.exists());
        assert!(!runtime.models.join("aria").exists());

        let (del_root, target) = delete_target(&runtime, "models/aria/aria.pth").unwrap();
        assert_eq!(del_root, runtime.models);
        assert!(!target.exists());
        assert!(delete_target(&runtime, "models/../../escape.pth").is_err());
    }

    #[test]
    fn delete_prefers_logs_when_both_exist_and_preserves_nested_logs_folder_under_models() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = test_runtime(temp.path());

        let logs_voice = runtime.logs.join("voice/voice.pth");
        let models_voice = runtime.models.join("voice/voice.pth");
        write(&logs_voice);
        write(&models_voice);

        let (del_root, target) = delete_target(&runtime, "logs/voice/voice.pth").unwrap();
        assert_eq!(del_root, runtime.logs);
        assert_eq!(target, logs_voice);
        remove_model_file(&del_root, &target).unwrap();
        assert!(!logs_voice.exists());
        assert!(models_voice.exists());

        // A model inside a folder literally named `logs` under `models/` must
        // target `models/logs/logs.pth` (not `models/logs.pth`), and a folder
        // named `logs` must survive when another file remains or when targeted as a folder.
        let root_logs_pth = runtime.models.join("logs.pth");
        let nested_logs_pth = runtime.models.join("logs/logs.pth");
        let nested_logs_keep = runtime.models.join("logs/other.pth");
        write(&root_logs_pth);
        write(&nested_logs_pth);
        write(&nested_logs_keep);

        let (folder_root, folder_target) = delete_target(&runtime, "models/logs").unwrap();
        assert_eq!(folder_root, runtime.models);
        assert_eq!(folder_target, runtime.models.join("logs"));
        assert_eq!(
            remove_target(&folder_root, &folder_target).unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
        assert!(runtime.models.join("logs").is_dir());

        let (del_root, target) = delete_target(&runtime, "models/logs/logs.pth").unwrap();
        assert_eq!(del_root, runtime.models);
        assert_eq!(target, nested_logs_pth);
        // Re-check via absolute path as `remove` route does before deletion.
        let (recheck_root, recheck_target) =
            delete_target(&runtime, &path_string(&target)).unwrap();
        assert_eq!(recheck_root, runtime.models);
        assert_eq!(recheck_target, nested_logs_pth);
        remove_model_file(&recheck_root, &recheck_target).unwrap();
        assert!(!nested_logs_pth.exists());
        assert!(root_logs_pth.exists());
        assert!(nested_logs_keep.exists());
        assert!(runtime.models.join("logs").is_dir());
    }

    fn test_runtime(root: &Path) -> EngineRuntime {
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::write(root.join("assets/config_template.json"), "{}").unwrap();
        write(&root.join("backend/applio/rvc/configs/config.py"));
        EngineRuntime::open(&crate::ApiConfig {
            code_root: root.into(),
            data_root: root.join("data"),
            config_dir: root.join("config"),
        })
        .unwrap()
    }

    #[test]
    fn publish_picks_highest_epoch_copies_companions_and_keeps_training_originals() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = test_runtime(temp.path());

        let train_dir = runtime.training.join("nova");
        fs::create_dir_all(&train_dir).unwrap();
        fs::write(train_dir.join("G_200.pth"), b"gen").unwrap();
        fs::write(train_dir.join("D_200.pth"), b"disc").unwrap();
        fs::write(train_dir.join("nova_10e_100s.pth"), b"early").unwrap();
        fs::write(train_dir.join("nova_50e_500s.pth"), b"best-epoch").unwrap();
        fs::write(train_dir.join("nova.pth"), b"plain").unwrap();
        fs::write(train_dir.join("nova.index"), b"faiss-index").unwrap();
        fs::write(train_dir.join("trained_IVF.index"), b"train-only-index").unwrap();
        fs::write(train_dir.join("model_info.json"), br#"{"speakers_id":1}"#).unwrap();

        let (res, dest_pth) = publish_model(&runtime, "nova", None, None)
            .unwrap_or_else(|e| panic!("publish failed ({}): {}", e.0, e.1));
        assert_eq!(
            res,
            PublishResponse {
                ok: true,
                pth_path: "models/nova/nova_50e_500s.pth".into(),
                index_path: Some("models/nova/nova.index".into()),
            }
        );
        assert_eq!(dest_pth, runtime.models.join("nova/nova_50e_500s.pth"));
        assert_eq!(fs::read(&dest_pth).unwrap(), b"best-epoch");
        assert_eq!(
            fs::read(runtime.models.join("nova/nova.index")).unwrap(),
            b"faiss-index"
        );
        assert_eq!(
            fs::read_to_string(runtime.models.join("nova/model_info.json")).unwrap(),
            r#"{"speakers_id":1}"#
        );
        assert!(!runtime.models.join("nova/trained_IVF.index").exists());

        // Originals in training/ remain untouched
        assert!(train_dir.join("nova_50e_500s.pth").is_file());
        assert!(train_dir.join("nova.index").is_file());
        assert!(train_dir.join("model_info.json").is_file());
    }

    #[test]
    fn publish_supports_explicit_pth_logs_fallback_custom_target_and_models_index() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = test_runtime(temp.path());

        // Legacy checkpoint in logs/, existing index in models/<modelName>/
        let legacy_dir = runtime.logs.join("classic");
        fs::create_dir_all(&legacy_dir).unwrap();
        fs::write(legacy_dir.join("classic_20e_80s.pth"), b"v1").unwrap();

        let existing_model_dir = runtime.models.join("classic");
        fs::create_dir_all(&existing_model_dir).unwrap();
        fs::write(existing_model_dir.join("classic.index"), b"migrated-index").unwrap();

        let (res, _) = publish_model(
            &runtime,
            "classic",
            Some("logs/classic/classic_20e_80s.pth"),
            Some("classic-release"),
        )
        .unwrap_or_else(|e| panic!("publish failed ({}): {}", e.0, e.1));
        assert_eq!(
            res,
            PublishResponse {
                ok: true,
                pth_path: "models/classic-release/classic_20e_80s.pth".into(),
                index_path: Some("models/classic-release/classic.index".into()),
            }
        );
        assert_eq!(
            fs::read(runtime.models.join("classic-release/classic_20e_80s.pth")).unwrap(),
            b"v1"
        );
        assert_eq!(
            fs::read(runtime.models.join("classic-release/classic.index")).unwrap(),
            b"migrated-index"
        );

        // Atomic replacement when re-publishing an updated checkpoint
        fs::write(legacy_dir.join("classic_20e_80s.pth"), b"v2-updated").unwrap();
        let (res2, _) = publish_model(
            &runtime,
            "classic",
            Some("logs/classic/classic_20e_80s.pth"),
            Some("classic-release"),
        )
        .unwrap_or_else(|e| panic!("publish failed ({}): {}", e.0, e.1));
        assert_eq!(res2.pth_path, "models/classic-release/classic_20e_80s.pth");
        assert_eq!(
            fs::read(runtime.models.join("classic-release/classic_20e_80s.pth")).unwrap(),
            b"v2-updated"
        );
    }

    #[test]
    fn publish_rejects_training_state_checkpoints_and_invalid_paths() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = test_runtime(temp.path());

        let train_dir = runtime.training.join("hero");
        fs::create_dir_all(&train_dir).unwrap();
        fs::write(train_dir.join("G_2333333.pth"), b"gen").unwrap();
        fs::write(train_dir.join("D_2333333.pth"), b"disc").unwrap();
        fs::write(train_dir.join("hero.index"), b"idx").unwrap();

        // Only G_/D_ exist -> auto-pick returns 404
        let auto_err = publish_model(&runtime, "hero", None, None).unwrap_err();
        assert_eq!(auto_err.0, StatusCode::NOT_FOUND);

        // Explicit G_ or D_ -> 400 Bad Request
        for bad in [
            "training/hero/G_2333333.pth",
            "training/hero/D_2333333.pth",
            "training/hero/hero.index",
            "training/other/other.pth",
            "training/hero/../escape.pth",
            "models/hero/hero.pth",
            "weights/hero/hero.pth",
            "outputs/hero/hero.pth",
            "assets/audios/hero/hero.pth",
            "rvc/models/hero/hero.pth",
        ] {
            let err = publish_model(&runtime, "hero", Some(bad), None).unwrap_err();
            assert_eq!(err.0, StatusCode::BAD_REQUEST, "expected 400 for {bad}");
        }

        // Explicit root does not silently fall back to the other root.
        fs::write(train_dir.join("hero_10e_100s.pth"), b"train-ckpt").unwrap();
        let logs_missing =
            publish_model(&runtime, "hero", Some("logs/hero/hero_10e_100s.pth"), None).unwrap_err();
        assert_eq!(logs_missing.0, StatusCode::NOT_FOUND);

        let logs_dir = runtime.logs.join("legacy_only");
        fs::create_dir_all(&logs_dir).unwrap();
        fs::write(logs_dir.join("legacy_only.pth"), b"logs-ckpt").unwrap();
        let train_missing = publish_model(
            &runtime,
            "legacy_only",
            Some("training/legacy_only/legacy_only.pth"),
            None,
        )
        .unwrap_err();
        assert_eq!(train_missing.0, StatusCode::NOT_FOUND);

        for bad_name in ["", "../escape", "nested/name", "."] {
            let err = publish_model(&runtime, bad_name, None, None).unwrap_err();
            assert_eq!(err.0, StatusCode::BAD_REQUEST);
        }
    }

    #[tokio::test]
    async fn publish_route_validates_json_and_returns_model_relative_paths() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        struct Ready;
        impl crate::engine::Readiness for Ready {
            fn require(
                &self,
                _: bool,
                _: crate::scheduler::Scheduler,
                _: CancellationToken,
            ) -> futures_util::future::BoxFuture<'_, Result<()>> {
                Box::pin(async { Ok(()) })
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let runtime = test_runtime(temp.path());
        let train_dir = runtime.training.join("echo");
        fs::create_dir_all(&train_dir).unwrap();
        fs::write(train_dir.join("echo_100e_400s.pth"), b"weights").unwrap();
        fs::write(train_dir.join("echo.index"), b"index").unwrap();

        let engine = NativeEngine::open(runtime.clone(), Arc::new(Ready)).unwrap();
        let app = router(engine);

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/models/publish")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"modelName":"echo"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let json_body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            json_body,
            json!({
                "ok": true,
                "pthPath": "models/echo/echo_100e_400s.pth",
                "indexPath": "models/echo/echo.index"
            })
        );
        assert!(runtime.models.join("echo/echo_100e_400s.pth").is_file());
        assert!(runtime.models.join("echo/echo.index").is_file());
    }
}
