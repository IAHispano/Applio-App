//! Supervised native environment installation. Only app-owned processes are
//! stopped; all downloads and installers belong to the cancellable setup job.
use crate::{
    download,
    engine::{JobResult, NativeEngine},
    gpu_runtime::{self, Nvidia},
    process::{CommandSpec, ManagedProcess},
    python_runtime::{self, Python},
    setup_routes,
};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
pub(crate) async fn run(
    engine: &NativeEngine,
    id: &str,
    spec: &CommandSpec,
    token: &CancellationToken,
    seconds: u64,
) -> Result<()> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(seconds),
        ManagedProcess::run(spec, token, |_, line| engine.jobs.log(id, line)),
    )
    .await??;
    output.ensure_success()
}
pub(crate) fn platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}
fn command(
    engine: &NativeEngine,
    program: impl Into<PathBuf>,
    args: impl IntoIterator<Item = impl Into<OsString>>,
) -> Result<CommandSpec> {
    let mut spec = engine.runtime.python_command(Vec::<String>::new())?;
    spec.program = program.into();
    spec.args = args.into_iter().map(Into::into).collect();
    Ok(spec)
}
fn venv_python(root: &Path) -> PathBuf {
    root.join(if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    })
}
fn uv_command(
    runtime: &crate::engine_runtime::EngineRuntime,
    program: &Path,
    args: impl IntoIterator<Item = impl Into<OsString>>,
) -> Result<CommandSpec> {
    let mut spec = runtime.python_command(Vec::<String>::new())?;
    spec.program = program.into();
    spec.args = args.into_iter().map(Into::into).collect();
    // Large wheels are streamed while extracting; slow connections can hit
    // uv's 30-second HTTP timeout even when the archive itself is valid.
    for (key, default) in [("UV_HTTP_TIMEOUT", "120"), ("UV_HTTP_RETRIES", "5")] {
        spec.env.insert(
            key.into(),
            runtime.env(key).unwrap_or_else(|| default.into()),
        );
    }
    Ok(spec)
}
fn uv_archive_target() -> Result<&'static str> {
    if cfg!(windows) {
        bail!("Direct uv downloads are not used on Windows.");
    }
    match (
        cfg!(target_os = "macos"),
        cfg!(target_env = "musl"),
        std::env::consts::ARCH,
    ) {
        (true, _, "aarch64") => Ok("aarch64-apple-darwin"),
        (true, _, "x86_64") => Ok("x86_64-apple-darwin"),
        (false, true, "aarch64") => Ok("aarch64-unknown-linux-musl"),
        (false, true, "x86_64") => Ok("x86_64-unknown-linux-musl"),
        (false, false, "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        (false, false, "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        _ => bail!("Automatic uv installation is not available for this platform."),
    }
}

fn extract_uv(archive: &Path, destination: &Path) -> Result<()> {
    const MAX_EXECUTABLE: u64 = 128 * 1024 * 1024;
    let file = std::fs::File::open(archive)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let parent = destination
        .parent()
        .context("uv destination has no parent folder")?;
    std::fs::create_dir_all(parent)?;
    let temporary = destination.with_file_name(format!(".applio-uv-{}.tmp", Uuid::new_v4()));
    let result = (|| {
        for entry in archive.entries()? {
            let mut entry = entry?;
            if entry.path()?.file_name() != Some(std::ffi::OsStr::new("uv")) {
                continue;
            }
            if !entry.header().entry_type().is_file() || entry.size() > MAX_EXECUTABLE {
                bail!("Invalid uv archive executable");
            }
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o700);
            }
            let mut file = options.open(&temporary)?;
            std::io::copy(&mut entry, &mut file)?;
            file.sync_all()?;
            drop(file);
            crate::storage::replace_file(&temporary, destination)?;
            return Ok(());
        }
        bail!("The downloaded uv archive did not contain the uv executable")
    })();
    let _ = std::fs::remove_file(temporary);
    result
}

async fn uv_script(
    engine: &NativeEngine,
    id: &str,
    token: &CancellationToken,
    install_dir: &Path,
    managed: &Path,
) -> Result<()> {
    let root = engine.runtime.data.join(".applio-setup");
    tokio::fs::create_dir_all(&root).await?;
    let installer = root.join(if cfg!(windows) {
        "uv-install.ps1"
    } else {
        "uv-install.sh"
    });
    let url = if cfg!(windows) {
        "https://astral.sh/uv/install.ps1"
    } else {
        "https://astral.sh/uv/install.sh"
    };
    download(engine, id, url, &installer, token, None).await?;
    let mut spec = if cfg!(windows) {
        command(
            engine,
            "powershell.exe",
            vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                installer.into_os_string(),
            ],
        )?
    } else {
        command(engine, "sh", [installer.into_os_string()])?
    };
    spec.env.insert(
        "UV_UNMANAGED_INSTALL".into(),
        install_dir.as_os_str().to_owned(),
    );
    spec.env
        .insert("UV_INSTALL_DIR".into(), install_dir.as_os_str().to_owned());
    spec.env.insert("UV_NO_MODIFY_PATH".into(), "1".into());
    run(engine, id, &spec, token, 180).await?;
    if !managed.is_file() {
        bail!("The uv installer did not produce the uv executable.");
    }
    Ok(())
}

// The install script fetches this archive with curl or wget. Downloading it
// directly keeps setup working on minimal systems without either tool.
async fn uv_archive(
    engine: &NativeEngine,
    id: &str,
    token: &CancellationToken,
    install_dir: &Path,
) -> Result<PathBuf> {
    let target = uv_archive_target()?;
    let name = format!("uv-{target}.tar.gz");
    let url = format!("https://github.com/astral-sh/uv/releases/latest/download/{name}");
    let root = engine.runtime.data.join(".applio-setup");
    tokio::fs::create_dir_all(&root).await?;
    let checksum_file = root.join(format!("{name}.sha256"));
    let checksum = match download(
        engine,
        id,
        &format!("{url}.sha256"),
        &checksum_file,
        token,
        None,
    )
    .await
    {
        Ok(()) => std::fs::read_to_string(&checksum_file)
            .ok()
            .and_then(|text| text.split_whitespace().next().map(str::to_owned))
            .filter(|value| value.len() == 64),
        Err(error) if token.is_cancelled() => return Err(error),
        Err(error) => {
            engine.jobs.log(id, &format!("uv checksum note: {error}"));
            None
        }
    };
    let archive = root.join(&name);
    download(engine, id, &url, &archive, token, checksum.as_deref()).await?;
    let destination = install_dir.join("uv");
    let source = archive.clone();
    let target_path = destination.clone();
    tokio::task::spawn_blocking(move || extract_uv(&source, &target_path)).await??;
    let _ = tokio::fs::remove_file(&archive).await;
    if setup_routes::run_check(&command(engine, &destination, ["--version"])?, token, 15)
        .await
        .is_ok_and(|output| output.success)
    {
        Ok(destination)
    } else {
        bail!("The downloaded uv executable did not run.")
    }
}

pub(crate) fn validate_venv_rebuild(data: &Path, venv: &Path) -> Result<()> {
    let metadata = match std::fs::symlink_metadata(venv) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let linked = metadata.file_type().is_symlink();
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        linked || metadata.file_attributes() & 0x400 != 0
    };
    let physical = std::fs::canonicalize(venv)?;
    let root = std::fs::canonicalize(data)?;
    if linked
        || !metadata.is_dir()
        || !venv.join("pyvenv.cfg").is_file()
        || physical.parent() != Some(root.as_path())
        || !physical
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(".venv"))
    {
        bail!("The existing .venv is not an app-owned virtual environment. Move it before retrying setup.");
    }
    Ok(())
}
async fn download(
    engine: &NativeEngine,
    id: &str,
    url: &str,
    path: &Path,
    token: &CancellationToken,
    sha256: Option<&str>,
) -> Result<()> {
    engine.jobs.log(id, &format!("Downloading {url}"));
    download::file(
        &download::client()?,
        url,
        path,
        sha256,
        token,
        |received, total| {
            if total > 0 {
                engine
                    .jobs
                    .progress(id, received as f64 / total as f64 * 100.);
            }
        },
        |attempt| {
            engine
                .jobs
                .log(id, &format!("Retrying download ({attempt}/3)…"))
        },
    )
    .await
}
async fn uv(engine: &NativeEngine, id: &str, token: &CancellationToken) -> Result<Option<PathBuf>> {
    let install_dir = engine
        .runtime
        .env("UV_INSTALL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| engine.runtime.data.join("tools"));
    let executable = if cfg!(windows) { "uv.exe" } else { "uv" };
    let managed = install_dir.join(executable);
    let local_only = engine
        .runtime
        .env("APPLIO_LOCAL_STORAGE")
        .is_some_and(|value| value == "1");
    let mut candidates = vec![managed.clone(), engine.runtime.data.join(executable)];
    if !local_only {
        candidates.push(executable.into());
    }
    for candidate in candidates {
        if candidate.is_absolute() && !candidate.is_file() {
            continue;
        }
        if setup_routes::run_check(&command(engine, &candidate, ["--version"])?, token, 15)
            .await
            .is_ok_and(|r| r.success)
        {
            return Ok(Some(candidate));
        }
    }
    if let Err(error) = uv_script(engine, id, token, &install_dir, &managed).await {
        if token.is_cancelled() {
            return Err(error);
        }
        engine.jobs.log(
            id,
            &format!("uv installer note: {error}. Trying a direct uv download."),
        );
    } else {
        return Ok(Some(managed));
    }
    match uv_archive(engine, id, token, &install_dir).await {
        Ok(uv) => Ok(Some(uv)),
        Err(error) if token.is_cancelled() => Err(error),
        Err(error) => {
            engine.jobs.log(
                id,
                &format!("uv download note: {error}. Trying the Python installer fallback."),
            );
            Ok(None)
        }
    }
}
pub(crate) async fn nvidia(
    engine: &NativeEngine,
    token: &CancellationToken,
) -> (Vec<Nvidia>, Option<(u32, u32)>) {
    let query = command(
        engine,
        "nvidia-smi",
        ["--query-gpu=name,compute_cap", "--format=csv,noheader"],
    );
    let output = if let Ok(spec) = query {
        setup_routes::run_check(&spec, token, 15)
            .await
            .ok()
            .filter(|r| r.success)
    } else {
        None
    };
    let devices = output
        .map(|r| {
            r.stdout
                .lines()
                .filter_map(|line| {
                    let mut parts = line.trim().split(',');
                    let name = parts.next()?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    Some(Nvidia {
                        name: name.into(),
                        compute_cap: parts
                            .next()
                            .and_then(|s| s.trim().parse().ok())
                            .unwrap_or(0.),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let driver = if let Ok(spec) = command(engine, "nvidia-smi", Vec::<String>::new()) {
        setup_routes::run_check(&spec, token, 15)
            .await
            .ok()
            .filter(|r| r.success)
            .and_then(|r| {
                let re = regex::Regex::new(r"(?i)CUDA Version:\s*(\d+)\.(\d+)").unwrap();
                let found = re.captures(&r.stdout)?;
                Some((found[1].parse().ok()?, found[2].parse().ok()?))
            })
    } else {
        None
    };
    (devices, driver)
}
async fn uv_python(
    engine: &NativeEngine,
    id: &str,
    uv: &Path,
    token: &CancellationToken,
) -> Result<Python> {
    engine.jobs.log(id, "Installing Python 3.12 with uv…");
    run(
        engine,
        id,
        &command(engine, uv, ["python", "install", "3.12"])?,
        token,
        1800,
    )
    .await?;
    let output =
        setup_routes::run_check(&command(engine, uv, ["python", "find", "3.12"])?, token, 30)
            .await?;
    output.ensure_success()?;
    let executable = PathBuf::from(output.stdout.trim());
    if !executable.is_file() {
        bail!("uv did not report a Python 3.12 interpreter");
    }
    let output =
        setup_routes::run_check(&command(engine, &executable, ["--version"])?, token, 15).await?;
    output.ensure_success()?;
    Ok(Python {
        cmd: vec![executable.to_string_lossy().into_owned()],
        version: python_runtime::version(&format!("{}{}", output.stdout, output.stderr))
            .context("Invalid uv-managed Python version")?,
        source: "uv managed".into(),
    })
}
async fn bootstrap_python(
    engine: &NativeEngine,
    id: &str,
    uv: Option<&Path>,
    token: &CancellationToken,
) -> Result<Python> {
    if let Some(uv) = uv {
        match uv_python(engine, id, uv, token).await {
            Ok(python) => return Ok(python),
            Err(error) if token.is_cancelled() => return Err(error),
            Err(error) => {
                engine.jobs.log(
                    id,
                    &format!("uv Python note: {error}. Trying the platform installer."),
                );
            }
        }
    }
    if engine
        .runtime
        .env("APPLIO_LOCAL_STORAGE")
        .is_some_and(|value| value == "1")
    {
        bail!("Could not install Python in the selected Applio folder using uv. Check the setup log and retry; no system Python was installed.");
    }
    if cfg!(windows) {
        let args = [
            "install",
            "-e",
            "--id",
            "Python.Python.3.12",
            "--scope",
            "user",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ];
        let result = run(engine, id, &command(engine, "winget", args)?, token, 600).await;
        if token.is_cancelled() {
            bail!("Stopped by user");
        }
        if let Some(python) = python_runtime::find(&engine.runtime, token).await {
            return Ok(python);
        }
        engine.jobs.log(
            id,
            &format!("winget note: {result:?}. Trying python.org installer."),
        );
        let installer = engine
            .runtime
            .data
            .join(".applio-setup/python-3.12.9-installer.exe");
        download(
            engine,
            id,
            "https://www.python.org/ftp/python/3.12.9/python-3.12.9-amd64.exe",
            &installer,
            token,
            None,
        )
        .await?;
        run(
            engine,
            id,
            &command(
                engine,
                installer,
                [
                    "/passive",
                    "InstallAllUsers=0",
                    "PrependPath=1",
                    "SimpleInstall=1",
                ],
            )?,
            token,
            600,
        )
        .await?;
    } else if cfg!(target_os = "macos") {
        run(
            engine,
            id,
            &command(engine, "brew", ["install", "python@3.12"])?,
            token,
            1800,
        )
        .await?;
    } else {
        bail!("Python 3.12 could not be installed automatically. Check your internet connection and retry setup.");
    }
    python_runtime::find(&engine.runtime, token)
        .await
        .context("No suitable Python 3.11/3.12 found after installation")
}
async fn vcredist(engine: &NativeEngine, id: &str, token: &CancellationToken) -> Result<()> {
    if setup_routes::vc_redist(engine, token).await {
        return Ok(());
    }
    engine.jobs.log(
        id,
        "Installing Microsoft Visual C++ 2015-2022 Redistributable…",
    );
    let winget = command(
        engine,
        "winget",
        [
            "install",
            "-e",
            "--id",
            "Microsoft.VCRedist.2015+.x64",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ],
    )?;
    if let Err(error) = run(engine, id, &winget, token, 180).await {
        engine.jobs.log(id, &format!("winget VC++ note: {error}"));
    }
    if token.is_cancelled() {
        bail!("Stopped by user");
    }
    if setup_routes::vc_redist(engine, token).await {
        return Ok(());
    }
    let installer = engine.runtime.data.join(".applio-setup/VC_redist.x64.exe");
    download(
        engine,
        id,
        "https://aka.ms/vs/17/release/vc_redist.x64.exe",
        &installer,
        token,
        None,
    )
    .await?;
    let result = run(
        engine,
        id,
        &command(engine, installer, ["/quiet", "/norestart"])?,
        token,
        180,
    )
    .await;
    if !setup_routes::vc_redist(engine, token).await {
        result?;
        bail!("Microsoft Visual C++ Redistributable is still missing. Install it and retry setup.");
    }
    Ok(())
}
async fn msvc_tools(engine: &NativeEngine, id: &str, token: &CancellationToken) -> Result<()> {
    let pf86 = engine.runtime.env("ProgramFiles(x86)").map(PathBuf::from);
    let sdk = engine.runtime.env("WindowsSdkDir").map(PathBuf::from);
    let find_msvc = || gpu_runtime::find_msvc_in(pf86.as_deref(), sdk.as_deref());
    if find_msvc().is_some() {
        return Ok(());
    }
    engine.jobs.log(
        id,
        "Visual Studio C++ Build Tools: Microsoft.VisualStudio.Workload.VCTools (MIOpen)",
    );
    // WinGet handles the Windows elevation prompt for a normal desktop session.
    // Its presence or exit status alone does not establish that VC++ was added.
    let winget = command(
        engine,
        "winget",
        [
            "install",
            "--exact",
            "--id",
            "Microsoft.VisualStudio.2022.BuildTools",
            "--source",
            "winget",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--override",
            "--passive --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended",
        ],
    )?;
    if let Err(error) = run(engine, id, &winget, token, 7200).await {
        if token.is_cancelled() {
            return Err(error);
        }
        engine.jobs.log(id, &format!("winget MSVC note: {error}"));
    }
    if token.is_cancelled() {
        bail!("Stopped by user");
    }
    engine.runtime.toolchain.invalidate();
    if find_msvc().is_some() {
        return Ok(());
    }
    let installer = engine.runtime.data.join(".applio-setup/vs_buildtools.exe");
    download(
        engine,
        id,
        "https://aka.ms/vs/17/release/vs_buildtools.exe",
        &installer,
        token,
        None,
    )
    .await?;
    // The bootstrapper must wait for its installer; otherwise the supervised
    // process can exit before the compiler and recommended Windows SDK exist.
    let mut spec = command(
        engine,
        installer,
        [
            "--passive",
            "--wait",
            "--norestart",
            "--add",
            "Microsoft.VisualStudio.Workload.VCTools",
            "--includeRecommended",
        ],
    )?;
    // WinGet skips an existing Build Tools product even if VC++ is absent.
    // Modify that instance instead of attempting a second install of the SKU.
    let locator = pf86
        .clone()
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join("Microsoft Visual Studio/Installer/vswhere.exe");
    if locator.is_file() {
        let query = command(
            engine,
            locator,
            [
                "-latest",
                "-products",
                "Microsoft.VisualStudio.Product.BuildTools",
                "-version",
                "[17.0,18.0)",
                "-property",
                "installationPath",
                "-utf8",
            ],
        )?;
        let output = setup_routes::run_check(&query, token, 15).await?;
        if output.success {
            let installation = PathBuf::from(output.stdout.trim());
            if installation.is_absolute() && installation.is_dir() {
                spec.args.splice(
                    0..0,
                    [
                        "modify".into(),
                        "--installPath".into(),
                        installation.into_os_string(),
                    ],
                );
            }
        }
    }
    let output = tokio::time::timeout(
        Duration::from_secs(7200),
        ManagedProcess::run(&spec, token, |_, line| engine.jobs.log(id, line)),
    )
    .await??;
    engine.runtime.toolchain.invalidate();
    engine
        .jobs
        .log(id, &format!("MSVC installer: exit {:?}", output.code));
    // Visual Studio reports a successful installation requiring reboot as 3010.
    // Still verify the tools rather than treating an installer exit as readiness.
    if output.code != Some(3010) {
        output.ensure_success()?;
    }
    if token.is_cancelled() {
        bail!("Stopped by user");
    }
    if find_msvc().is_none() {
        bail!("Install Desktop development with C++ for MIOpen runtime compilation");
    }
    Ok(())
}
fn clear_legacy(engine: &NativeEngine, venv: &Path, id: &str) -> Result<()> {
    let root = std::fs::canonicalize(&engine.runtime.data)?;
    let legacy = engine.runtime.data.join("zluda");
    if legacy.exists() {
        if std::fs::canonicalize(&legacy)?.starts_with(&root)
            && !std::fs::symlink_metadata(&legacy)?.file_type().is_symlink()
        {
            std::fs::remove_dir_all(&legacy)?;
        } else {
            engine.jobs.log(
                id,
                "Legacy ZLUDA link was left in place; it is outside the app runtime.",
            );
        }
    }
    for path in [
        engine.runtime.data.join("zluda.zip"),
        venv.join("Lib/site-packages/torch/lib/.zluda-patched"),
        venv.join("Lib/site-packages/torch/lib/.zluda-compiled"),
    ] {
        if path.is_file() {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn clear_rocm_markers(venv: &Path) -> Result<()> {
    for path in [
        venv.join(".rocm-installed"),
        venv.join("Lib/site-packages/torch/lib/.rocm-installed"),
    ] {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn rocm_uv_command(
    runtime: &crate::engine_runtime::EngineRuntime,
    uv: &Path,
    python: &str,
    index: &str,
    package: &str,
) -> Result<CommandSpec> {
    let mut spec = uv_command(
        runtime,
        uv,
        [
            "--no-config",
            "pip",
            "install",
            "--python",
            python,
            "--default-index",
            index,
            package,
            "torchaudio==2.11.0+rocm10.0.0",
        ],
    )?;
    // Extra indexes have priority over the default index and may carry CPU wheels.
    spec.env_remove
        .extend(["UV_INDEX", "UV_EXTRA_INDEX_URL", "UV_CONFIG_FILE"].map(OsString::from));
    Ok(spec)
}

const VERIFY_ROCM: &str = r#"
import torch

hip = getattr(torch.version, 'hip', None)
if not hip:
    raise RuntimeError('Expected HIP-enabled PyTorch (torch.version.hip is empty).')
print(f'ROCm: torch {torch.__version__}, HIP {hip}, GPU available {torch.cuda.is_available()}')
"#;

async fn amd(
    engine: &NativeEngine,
    id: &str,
    python: &Python,
    uv: Option<&Path>,
    hardware: &gpu_runtime::Hardware,
    token: &CancellationToken,
) -> Result<()> {
    let venv = engine.runtime.data.join(".venv");
    clear_legacy(engine, &venv, id)?;
    let explicit = engine
        .runtime
        .env("APPLIO_ROCM_GFX")
        .map(|value| value.to_string_lossy().into_owned());
    let hsa = engine
        .runtime
        .env("HSA_OVERRIDE_GFX_VERSION")
        .map(|value| value.to_string_lossy().into_owned());
    let target = gpu_runtime::amd_target(hardware, explicit.as_deref(), hsa.as_deref());
    let index = std::env::var("APPLIO_ROCM_INDEX_URL")
        .unwrap_or_else(|_| "https://stable.repo.amd.com/rocm/whl-next/".into());
    engine.jobs.log(
        id,
        &format!("Configuring native AMD ROCm for {target} from {index}"),
    );
    clear_rocm_markers(&venv)?;
    let packages = vec![
        "-m".into(),
        "pip".into(),
        "uninstall".into(),
        "-y".into(),
        "torch".into(),
        "torchaudio".into(),
        "torchvision".into(),
        format!("amd-torchvision-device-{target}"),
        "onnxruntime-gpu".into(),
        "nvidia-cublas-cu12".into(),
        "nvidia-cuda-runtime-cu12".into(),
        "nvidia-cudnn-cu12".into(),
        "nvidia-cufft-cu12".into(),
    ];
    if let Err(error) = run(
        engine,
        id,
        &python.command(&engine.runtime, packages)?,
        token,
        600,
    )
    .await
    {
        if token.is_cancelled() {
            return Err(error);
        }
        engine
            .jobs
            .log(id, &format!("ROCm uninstall note: {error}"));
    }
    let package = format!("torch[device-{target}]==2.11.0");
    let installed = if let Some(uv) = uv {
        run(
            engine,
            id,
            &rocm_uv_command(&engine.runtime, uv, &python.cmd[0], &index, &package)?,
            token,
            7200,
        )
        .await
        .is_ok()
    } else {
        false
    };
    if token.is_cancelled() {
        bail!("Stopped by user");
    }
    if !installed {
        run(
            engine,
            id,
            &python.command(
                &engine.runtime,
                vec![
                    "-m".into(),
                    "pip".into(),
                    "install".into(),
                    "--no-cache-dir".into(),
                    "--index-url".into(),
                    index.clone(),
                    package,
                    "torchaudio==2.11.0+rocm10.0.0".into(),
                ],
            )?,
            token,
            7200,
        )
        .await?;
    }
    run(
        engine,
        id,
        &python.command(&engine.runtime, ["-c", VERIFY_ROCM])?,
        token,
        180,
    )
    .await?;
    let marker =
        json!({"gfxTarget":target,"indexUrl":index,"installedAt":crate::jobs::timestamp()});
    crate::storage::atomic_json(&venv.join(".rocm-installed"), &marker)?;
    let library = venv.join("Lib/site-packages/torch/lib");
    if library.is_dir() {
        crate::storage::atomic_json(&library.join(".rocm-installed"), &marker)?;
    }
    Ok(())
}
async fn intel_mac_runtime(
    engine: &NativeEngine,
    id: &str,
    prefix: &Path,
    token: &CancellationToken,
) -> Result<()> {
    let action = if prefix.try_exists()? {
        if prefix.is_symlink() || !prefix.join("conda-meta/history").is_file() {
            bail!("Invalid Intel Mac runtime directory: {}", prefix.display());
        }
        "install"
    } else {
        "create"
    };
    let temp = tempfile::tempdir()?;
    let tool = temp.path().join("micromamba");
    download(
        engine, id,
        "https://github.com/mamba-org/micromamba-releases/releases/download/2.10.0-0/micromamba-osx-64",
        &tool, token, Some("7145a006d7885546b4e3fdfb5115eafa8a8a19b7e11f3d1fdb7ae3ac25bae2dc"),
    ).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700))?;
    }
    let mut spec = command(
        engine,
        tool,
        [
            action,
            "--no-rc",
            "--yes",
            "--override-channels",
            "--channel",
            "conda-forge",
            "python=3.12",
            "pytorch=2.11.0=cpu_generic*",
            "numpy=2.4.6",
            "torchaudio=2.11.0",
            "torchvision=0.26.0",
            "pip",
            "--prefix",
        ],
    )?;
    spec.args.push(prefix.into());
    spec.env
        .insert("MAMBA_ROOT_PREFIX".into(), temp.path().join("cache").into());
    run(engine, id, &spec, token, 3600).await
}

pub(crate) async fn install(
    engine: &Arc<NativeEngine>,
    id: &str,
    token: &CancellationToken,
) -> Result<JobResult> {
    engine.realtime.stop().await?;
    engine
        .jobs
        .stage(id, "Creating Python environment…", None, None);
    let venv = engine.runtime.data.join(python_runtime::ENV_DIR);
    let uv = if python_runtime::INTEL_MAC {
        intel_mac_runtime(engine, id, &venv, token).await?;
        None
    } else {
        match uv(engine, id, token).await {
            Ok(uv) => uv,
            Err(error) if token.is_cancelled() => return Err(error),
            Err(error) => {
                engine
                    .jobs
                    .log(id, &format!("uv note: {error}; trying system Python."));
                None
            }
        }
    };
    let executable = venv_python(&venv);
    let valid = if executable.is_file() {
        setup_routes::run_check(&command(engine, &executable, ["--version"])?, token, 15)
            .await
            .ok()
            .filter(|r| r.success)
            .and_then(|r| python_runtime::version(&format!("{}{}", r.stdout, r.stderr)))
            .is_some_and(|version| python_runtime::supported(&version))
    } else {
        false
    };
    if !valid && python_runtime::INTEL_MAC {
        bail!("Intel Mac runtime installation failed");
    }
    if !valid {
        validate_venv_rebuild(&engine.runtime.data, &venv)?;
        let mut created = false;
        if let Some(uv) = &uv {
            let mut spec = uv_command(
                &engine.runtime,
                uv,
                vec![
                    "venv".into(),
                    venv.as_os_str().to_owned(),
                    "--python".into(),
                    "3.12".into(),
                    "--seed".into(),
                    "--clear".into(),
                ],
            )?;
            if engine
                .runtime
                .env("APPLIO_LOCAL_STORAGE")
                .is_some_and(|value| value == "1")
            {
                spec.env
                    .insert("UV_PYTHON_PREFERENCE".into(), "only-managed".into());
            }
            match run(engine, id, &spec, token, 1800).await {
                Ok(()) => created = true,
                Err(error) if token.is_cancelled() => return Err(error),
                Err(error) => {
                    engine.jobs.log(
                        id,
                        &format!("uv environment note: {error}. Trying system Python."),
                    );
                }
            }
        }
        if !created {
            let python = if let Some(python) = python_runtime::find(&engine.runtime, token).await {
                python
            } else {
                bootstrap_python(engine, id, uv.as_deref(), token).await?
            };
            run(
                engine,
                id,
                &python.command(
                    &engine.runtime,
                    vec![
                        "-m".into(),
                        "venv".into(),
                        "--clear".into(),
                        venv.as_os_str().to_owned(),
                    ],
                )?,
                token,
                600,
            )
            .await?;
        }
    }
    let executable = if cfg!(windows) {
        python_runtime::stage_windows_venv(&venv).unwrap_or(executable)
    } else {
        executable
    };
    if !executable.is_file() {
        bail!("Virtualenv creation did not produce a Python interpreter");
    }
    let output =
        setup_routes::run_check(&command(engine, &executable, ["--version"])?, token, 15).await?;
    output.ensure_success()?;
    let python = Python {
        cmd: vec![executable.to_string_lossy().into_owned()],
        version: python_runtime::version(&format!("{}{}", output.stdout, output.stderr))
            .context("Invalid virtualenv Python version")?,
        source: "app .venv".into(),
    };
    if cfg!(windows) {
        vcredist(engine, id, token).await?;
    }
    engine
        .jobs
        .stage(id, "Installing dependencies…", None, None);
    if setup_routes::run_check(
        &python.command(&engine.runtime, ["-m", "pip", "--version"])?,
        token,
        15,
    )
    .await
    .map_or(true, |r| !r.success)
    {
        run(
            engine,
            id,
            &python.command(&engine.runtime, ["-m", "ensurepip", "--upgrade"])?,
            token,
            180,
        )
        .await?;
    }
    let hardware = gpu_runtime::hardware_with_env(
        &engine.runtime.data,
        &engine.runtime.python_command(Vec::<String>::new())?.env,
        token,
    )
    .await
    .unwrap_or_default();
    let explicit_gfx = engine.runtime.env("APPLIO_ROCM_GFX");
    let amd_gpu = hardware.use_rocm(explicit_gfx.as_ref().and_then(|v| v.to_str()))
        || (cfg!(target_os = "linux")
            && std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/kfd")
                .is_ok());
    let (nvidia, driver) = if cfg!(target_os = "macos") || cfg!(windows) && amd_gpu {
        (Vec::new(), None)
    } else {
        nvidia(engine, token).await
    };
    let backend = engine
        .runtime
        .env("APPLIO_TORCH_CUDA")
        .or_else(|| engine.runtime.env("UV_TORCH_BACKEND"))
        .map(|value| value.to_string_lossy().into_owned());
    let policy =
        gpu_runtime::torch_policy(platform(), amd_gpu, backend.as_deref(), &nvidia, driver);
    let windows_rocm = policy == gpu_runtime::TorchPolicy::WindowsRocm;
    engine
        .jobs
        .log(id, &format!("Torch installation policy: {policy:?}"));
    if windows_rocm {
        msvc_tools(engine, id, token).await?;
    }
    let inspect="import importlib.metadata as m,json; print('APPLIO_JSON:'+json.dumps([(d.metadata.get('Name') or '').lower() for d in m.distributions() if (d.metadata.get('Name') or '').lower() in ('onnxruntime','onnxruntime-gpu','swift-f0') or (d.metadata.get('Name') or '').lower().startswith('amd-')]))";
    let output = setup_routes::run_check(
        &python.command(&engine.runtime, ["-c", inspect])?,
        token,
        30,
    )
    .await?;
    output.ensure_success()?;
    let installed = crate::process::json_result(&output.stdout)?;
    let installed = installed
        .as_array()
        .context("Invalid installed package list")?;
    if cfg!(windows)
        && !windows_rocm
        && gpu_runtime::rocm_installed(&engine.runtime.data.join(".venv"))
    {
        engine.jobs.log(
            id,
            "Removing AMD ROCm packages before installing the selected CPU/CUDA runtime.",
        );
        let mut packages = vec![
            "-m",
            "pip",
            "uninstall",
            "-y",
            "torch",
            "torchaudio",
            "torchvision",
        ];
        packages.extend(
            installed
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| name.starts_with("amd-")),
        );
        run(
            engine,
            id,
            &python.command(&engine.runtime, packages)?,
            token,
            180,
        )
        .await?;
        clear_rocm_markers(&engine.runtime.data.join(".venv"))?;
        engine.runtime.toolchain.invalidate();
    }
    if installed.iter().any(|name| name == "swift-f0") {
        run(
            engine,
            id,
            &python.command(
                &engine.runtime,
                ["-m", "pip", "uninstall", "-y", "swift-f0"],
            )?,
            token,
            180,
        )
        .await?;
    }
    let distribution = crate::setup_requirements::distribution(platform(), &policy);
    if installed
        .iter()
        .filter_map(Value::as_str)
        .any(|name| matches!(name, "onnxruntime" | "onnxruntime-gpu") && name != distribution)
    {
        run(
            engine,
            id,
            &python.command(
                &engine.runtime,
                [
                    "-m",
                    "pip",
                    "uninstall",
                    "-y",
                    "onnxruntime",
                    "onnxruntime-gpu",
                ],
            )?,
            token,
            180,
        )
        .await?;
    }
    let content = crate::setup_requirements::read(&engine.runtime.code.join("requirements.txt"))?;
    let resolved = crate::setup_requirements::resolve(&content, platform(), &policy)?;
    let effective = engine.runtime.data.join(".requirements-resolved.txt");
    tokio::fs::write(&effective, resolved).await?;
    let index = match &policy {
        gpu_runtime::TorchPolicy::Wheel(tag) => {
            Some(format!("https://download.pytorch.org/whl/{tag}"))
        }
        _ => None,
    };
    if let Some(uv) = &uv {
        let mut args = vec![
            "pip".into(),
            "install".into(),
            "--python".into(),
            executable.as_os_str().to_owned(),
            "-r".into(),
            effective.as_os_str().to_owned(),
        ];
        if let Some(index) = &index {
            args.extend([
                "--extra-index-url".into(),
                index.into(),
                "--index-strategy".into(),
                "unsafe-best-match".into(),
            ]);
        }
        run(
            engine,
            id,
            &uv_command(&engine.runtime, uv, args)?,
            token,
            7200,
        )
        .await?;
    } else {
        run(
            engine,
            id,
            &python.command(&engine.runtime, ["-m", "pip", "install", "-U", "pip"])?,
            token,
            600,
        )
        .await?;
        let mut args = vec![
            "-m".into(),
            "pip".into(),
            "install".into(),
            "--timeout".into(),
            "120".into(),
            "--retries".into(),
            "5".into(),
            "-r".into(),
            effective.as_os_str().to_owned(),
        ];
        if let Some(index) = &index {
            args.extend(["--extra-index-url".into(), index.into()]);
        }
        run(
            engine,
            id,
            &python.command(&engine.runtime, args)?,
            token,
            7200,
        )
        .await?;
    }
    if windows_rocm {
        amd(engine, id, &python, uv.as_deref(), &hardware, token).await?;
    }
    engine.jobs.stage(id, "Downloading models…", None, None);
    run(
        engine,
        id,
        // Training fetches just the selected generator/discriminator pair.
        // The dashboard's explicit Prerequisites action still fetches all pairs.
        &engine
            .runtime
            .native_command(["prerequisites", "--no-pretraineds-hifigan"])?,
        token,
        3600,
    )
    .await?;
    engine.jobs.stage(id, "Verifying installation…", None, None);
    engine.runtime.package_probe.invalidate().await;
    let (final_status, _) = setup_routes::compute(engine, Some(python), true, token).await?;
    for check in final_status["checks"]
        .as_array()
        .context("Invalid setup verification")?
    {
        engine.jobs.log(
            id,
            &format!(
                "{} {}: {}",
                check["status"].as_str().unwrap_or(""),
                check["label"].as_str().unwrap_or(""),
                check["detail"].as_str().unwrap_or("")
            ),
        );
    }
    if final_status["ready"] != true {
        bail!("Setup finished but some required checks still fail — see above.");
    }
    let restart = engine.restart_token();
    let stopped = engine.cancellation_token();
    engine.spawn_background(async move {tokio::select!{_=stopped.cancelled()=>{},_=tokio::time::sleep(Duration::from_millis(500))=>restart.cancel()}}).await?;
    Ok(JobResult::new(
        json!({"message":"Setup complete — Applio is ready.","ready":true,"instanceId":engine.instance_id}),
        None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn uv_archive(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, name, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn extract_uv_keeps_only_the_downloaded_executable() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("uv.tar.gz");
        uv_archive(
            &archive,
            &[
                ("uv-x86_64-unknown-linux-gnu/README.md", b"ignored"),
                ("uv-x86_64-unknown-linux-gnu/uv", b"#!/bin/sh\n"),
            ],
        );
        let destination = root.path().join("tools/uv");
        extract_uv(&archive, &destination).unwrap();
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"#!/bin/sh\n",
            "the uv executable should be staged at its managed path"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&destination)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
    }

    #[test]
    fn extract_uv_rejects_archives_without_the_executable() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("uv.tar.gz");
        uv_archive(
            &archive,
            &[("uv-x86_64-unknown-linux-gnu/README.md", b"missing")],
        );
        let destination = root.path().join("tools/uv");
        let error = extract_uv(&archive, &destination).unwrap_err();
        assert!(error.to_string().contains("did not contain"));
        assert!(!destination.exists());
    }

    #[test]
    fn uv_downloads_use_resilient_defaults_and_preserve_overrides() {
        let root = tempfile::tempdir().unwrap();
        let backend = root.path().join("backend/applio");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::write(backend.join("requirements-engine.txt"), "").unwrap();
        std::fs::create_dir_all(root.path().join("assets")).unwrap();
        std::fs::write(root.path().join("assets/config_template.json"), "{}").unwrap();
        let config = crate::ApiConfig {
            code_root: root.path().into(),
            data_root: root.path().join("data"),
            config_dir: root.path().join("config"),
        };
        let mut runtime = crate::engine_runtime::EngineRuntime::open(&config).unwrap();
        let expected_timeout = runtime
            .env("UV_HTTP_TIMEOUT")
            .unwrap_or_else(|| "120".into());
        let expected_retries = runtime.env("UV_HTTP_RETRIES").unwrap_or_else(|| "5".into());
        // Environment creation (including seed packages), ordinary dependencies,
        // and AMD packages must all receive the same network policy.
        for args in [
            vec!["venv", "--seed"],
            vec!["pip", "install", "-r", "requirements.txt"],
            vec!["pip", "install", "torch[device-gfx1200]", "torchaudio"],
        ] {
            let spec = uv_command(&runtime, Path::new("uv"), args.clone()).unwrap();
            assert_eq!(spec.program, Path::new("uv"));
            assert_eq!(
                spec.args,
                args.iter()
                    .map(std::ffi::OsString::from)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                spec.env.get(OsStr::new("UV_HTTP_TIMEOUT")),
                Some(&expected_timeout)
            );
            assert_eq!(
                spec.env.get(OsStr::new("UV_HTTP_RETRIES")),
                Some(&expected_retries)
            );
        }
        runtime
            .environment
            .insert("UV_HTTP_TIMEOUT".into(), "600".into());
        runtime
            .environment
            .insert("UV_HTTP_RETRIES".into(), "8".into());
        let spec = uv_command(&runtime, Path::new("uv"), ["pip", "install"]).unwrap();
        assert_eq!(
            spec.env.get(OsStr::new("UV_HTTP_TIMEOUT")),
            Some(&"600".into())
        );
        assert_eq!(
            spec.env.get(OsStr::new("UV_HTTP_RETRIES")),
            Some(&"8".into())
        );
        let python = runtime.python_command(["-m", "pip", "--version"]).unwrap();
        assert_eq!(spec.cwd, python.cwd);
        assert_eq!(spec.env_remove, python.env_remove);
        assert_eq!(
            spec.env.get(OsStr::new("APPLIO_ROOT")),
            python.env.get(OsStr::new("APPLIO_ROOT"))
        );

        let rocm = rocm_uv_command(
            &runtime,
            Path::new("uv"),
            "python",
            "https://example.com/rocm/",
            "torch[device-gfx1201]==2.11.0",
        )
        .unwrap();
        assert_eq!(
            rocm.args,
            [
                "--no-config",
                "pip",
                "install",
                "--python",
                "python",
                "--default-index",
                "https://example.com/rocm/",
                "torch[device-gfx1201]==2.11.0",
                "torchaudio==2.11.0+rocm10.0.0",
            ]
            .map(OsString::from)
        );
        for key in ["UV_INDEX", "UV_EXTRA_INDEX_URL", "UV_CONFIG_FILE"] {
            assert!(rocm.env_remove.contains(&key.into()));
            assert!(!spec.env_remove.contains(&key.into()));
        }
        assert_eq!(rocm.env, spec.env);
    }
}
