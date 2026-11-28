//! Native runtime paths, settings snapshots and Python command construction.
//! Writable user content is separate from the read-only installed engine code.
use crate::{process::CommandSpec, ApiConfig};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

pub(crate) fn is_retired_theme(file: &str) -> bool {
    ["halloween.json", "christmas.json"]
        .iter()
        .any(|retired| file.eq_ignore_ascii_case(retired))
}

#[derive(Clone)]
pub struct ConfigStore(Arc<ConfigInner>);
struct ConfigInner {
    code: PathBuf,
    data: PathBuf,
    path: PathBuf,
    gate: Mutex<()>,
}
impl ConfigStore {
    pub fn open(config: &ApiConfig) -> Result<Self> {
        std::fs::create_dir_all(&config.config_dir)?;
        let store = Self(Arc::new(ConfigInner {
            code: config.code_root.clone(),
            data: config.data_root.clone(),
            path: config.config_dir.join("config.json"),
            gate: Mutex::new(()),
        }));
        if !store.0.path.exists() {
            let old = store.0.data.join("assets/config.json");
            let initial = if old.is_file() {
                read_object(&old)?
            } else {
                json!({"lang": {"override": false, "selected_lang": store.system_language()}})
            };
            store.write(&initial, true)?;
        }
        store.load()?;
        Ok(store)
    }
    pub fn load(&self) -> Result<Value> {
        let mut defaults = read_object(&self.0.code.join("assets/config_template.json"))?;
        let mut user = read_object(&self.0.path)?;
        user.as_object_mut().unwrap().remove("version");
        merge(&mut defaults, user);
        normalize_theme(&mut defaults);
        if defaults["lang"]["override"] != true {
            if !defaults["lang"].is_object() {
                defaults["lang"] = json!({});
            }
            defaults["lang"]["selected_lang"] = json!(self.system_language());
        }
        Ok(defaults)
    }
    pub fn update(&self, patch: Value) -> Result<Value> {
        if !patch.is_object() {
            bail!("Settings must be an object");
        }
        self.modify(|value| {
            merge(value, patch);
            Ok(())
        })
    }
    pub fn modify(&self, change: impl FnOnce(&mut Value) -> Result<()>) -> Result<Value> {
        let _gate = self.0.gate.lock().unwrap();
        let mut value = self.load()?;
        change(&mut value)?;
        normalize_theme(&mut value);
        self.write(&value, false)?;
        Ok(value)
    }
    fn write(&self, value: &Value, create_only: bool) -> Result<()> {
        let mut value = value.clone();
        value
            .as_object_mut()
            .context("Settings must be an object")?
            .remove("version");
        if create_only {
            let mut bytes = serde_json::to_vec_pretty(&value)?;
            bytes.push(b'\n');
            return crate::app_runtime::publish(&self.0.path, &bytes, false);
        }
        let parent = self
            .0
            .path
            .parent()
            .context("Settings have no parent directory")?;
        let temporary = parent.join(format!(".config-{}.tmp", Uuid::new_v4()));
        let result = (|| -> Result<()> {
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options
                .open(&temporary)
                .context("Create settings staging file")?;
            file.write_all(&serde_json::to_vec_pretty(&value)?)
                .context("Write settings staging file")?;
            file.write_all(b"\n")
                .context("Finish settings staging file")?;
            file.sync_all().context("Sync settings staging file")?;
            drop(file);
            crate::storage::replace_file(&temporary, &self.0.path)
                .context("Replace settings file")?;
            Ok(())
        })();
        let _ = std::fs::remove_file(temporary);
        result.map_err(|error| {
            anyhow::anyhow!(
                "Could not save settings at {}: {error:#}",
                self.0.path.display()
            )
        })
    }
    fn system_language(&self) -> String {
        crate::locale::resolve(
            [crate::locale::system().as_str()],
            &crate::locale::available(&self.0.code, &self.0.data),
        )
    }
}

fn normalize_theme(settings: &mut Value) {
    if settings["theme"]["file"]
        .as_str()
        .is_some_and(is_retired_theme)
    {
        settings["theme"]["file"] = json!("");
    }
}

pub fn read_object(path: &Path) -> Result<Value> {
    let value: Value = serde_json::from_slice(
        &std::fs::read(path).with_context(|| format!("Could not read {}", path.display()))?,
    )?;
    if !value.is_object() {
        bail!("Expected a settings object in {}", path.display());
    }
    Ok(value)
}
pub fn merge(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(base), Value::Object(patch)) => {
            for (key, value) in patch {
                if ["__proto__", "constructor", "prototype"].contains(&key.as_str()) {
                    continue;
                }
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, patch) => *base = patch,
    }
}

#[derive(Clone)]
pub struct EngineRuntime {
    pub code: PathBuf,
    pub data: PathBuf,
    pub config_dir: PathBuf,
    pub backend: PathBuf,
    pub models: PathBuf,
    pub training: PathBuf,
    pub weights: PathBuf,
    pub logs: PathBuf,
    pub logs_move_error: Option<String>,
    pub outputs: PathBuf,
    pub uploads: PathBuf,
    pub config: ConfigStore,
    pub environment: std::collections::BTreeMap<OsString, OsString>,
    python: PathBuf,
    pub(crate) package_probe: Arc<crate::engine::PackageProbe>,
    pub(crate) toolchain: Arc<crate::gpu_runtime::ToolchainCache>,
}
impl EngineRuntime {
    pub fn open(config: &ApiConfig) -> Result<Self> {
        Self::with_environment(config, None, Default::default())
    }
    pub fn with_python(config: &ApiConfig, python: Option<PathBuf>) -> Result<Self> {
        Self::with_environment(config, python, Default::default())
    }
    pub fn with_environment(
        config: &ApiConfig,
        python: Option<PathBuf>,
        environment: crate::app_runtime::Environment,
    ) -> Result<Self> {
        let env = |key: &str| {
            environment
                .get(OsStr::new(key))
                .cloned()
                .or_else(|| std::env::var_os(key))
        };
        let code = absolute(&config.code_root)?;
        let data = absolute(&config.data_root)?;
        let config_dir = absolute(&config.config_dir)?;
        std::fs::create_dir_all(&data)?;
        let configuration = ConfigStore::open(config)?;
        let (logs, logs_move_error) =
            crate::storage::initialize(&configuration, &data, &config_dir)?;
        let resolve_dir = |override_path: Option<OsString>, default: &str| -> Result<PathBuf> {
            let raw = override_path
                .filter(|value| !value.is_empty())
                .map(|path| data.join(path))
                .unwrap_or_else(|| data.join(default));
            crate::storage::absolute(&raw)
        };
        let models = resolve_dir(env("APPLIO_MODELS_DIR"), "models")?;
        let training = resolve_dir(env("APPLIO_TRAIN_DIR"), "training")?;
        let weights = resolve_dir(env("APPLIO_WEIGHTS_DIR"), "weights")?;
        let outputs = resolve_dir(
            env("APPLIO_OUTPUTS_DIR").or_else(|| env("OUTPUTS_DIR")),
            "outputs",
        )?;
        let uploads = match env("UPLOADS_DIR").filter(|value| !value.is_empty()) {
            Some(override_dir) => crate::storage::absolute(&data.join(override_dir))?,
            None => outputs.join("_uploads"),
        };
        for directory in [&logs, &models, &training, &weights, &outputs] {
            std::fs::create_dir_all(directory)?;
        }
        crate::storage::migrate_layout(&crate::storage::LayoutRoots {
            code: &code,
            data: &data,
            config_dir: &config_dir,
            logs: &logs,
            models: &models,
            training: &training,
            weights: &weights,
            outputs: &outputs,
        })?;
        std::fs::create_dir_all(&uploads)?;
        let backend = env("APPLIO_BACKEND_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| code.join("backend/applio"));
        if !backend.join("rvc/configs/config.py").is_file() {
            bail!("Applio backend missing. Run: git submodule update --init --recursive");
        }
        let python = python
            .or_else(|| env("PYTHON_BIN").map(PathBuf::from))
            .unwrap_or_else(|| detect_python(&data));
        Ok(Self {
            code,
            data,
            config_dir,
            backend,
            models,
            training,
            weights,
            logs,
            logs_move_error,
            outputs,
            uploads,
            config: configuration,
            environment,
            python,
            package_probe: Arc::default(),
            toolchain: Arc::default(),
        })
    }

    pub fn python_bin(&self) -> &Path {
        &self.python
    }
    pub fn env(&self, key: &str) -> Option<OsString> {
        self.environment
            .get(OsStr::new(key))
            .cloned()
            .or_else(|| std::env::var_os(key))
    }
    pub fn python_command(
        &self,
        args: impl IntoIterator<Item = impl Into<OsString>>,
    ) -> Result<CommandSpec> {
        let mut args: Vec<OsString> = args.into_iter().map(Into::into).collect();
        // UVR's curated Demucs packages contain model classes, not just tensor
        // dictionaries. Keep their existing trusted-model loading contract.
        let separation = args
            .first()
            .and_then(|arg| arg.to_str())
            .is_some_and(|arg| arg.replace('\\', "/").starts_with("uvr/"));
        if let Some(script) = args.first().and_then(|arg| arg.to_str()) {
            let script = script.replace('\\', "/");
            if script == "rvc/infer/infer.py" {
                args[0] = self
                    .code
                    .join("backend/python/inference/runtime.py")
                    .into_os_string();
                args.insert(1, "infer".into());
            } else if script.starts_with("rvc/") && script.ends_with(".py") {
                args[0] = self.backend.join(script).into_os_string();
            } else if (script.starts_with("backend/python/") || script.starts_with("uvr/"))
                && script.ends_with(".py")
            {
                args[0] = self.code.join(script).into_os_string();
            }
        }
        let mut spec = CommandSpec::new(&self.python, &self.data).args(args);
        // The AppImage type-2 runtime always exports PYTHONHOME=$APPDIR/usr
        // (plus an AppDir PYTHONPATH), even though the bundle ships no
        // Python. Any inherited PYTHONHOME hijacks sys.prefix of the spawned
        // .venv interpreter and it dies before running anything with
        // "No module named 'encodings'". Remove it outright: an empty value
        // is not reliably ignored, and -E/-I would also drop the PYTHONPATH
        // and unbuffered-IO settings this spec sets on purpose.
        spec.env_remove.push("PYTHONHOME".into());
        for (key, value) in [
            ("APPLIO_ROOT", self.data.as_os_str()),
            ("APPLIO_CODE_ROOT", self.code.as_os_str()),
            ("APPLIO_CONFIG_DIR", self.config_dir.as_os_str()),
            ("APPLIO_BACKEND_ROOT", self.backend.as_os_str()),
            ("APPLIO_LOGS_DIR", self.logs.as_os_str()),
            ("APPLIO_MODELS_DIR", self.models.as_os_str()),
            ("APPLIO_TRAIN_DIR", self.training.as_os_str()),
            ("APPLIO_WEIGHTS_DIR", self.weights.as_os_str()),
            ("APPLIO_OUTPUTS_DIR", self.outputs.as_os_str()),
            ("PYTHONUNBUFFERED", OsStr::new("1")),
            ("PYTHONIOENCODING", OsStr::new("utf-8")),
        ] {
            spec.env.insert(key.into(), value.to_owned());
        }
        let mut python_path = vec![self.backend.clone(), self.code.clone()];
        if let Some(existing) = std::env::var_os("PYTHONPATH") {
            python_path.extend(std::env::split_paths(&existing));
        }
        spec.env
            .insert("PYTHONPATH".into(), std::env::join_paths(python_path)?);
        let mut path = Vec::new();
        if let Some(bin) = self
            .python
            .parent()
            .filter(|bin| !bin.as_os_str().is_empty())
        {
            path.push(bin.to_path_buf());
        }
        if cfg!(windows) {
            path.push(self.data.join(".venv/Lib/site-packages/torch/lib"));
            if let Some(venv) = self
                .python
                .parent()
                .and_then(|p| p.parent())
                .filter(|p| p.join("pyvenv.cfg").is_file())
            {
                if let Some(base) = crate::python_runtime::base_from_config(venv)
                    .and_then(|p| p.parent().map(Path::to_path_buf))
                {
                    path.extend([base.clone(), base.join("Scripts")]);
                }
            }
        } else if cfg!(target_os = "macos") {
            for directory in [
                "/opt/homebrew/bin",
                "/opt/homebrew/sbin",
                "/usr/local/bin",
                "/usr/local/sbin",
                "/opt/local/bin",
                "/opt/local/sbin",
            ] {
                if Path::new(directory).is_dir() {
                    path.push(directory.into());
                }
            }
        }
        path.extend([self.data.clone(), self.code.clone()]);
        if let Some(existing) = self.env("PATH") {
            path.extend(std::env::split_paths(&existing));
        }
        spec.env.insert("PATH".into(), std::env::join_paths(path)?);
        if cfg!(target_os = "macos") {
            for (name, default) in [
                ("PYTORCH_ENABLE_MPS_FALLBACK", "1"),
                ("OMP_NUM_THREADS", "1"),
            ] {
                spec.env.insert(
                    name.into(),
                    std::env::var_os(name).unwrap_or_else(|| default.into()),
                );
            }
        }
        spec.env.extend(
            self.environment
                .iter()
                .filter(|(key, _)| {
                    ![
                        "PATH",
                        "APPLIO_ROOT",
                        "APPLIO_CODE_ROOT",
                        "APPLIO_CONFIG_DIR",
                        "APPLIO_BACKEND_ROOT",
                        "APPLIO_LOGS_DIR",
                        "APPLIO_MODELS_DIR",
                        "APPLIO_TRAIN_DIR",
                        "APPLIO_WEIGHTS_DIR",
                        "APPLIO_OUTPUTS_DIR",
                    ]
                    .into_iter()
                    .any(|managed| *key == managed)
                })
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        crate::gpu_runtime::apply_to_command(self, &mut spec)?;
        // Metadata inspection upstream retries with unrestricted pickle loading.
        // Enforce safe loading in workers, CLI fallbacks and their subprocesses,
        // including when the parent environment requests the unsafe fallback.
        if !separation {
            spec.env_remove
                .push("TORCH_FORCE_NO_WEIGHTS_ONLY_LOAD".into());
            spec.env
                .remove(OsStr::new("TORCH_FORCE_NO_WEIGHTS_ONLY_LOAD"));
            spec.env
                .insert("TORCH_FORCE_WEIGHTS_ONLY_LOAD".into(), "1".into());
        }
        Ok(spec)
    }
    pub fn worker_command(&self) -> Result<CommandSpec> {
        self.python_command([
            self.code
                .join("backend/python/inference/runtime.py")
                .into_os_string(),
            "worker".into(),
        ])
    }

    pub fn resolve_user_path(&self, value: &str) -> Result<PathBuf> {
        let value = value.trim();
        let value = value.strip_prefix(['\'', '"']).unwrap_or(value);
        let value = value.strip_suffix(['\'', '"']).unwrap_or(value);
        if value.is_empty() {
            bail!("Path is required");
        }
        let path = PathBuf::from(value);
        if path.is_absolute() {
            if path.components().any(|c| matches!(c, Component::ParentDir)) {
                bail!("Path escapes the selected storage folder");
            }
            if path.exists() {
                return Ok(path);
            }
            if let Some(mapped) = self.resolve_legacy_absolute_path(&path) {
                return Ok(mapped);
            }
            bail!("File not found: {}", path.display());
        }
        let value = value.replace('\\', "/");
        if value == "models" {
            return Ok(self.models.clone());
        }
        if let Some(relative) = value.strip_prefix("models/") {
            return Ok(self.models.join(confined_relative(relative)?));
        }
        if value == "training" {
            return Ok(self.training.clone());
        }
        if let Some(relative) = value.strip_prefix("training/") {
            return Ok(self.training.join(confined_relative(relative)?));
        }
        if value == "weights" {
            return Ok(self.weights.clone());
        }
        if let Some(relative) = value.strip_prefix("weights/") {
            let relative = confined_relative(relative)?;
            return Ok(self.weight_path(&relative));
        }
        if value == "outputs" {
            return Ok(self.outputs.clone());
        }
        if let Some(relative) = value.strip_prefix("outputs/") {
            return Ok(self.outputs.join(confined_relative(relative)?));
        }
        if value == "logs" {
            return Ok(self.logs.clone());
        }
        if let Some(relative) = value.strip_prefix("logs/") {
            let relative = confined_relative(relative)?;
            let data_logs = self.data.join("logs");
            for root in [&self.models, &self.training, &self.logs, &data_logs] {
                let candidate = root.join(&relative);
                if candidate.exists() {
                    return Ok(candidate);
                }
            }
            return Ok(self.logs.join(relative));
        }
        if value == "rvc/models" {
            return Ok(self.weights.clone());
        }
        if let Some(relative) = value.strip_prefix("rvc/models/") {
            let relative = confined_relative(relative)?;
            return Ok(self.weight_path(&relative));
        }
        if value == "assets/audios" {
            return Ok(if self.outputs.exists() {
                self.outputs.clone()
            } else {
                self.data.join("assets/audios")
            });
        }
        if let Some(relative) = value.strip_prefix("assets/audios/") {
            let relative = confined_relative(relative)?;
            let in_outputs = self.outputs.join(&relative);
            if in_outputs.exists() {
                return Ok(in_outputs);
            }
            let legacy = self.data.join("assets/audios").join(&relative);
            if legacy.exists() {
                return Ok(legacy);
            }
            return Ok(in_outputs);
        }
        Ok(self.data.join(confined_relative(&value)?))
    }
    pub fn require_file(&self, value: &str) -> Result<PathBuf> {
        let path = self.resolve_user_path(value)?;
        if !path.is_file() {
            bail!("File not found: {}", path.display());
        }
        Ok(path)
    }

    fn resolve_legacy_absolute_path(&self, path: &Path) -> Option<PathBuf> {
        let mut normalized = PathBuf::new();
        for component in path.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => return None,
                other => normalized.push(other.as_os_str()),
            }
        }
        let mut bases = vec![self.data.clone()];
        if let Ok(canonical) = std::fs::canonicalize(&self.data) {
            if let Ok(clean) = crate::storage::absolute(&canonical) {
                if !bases.contains(&clean) {
                    bases.push(clean);
                }
            }
        }
        for base in &bases {
            for (legacy_rel, target) in [
                ("assets/audios", &self.outputs),
                ("rvc/models", &self.weights),
            ] {
                let Ok(prefix) = crate::storage::absolute(&base.join(legacy_rel)) else {
                    continue;
                };
                let Ok(rel) = normalized.strip_prefix(&prefix) else {
                    continue;
                };
                let mapped = if rel.as_os_str().is_empty() {
                    target.clone()
                } else {
                    let Ok(confined) = confined_relative(&rel.to_string_lossy()) else {
                        return None;
                    };
                    target.join(confined)
                };
                if mapped.exists() {
                    return Some(mapped);
                }
            }
        }
        None
    }

    /// Resolve a weight path for reading, preferring `runtime.weights/<rel>` and
    /// falling back to legacy `data/rvc/models/<rel>` for unmigrated installs.
    pub fn weight_path(&self, relative: impl AsRef<Path>) -> PathBuf {
        let relative = relative.as_ref();
        let primary = self.weights.join(relative);
        if primary.exists() {
            return primary;
        }
        let legacy = self.data.join("rvc/models").join(relative);
        if legacy.exists() {
            return legacy;
        }
        primary
    }

    /// Resolve a non-empty weight file, preferring `runtime.weights/<rel>` and
    /// falling back to legacy `data/rvc/models/<rel>`.
    pub fn weight_file(&self, relative: impl AsRef<Path>) -> PathBuf {
        let relative = relative.as_ref();
        let primary = self.weights.join(relative);
        if std::fs::metadata(&primary).is_ok_and(|meta| meta.is_file() && meta.len() > 0) {
            return primary;
        }
        let legacy = self.data.join("rvc/models").join(relative);
        if std::fs::metadata(&legacy).is_ok_and(|meta| meta.is_file() && meta.len() > 0) {
            return legacy;
        }
        if primary.exists() {
            return primary;
        }
        if legacy.exists() {
            return legacy;
        }
        primary
    }

    /// Weight directories to scan (`runtime.weights/<rel>`, plus `data/rvc/models/<rel>` if distinct and present).
    pub fn weight_dirs(&self, relative: impl AsRef<Path>) -> Vec<PathBuf> {
        let relative = relative.as_ref();
        let primary = self.weights.join(relative);
        let legacy = self.data.join("rvc/models").join(relative);
        let mut dirs = vec![primary.clone()];
        let same = match (
            std::fs::canonicalize(&primary),
            std::fs::canonicalize(&legacy),
        ) {
            (Ok(left), Ok(right)) => left == right,
            _ => primary == legacy,
        };
        if !same && legacy.is_dir() {
            dirs.push(legacy);
        }
        dirs
    }

    pub(crate) fn missing_default_pretrains(&self) -> usize {
        [
            ("hifi-gan", &[32, 40, 48][..]),
            ("refinegan", &[24, 32][..]),
        ]
        .into_iter()
        .flat_map(|(vocoder, rates)| {
            rates.iter().flat_map(move |rate| {
                ["G", "D"].map(|side| format!("pretraineds/{vocoder}/f0{side}{rate}k.pth"))
            })
        })
        .filter(|file| {
            !std::fs::metadata(self.weight_file(file))
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
        })
        .count()
    }
    pub fn repo_relative(&self, target: &Path) -> String {
        let target = if target.is_absolute() {
            target.to_path_buf()
        } else {
            self.data.join(target)
        };
        let base: Vec<_> = self.data.components().collect();
        let to: Vec<_> = target.components().collect();
        let shared = base
            .iter()
            .zip(&to)
            .take_while(|(left, right)| left == right)
            .count();
        if shared == 0 {
            return target.to_string_lossy().replace('\\', "/");
        }
        let mut relative = PathBuf::new();
        for _ in shared..base.len() {
            relative.push("..");
        }
        for component in &to[shared..] {
            relative.push(component.as_os_str());
        }
        relative.to_string_lossy().replace('\\', "/")
    }

    /// Storage paths retain portable models/, training/, weights/, outputs/ or legacy logs/
    /// aliases when storage roots live on another drive, keeping selections and presets portable.
    pub fn model_relative(&self, target: &Path) -> String {
        for (prefix, root) in [
            ("models", &self.models),
            ("training", &self.training),
            ("logs", &self.logs),
            ("weights", &self.weights),
            ("outputs", &self.outputs),
        ] {
            if let Ok(relative) = target.strip_prefix(root) {
                return Path::new(prefix)
                    .join(relative)
                    .to_string_lossy()
                    .replace('\\', "/");
            }
        }
        self.repo_relative(target)
    }
}

fn absolute(path: &Path) -> Result<PathBuf> {
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    })
}
fn confined_relative(path: &str) -> Result<PathBuf> {
    let mut output = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => output.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    bail!("Path escapes the selected storage folder");
                }
            }
            _ => bail!("Path must stay inside the selected storage folder"),
        }
    }
    Ok(output)
}
fn detect_python(data: &Path) -> PathBuf {
    for folder in [".venv", "venv", "env"] {
        let candidate = data.join(folder).join(if cfg!(windows) {
            "Scripts/python.exe"
        } else {
            "bin/python"
        });
        if candidate.is_file() {
            if cfg!(windows) {
                return crate::python_runtime::stage_windows_venv(&data.join(folder))
                    .unwrap_or(candidate);
            }
            return candidate;
        }
    }
    PathBuf::from(if cfg!(windows) { "python" } else { "python3" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_commands_enforce_safe_checkpoint_loading_after_environment_merging() {
        let root = tempfile::tempdir().unwrap();
        let backend = root.path().join("backend/applio/rvc/configs");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::write(backend.join("config.py"), "").unwrap();
        std::fs::create_dir_all(root.path().join("assets")).unwrap();
        std::fs::write(root.path().join("assets/config_template.json"), "{}").unwrap();
        let config = ApiConfig {
            code_root: root.path().into(),
            data_root: root.path().join("data"),
            config_dir: root.path().join("config"),
        };
        let mut environment = crate::app_runtime::Environment::new();
        environment.insert("TORCH_FORCE_NO_WEIGHTS_ONLY_LOAD".into(), "1".into());
        environment.insert("TORCH_FORCE_WEIGHTS_ONLY_LOAD".into(), "0".into());
        let runtime =
            EngineRuntime::with_environment(&config, Some("python".into()), environment).unwrap();
        for spec in [
            runtime.python_command(["-c", "pass"]).unwrap(),
            runtime.worker_command().unwrap(),
        ] {
            assert_eq!(
                spec.env.get(OsStr::new("TORCH_FORCE_WEIGHTS_ONLY_LOAD")),
                Some(&OsString::from("1"))
            );
            assert!(!spec
                .env
                .contains_key(OsStr::new("TORCH_FORCE_NO_WEIGHTS_ONLY_LOAD")));
            assert!(spec
                .env_remove
                .contains(&OsString::from("TORCH_FORCE_NO_WEIGHTS_ONLY_LOAD")));
        }
        let separation = runtime.python_command(["uvr/separate.py"]).unwrap();
        assert_eq!(
            separation
                .env
                .get(OsStr::new("TORCH_FORCE_WEIGHTS_ONLY_LOAD")),
            Some(&OsString::from("0"))
        );
    }

    #[test]
    fn runtime_roots_create_split_directories_honor_overrides_and_resolve_legacy_paths() {
        let root = tempfile::tempdir().unwrap();
        let backend = root.path().join("backend/applio/rvc/configs");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::write(backend.join("config.py"), "").unwrap();
        std::fs::create_dir_all(root.path().join("assets")).unwrap();
        std::fs::write(root.path().join("assets/config_template.json"), "{}").unwrap();
        let data = root.path().join("data");
        let config = ApiConfig {
            code_root: root.path().into(),
            data_root: data.clone(),
            config_dir: root.path().join("config"),
        };

        let runtime =
            EngineRuntime::with_environment(&config, Some("python".into()), Default::default())
                .unwrap();
        assert_eq!(runtime.models, data.join("models"));
        assert_eq!(runtime.training, data.join("training"));
        assert_eq!(runtime.weights, data.join("weights"));
        assert_eq!(runtime.outputs, data.join("outputs"));
        assert_eq!(runtime.logs, data.join("logs"));
        for dir in [
            &runtime.models,
            &runtime.training,
            &runtime.weights,
            &runtime.outputs,
            &runtime.logs,
            &runtime.uploads,
        ] {
            assert!(dir.is_dir(), "{} should exist", dir.display());
        }
        assert!(!data.join("rvc/models").exists());

        let spec = runtime.python_command(["-c", "pass"]).unwrap();
        assert_eq!(
            spec.env.get(OsStr::new("APPLIO_MODELS_DIR")),
            Some(&runtime.models.as_os_str().to_owned())
        );
        assert_eq!(
            spec.env.get(OsStr::new("APPLIO_TRAIN_DIR")),
            Some(&runtime.training.as_os_str().to_owned())
        );
        assert_eq!(
            spec.env.get(OsStr::new("APPLIO_WEIGHTS_DIR")),
            Some(&runtime.weights.as_os_str().to_owned())
        );
        assert_eq!(
            spec.env.get(OsStr::new("APPLIO_OUTPUTS_DIR")),
            Some(&runtime.outputs.as_os_str().to_owned())
        );
        assert_eq!(
            spec.env.get(OsStr::new("APPLIO_LOGS_DIR")),
            Some(&runtime.logs.as_os_str().to_owned())
        );
        let worker = runtime.worker_command().unwrap();
        assert_eq!(
            worker.env.get(OsStr::new("APPLIO_LOGS_DIR")),
            Some(&runtime.logs.as_os_str().to_owned())
        );
        assert_eq!(
            worker.env.get(OsStr::new("APPLIO_MODELS_DIR")),
            Some(&runtime.models.as_os_str().to_owned())
        );

        let in_logs = runtime.logs.join("shared/voice.pth");
        let in_training = runtime.training.join("shared/voice.pth");
        let in_models = runtime.models.join("shared/voice.pth");
        for path in [&in_logs, &in_training, &in_models] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        std::fs::write(&in_logs, b"legacy").unwrap();
        assert_eq!(
            runtime.resolve_user_path("logs/shared/voice.pth").unwrap(),
            in_logs
        );
        std::fs::write(&in_training, b"trained").unwrap();
        assert_eq!(
            runtime.resolve_user_path("logs/shared/voice.pth").unwrap(),
            in_training
        );
        std::fs::write(&in_models, b"model").unwrap();
        assert_eq!(
            runtime.resolve_user_path("logs/shared/voice.pth").unwrap(),
            in_models
        );
        assert_eq!(
            runtime
                .resolve_user_path("models/shared/voice.pth")
                .unwrap(),
            in_models
        );
        assert_eq!(
            runtime
                .resolve_user_path("training/shared/voice.pth")
                .unwrap(),
            in_training
        );
        assert_eq!(
            runtime.model_relative(&in_models),
            "models/shared/voice.pth"
        );
        assert_eq!(
            runtime.model_relative(&in_training),
            "training/shared/voice.pth"
        );
        assert_eq!(runtime.model_relative(&in_logs), "logs/shared/voice.pth");

        let out_wav = runtime.outputs.join("web_output_1.wav");
        std::fs::write(&out_wav, b"wav").unwrap();
        assert_eq!(
            runtime
                .resolve_user_path("assets/audios/web_output_1.wav")
                .unwrap(),
            out_wav
        );
        let sample_wav = data.join("assets/audios/sample.wav");
        std::fs::create_dir_all(sample_wav.parent().unwrap()).unwrap();
        std::fs::write(&sample_wav, b"sample").unwrap();
        assert_eq!(
            runtime
                .resolve_user_path("assets/audios/sample.wav")
                .unwrap(),
            sample_wav
        );
        assert!(runtime.resolve_user_path("logs/../secret.txt").is_err());
        assert!(runtime.resolve_user_path("models/../secret.txt").is_err());

        let ext = root.path().join("external");
        let mut overrides = crate::app_runtime::Environment::new();
        overrides.insert("APPLIO_MODELS_DIR".into(), ext.join("m").into());
        overrides.insert("APPLIO_TRAIN_DIR".into(), "custom_train".into());
        overrides.insert("APPLIO_WEIGHTS_DIR".into(), ext.join("w").into());
        overrides.insert("APPLIO_OUTPUTS_DIR".into(), ext.join("o").into());
        let overridden =
            EngineRuntime::with_environment(&config, Some("python".into()), overrides).unwrap();
        assert_eq!(overridden.models, ext.join("m"));
        assert_eq!(overridden.training, data.join("custom_train"));
        assert_eq!(overridden.weights, ext.join("w"));
        assert_eq!(overridden.outputs, ext.join("o"));
        assert_eq!(overridden.uploads, ext.join("o/_uploads"));
        assert!(!data.join("rvc/models").exists());
        let cmd = overridden.python_command(["-c", "pass"]).unwrap();
        assert_eq!(
            cmd.env.get(OsStr::new("APPLIO_TRAIN_DIR")),
            Some(&data.join("custom_train").into_os_string())
        );
    }

    #[test]
    fn weights_fallback_and_startup_migration_preserve_legacy_compatibility() {
        let root = tempfile::tempdir().unwrap();
        let backend = root.path().join("backend/applio/rvc/configs");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::write(backend.join("config.py"), "").unwrap();
        std::fs::create_dir_all(root.path().join("assets")).unwrap();
        std::fs::write(root.path().join("assets/config_template.json"), "{}").unwrap();
        let data = root.path().join("data");
        let config_dir = root.path().join("config");

        // Populate pre-v2 install before opening EngineRuntime
        let pre_voice = data.join("logs/hero/hero.pth");
        let pre_ckpt = data.join("logs/hero/G_50.pth");
        let pre_weight = data.join("rvc/models/pretraineds/hifi-gan/f0G32k.pth");
        let pre_upload = data.join("assets/audios/_uploads/in.wav");
        for (path, content) in [
            (&pre_voice, &b"voice"[..]),
            (&pre_ckpt, &b"gen"[..]),
            (&pre_weight, &b"g32"[..]),
            (&pre_upload, &b"wav"[..]),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        let config = ApiConfig {
            code_root: root.path().into(),
            data_root: data.clone(),
            config_dir: config_dir.clone(),
        };
        let runtime =
            EngineRuntime::with_environment(&config, Some("python".into()), Default::default())
                .unwrap();

        assert!(config_dir.join(crate::storage::LAYOUT_MARKER).is_file());
        assert_eq!(runtime.uploads, runtime.outputs.join("_uploads"));
        assert!(runtime.models.join("hero/hero.pth").is_file());
        assert!(runtime.training.join("hero/G_50.pth").is_file());
        assert!(runtime
            .weights
            .join("pretraineds/hifi-gan/f0G32k.pth")
            .is_file());
        assert_eq!(
            std::fs::read(runtime.weights.join("pretraineds/hifi-gan/f0G32k.pth")).unwrap(),
            b"g32"
        );
        assert!(!data.join("rvc/models").exists());
        assert!(runtime.uploads.join("in.wav").is_file());

        // Legacy weight fallback after marker exists when rvc/models is an unmigrated directory
        let legacy_only = data.join("rvc/models/pretraineds/hifi-gan/f0D32k.pth");
        std::fs::create_dir_all(legacy_only.parent().unwrap()).unwrap();
        std::fs::write(&legacy_only, b"legacy-d32").unwrap();
        assert_eq!(
            runtime.weight_file("pretraineds/hifi-gan/f0D32k.pth"),
            legacy_only
        );
        assert_eq!(
            runtime
                .resolve_user_path("weights/pretraineds/hifi-gan/f0D32k.pth")
                .unwrap(),
            legacy_only
        );
        assert_eq!(
            runtime
                .resolve_user_path("rvc/models/pretraineds/hifi-gan/f0G32k.pth")
                .unwrap(),
            runtime.weights.join("pretraineds/hifi-gan/f0G32k.pth")
        );
        // 10 total default pretrains minus 2 present (1 in weights, 1 in legacy fallback) = 8 missing
        assert_eq!(runtime.missing_default_pretrains(), 8);

        // When weights/ also gets the file, weights/ wins over legacy rvc/models/
        let primary_d32 = runtime.weights.join("pretraineds/hifi-gan/f0D32k.pth");
        std::fs::write(&primary_d32, b"primary-d32").unwrap();
        assert_eq!(
            runtime.weight_file("pretraineds/hifi-gan/f0D32k.pth"),
            primary_d32
        );
        assert_eq!(
            runtime.weight_dirs("pretraineds/hifi-gan"),
            vec![
                runtime.weights.join("pretraineds/hifi-gan"),
                data.join("rvc/models/pretraineds/hifi-gan"),
            ]
        );

        // Re-opening after resolving conflicts migrates leftover files and prunes rvc/models without a link
        std::fs::remove_file(&legacy_only).unwrap();
        std::fs::write(
            data.join("rvc/models/pretraineds/hifi-gan/f0G48k.pth"),
            b"leftover-g48",
        )
        .unwrap();
        let reopened =
            EngineRuntime::with_environment(&config, Some("python".into()), Default::default())
                .unwrap();
        assert_eq!(
            std::fs::read(reopened.weights.join("pretraineds/hifi-gan/f0G48k.pth")).unwrap(),
            b"leftover-g48"
        );
        assert!(!data.join("rvc/models").exists());

        // Missing absolute legacy paths resolve to moved files/directories in outputs and weights
        assert_eq!(
            reopened
                .resolve_user_path(&pre_upload.to_string_lossy())
                .unwrap(),
            reopened.outputs.join("_uploads/in.wav")
        );
        assert_eq!(
            reopened
                .resolve_user_path(&pre_weight.to_string_lossy())
                .unwrap(),
            reopened.weights.join("pretraineds/hifi-gan/f0G32k.pth")
        );
        assert_eq!(
            reopened
                .resolve_user_path(&data.join("rvc/models").to_string_lossy())
                .unwrap(),
            reopened.weights
        );

        // Missing unmigrated absolute path keeps "File not found" error
        let missing_abs = data.join("assets/audios/does_not_exist.wav");
        let err = reopened
            .resolve_user_path(&missing_abs.to_string_lossy())
            .unwrap_err();
        assert!(
            err.to_string().starts_with("File not found:"),
            "unexpected error: {err}"
        );

        // Path traversal in absolute legacy paths is rejected even if target outside storage exists
        let outside = root.path().join("outside-secret.wav");
        std::fs::write(&outside, b"secret").unwrap();
        for traversal in [
            data.join("assets/audios/../../../outside-secret.wav"),
            data.join("rvc/models/../../../outside-secret.wav"),
            data.join("assets/audios/../outputs/_uploads/in.wav"),
        ] {
            assert!(
                reopened
                    .resolve_user_path(&traversal.to_string_lossy())
                    .is_err(),
                "traversal must fail: {}",
                traversal.display()
            );
        }
    }
}
