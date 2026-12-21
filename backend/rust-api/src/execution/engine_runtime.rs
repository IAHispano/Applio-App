//! Native runtime paths, settings snapshots and native and optional Python commands.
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
    worker_binary: PathBuf,
    pub logs: PathBuf,
    pub logs_move_error: Option<String>,
    pub outputs: PathBuf,
    pub uploads: PathBuf,
    pub config: ConfigStore,
    pub environment: std::collections::BTreeMap<OsString, OsString>,
    python: PathBuf,
    auto_python: bool,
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
        let outputs = env("OUTPUTS_DIR")
            .map(|path| data.join(path))
            .unwrap_or_else(|| data.join("assets/audios"));
        let uploads = env("UPLOADS_DIR")
            .map(|path| data.join(path))
            .unwrap_or_else(|| data.join("assets/audios/_uploads"));
        for directory in [&logs, &outputs, &uploads] {
            std::fs::create_dir_all(directory)?;
        }
        let backend = env("APPLIO_BACKEND_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| code.join("backend/applio"));
        if !backend.join("requirements-engine.txt").is_file() {
            bail!("Applio backend missing. Run: git submodule update --init --recursive");
        }
        let worker_binary = worker_binary(&backend, &data)?;
        let auto_python = python.is_none() && env("PYTHON_BIN").is_none();
        let python = python
            .or_else(|| env("PYTHON_BIN").map(PathBuf::from))
            .unwrap_or_else(|| detect_python(&data));
        Ok(Self {
            code,
            data,
            config_dir,
            backend,
            worker_binary,
            logs,
            logs_move_error,
            outputs,
            uploads,
            config: configuration,
            environment,
            python,
            auto_python,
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
            if (script.starts_with("backend/python/") || script.starts_with("uvr/"))
                && script.ends_with(".py")
            {
                args[0] = self.code.join(script).into_os_string();
            }
        }
        let python = if self.auto_python && !self.python.is_absolute() {
            detect_python(&self.data)
        } else {
            self.python.clone()
        };
        let mut spec = CommandSpec::new(python, &self.data).args(args);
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
                .filter(|(key, _)| *key != "PATH")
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
    pub fn native_command(
        &self,
        args: impl IntoIterator<Item = impl Into<OsString>>,
    ) -> Result<CommandSpec> {
        let mut spec = self.python_command(Vec::<String>::new())?;
        spec.args = args.into_iter().map(Into::into).collect();
        let interpreter = std::mem::replace(&mut spec.program, self.worker_binary.clone());
        spec.env
            .insert("APPLIO_CODE_ROOT".into(), self.backend.clone().into());
        spec.env.insert(
            "APPLIO_MODELS_DIR".into(),
            self.data.join("rvc/models").into(),
        );
        // The application can start before setup creates its runtime. Keep
        // both supported interpreter paths available to the dynamic loader.
        let venv = interpreter
            .parent()
            .and_then(Path::parent)
            .filter(|root| {
                root.join("pyvenv.cfg").is_file() || root.join("conda-meta/history").is_file()
            })
            .map(Path::to_owned)
            .unwrap_or_else(|| self.data.join(crate::python_runtime::ENV_DIR));
        let dirs = if cfg!(windows) {
            vec![venv.join("Lib/site-packages")]
        } else {
            vec![
                venv.join("lib/python3.12/site-packages"),
                venv.join("lib/python3.11/site-packages"),
            ]
        };
        let key = if cfg!(windows) {
            "PATH"
        } else if cfg!(target_os = "macos") {
            "DYLD_LIBRARY_PATH"
        } else {
            "LD_LIBRARY_PATH"
        };
        let mut paths: Vec<_> = dirs.iter().map(|d| d.join("torch/lib")).collect();
        if crate::python_runtime::INTEL_MAC {
            paths.insert(0, venv.join("lib"));
        }
        if let Some(value) = spec
            .env
            .get(OsStr::new(key))
            .cloned()
            .or_else(|| self.env(key))
        {
            paths.extend(std::env::split_paths(&value));
        }
        spec.env.insert(key.into(), std::env::join_paths(paths)?);
        if let Some(packages) = dirs.iter().find(|p| p.join("torch/lib").is_dir()) {
            spec.env
                .insert("APPLIO_PYTHON_PACKAGES".into(), packages.clone().into());
        }
        if spec
            .args
            .first()
            .is_some_and(|arg| arg == "realtime-worker")
            && self.env("OMP_NUM_THREADS").is_none()
            && self.env("MKL_NUM_THREADS").is_none()
            && !cfg!(target_os = "macos")
        {
            // Reserve a physical core for WebAudio and the host. Larger pools
            // added jitter for the short, sequential realtime convolutions.
            let cores = sysinfo::System::physical_core_count().unwrap_or(4);
            let available = std::thread::available_parallelism().map_or(4, |n| n.get());
            let threads = realtime_threads(cores, available);
            spec.env
                .insert("OMP_NUM_THREADS".into(), threads.to_string().into());
        }
        #[cfg(test)]
        if let Some(command) = spec.args.first().and_then(|a| a.to_str()) {
            let fixture = self.backend.join(format!("{command}.py"));
            if fixture.is_file() {
                spec.program = self.python.clone();
                spec.args[0] = fixture.into();
            }
        }
        Ok(spec)
    }
    pub fn worker_command(&self) -> Result<CommandSpec> {
        self.native_command(["worker"])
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
            if !path.exists() {
                bail!("File not found: {}", path.display());
            }
            return Ok(path);
        }
        let value = value.replace('\\', "/");
        let (root, relative) = if value == "logs" {
            (&self.logs, "")
        } else if let Some(relative) = value.strip_prefix("logs/") {
            (&self.logs, relative)
        } else {
            (&self.data, value.as_str())
        };
        Ok(root.join(confined_relative(relative)?))
    }
    pub fn require_file(&self, value: &str) -> Result<PathBuf> {
        let path = self.resolve_user_path(value)?;
        if !path.is_file() {
            bail!("File not found: {}", path.display());
        }
        Ok(path)
    }

    pub(crate) fn missing_default_pretrains(&self) -> usize {
        let root = self.data.join("rvc/models/pretraineds");
        [
            ("hifi-gan", &[32, 40, 48][..]),
            ("refinegan", &[24, 32][..]),
        ]
        .into_iter()
        .flat_map(|(vocoder, rates)| {
            rates.iter().flat_map(move |rate| {
                ["G", "D"].map(|side| format!("{vocoder}/f0{side}{rate}k.pth"))
            })
        })
        .filter(|file| {
            !std::fs::metadata(root.join(file))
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

    /// Model paths retain the public logs/ alias when models live on another
    /// drive, keeping library selections and presets portable across restarts.
    pub fn model_relative(&self, target: &Path) -> String {
        match target.strip_prefix(&self.logs) {
            Ok(relative) => Path::new("logs")
                .join(relative)
                .to_string_lossy()
                .replace('\\', "/"),
            Err(_) => self.repo_relative(target),
        }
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
fn worker_binary(backend: &Path, data: &Path) -> Result<PathBuf> {
    let binary = backend.join("target/release").join(if cfg!(windows) {
        "applio.exe"
    } else {
        "applio"
    });
    #[cfg(target_os = "linux")]
    {
        let archive = binary.with_extension("gz");
        if archive.is_file() {
            let revision = read_object(
                &backend
                    .parent()
                    .context("Missing backend directory")?
                    .join("revision.json"),
            )?;
            let expected = revision["files"]["target/release/applio"]
                .as_str()
                .context("Missing worker checksum")?;
            return unpack_worker(&archive, &data.join(".cache/applio-engine"), expected);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = data;
    Ok(binary)
}

#[cfg(target_os = "linux")]
fn unpack_worker(archive: &Path, folder: &Path, expected: &str) -> Result<PathBuf> {
    use sha2::{Digest, Sha256};
    use std::{fs, io, os::unix::fs::PermissionsExt};
    // Only the verified digest is used in the filename. A running version can
    // coexist with a new one during an update, including on read-only AppImages.
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Invalid worker checksum");
    }
    let file = folder.join(format!("applio-{expected}"));
    let digest = |path: &Path| -> Result<String> {
        let mut sha = Sha256::new();
        io::copy(&mut fs::File::open(path)?, &mut sha)?;
        Ok(format!("{:x}", sha.finalize()))
    };
    fs::create_dir_all(folder)?;
    if file
        .symlink_metadata()
        .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o777 == 0o700)
        && digest(&file)? == expected
    {
        return Ok(file);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
    let mut decoder = flate2::read::GzDecoder::new(fs::File::open(archive)?);
    io::copy(&mut decoder, &mut tmp)?;
    if digest(tmp.path())? != expected {
        bail!("Bundled worker checksum mismatch");
    }
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o700))?;
    tmp.persist(&file)?;
    Ok(file)
}

#[cfg(target_os = "linux")]
#[test]
fn packaged_worker_repairs_cache_and_rejects_bad_payloads() -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::{fs, io::Write, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir()?;
    let archive = temp.path().join("applio.gz");
    let mut compressed =
        flate2::write::GzEncoder::new(fs::File::create(&archive)?, flate2::Compression::default());
    compressed.write_all(b"native worker")?;
    compressed.finish()?;
    let expected = format!("{:x}", Sha256::digest(b"native worker"));
    let file = unpack_worker(&archive, temp.path(), &expected)?;
    assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o700);
    fs::write(&file, b"broken")?;
    unpack_worker(&archive, temp.path(), &expected)?;
    assert_eq!(fs::read(&file)?, b"native worker");
    assert!(unpack_worker(&archive, temp.path(), &"0".repeat(64)).is_err());
    assert!(unpack_worker(&archive, temp.path(), "../other").is_err());
    Ok(())
}

fn realtime_threads(cores: usize, available: usize) -> usize {
    match cores.min(available) {
        0 => 1,
        5 => 4,
        n => n.min(5),
    }
}

#[test]
fn realtime_thread_budget_respects_affinity_and_small_machines() {
    assert_eq!(realtime_threads(6, 12), 5);
    assert_eq!(realtime_threads(16, 2), 2);
    assert_eq!(realtime_threads(4, 8), 4);
    assert_eq!(realtime_threads(32, 64), 5);
}
fn detect_python(data: &Path) -> PathBuf {
    for folder in [crate::python_runtime::ENV_DIR, "venv", "env"] {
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
        let backend = root.path().join("backend/applio");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::write(backend.join("requirements-engine.txt"), "").unwrap();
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
}
