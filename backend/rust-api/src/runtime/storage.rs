//! Transactional model-folder moves. Copy and verify before publishing; commit
//! preferences before removing the original. A journal rolls back interrupted
//! publication, while committed cleanup is retried on the next startup.
use crate::engine_runtime::ConfigStore;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub fn absolute(path: &Path) -> Result<PathBuf> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    #[cfg(windows)]
    let path = {
        let value = path.to_string_lossy();
        if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{rest}"))
        } else if let Some(rest) = value.strip_prefix(r"\\?\") {
            PathBuf::from(rest)
        } else {
            path
        }
    };
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            part => result.push(part.as_os_str()),
        }
    }
    Ok(result)
}
fn physical(path: &Path) -> Result<PathBuf> {
    let path = absolute(path)?;
    let mut parent = path.as_path();
    let mut tail = Vec::new();
    while !parent.exists() {
        tail.push(
            parent
                .file_name()
                .context("Storage path has no existing parent")?
                .to_owned(),
        );
        parent = parent.parent().context("Storage path has no parent")?;
    }
    let mut resolved = absolute(&fs::canonicalize(parent)?)?;
    for name in tail.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}
/// Windows readers and file scanners can briefly deny rename/delete sharing.
/// Retry the atomic replacement without ever removing the old destination.
pub(crate) fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    let mut delay = 10;
    for attempt in 0..12 {
        match fs::rename(source, destination) {
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(5 | 32 | 33))
                    && attempt < 11 =>
            {
                std::thread::sleep(std::time::Duration::from_millis(delay));
                delay = (delay * 2).min(250);
            }
            result => return result,
        }
    }
    unreachable!()
}
pub fn atomic_json(path: &Path, value: &Value) -> Result<()> {
    let parent = path.parent().context("File has no parent")?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".applio-json-{}.tmp", Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        replace_file(&temporary, path)?;
        Ok(())
    })();
    let _ = fs::remove_file(temporary);
    result
}
pub fn validate_logs_dir(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    if !Path::new(value).is_absolute() || value.contains('\0') {
        bail!("Logs folder must be an absolute path.");
    }
    let path = absolute(Path::new(value))?;
    fs::create_dir_all(&path)?;
    let probe = path.join(format!(".applio-write-test-{}", Uuid::new_v4()));
    let result = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe);
    let _ = fs::remove_file(probe);
    result?;
    Ok(path.to_string_lossy().into_owned())
}
pub fn validate_move(source: &Path, destination: &Path) -> Result<()> {
    for folder in [source, destination] {
        if folder.exists() && !folder.is_dir() {
            bail!("Not a logs folder: {}", folder.display());
        }
    }
    let from = physical(source)?;
    let to = physical(destination)?;
    if from == to {
        return Ok(());
    }
    if from.parent().is_none()
        || to.parent().is_none()
        || from.starts_with(&to)
        || to.starts_with(&from)
    {
        bail!("Choose a separate logs folder, outside the current folder and its parent folders.");
    }
    if fs::symlink_metadata(destination).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        bail!("The destination must be a folder, not a symbolic link.");
    }
    Ok(())
}
pub(crate) fn file_contents_equal(
    from: &Path,
    to: &Path,
    buffer_capacity: usize,
) -> io::Result<bool> {
    let mut from = BufReader::with_capacity(buffer_capacity, fs::File::open(from)?);
    let mut to = BufReader::with_capacity(buffer_capacity, fs::File::open(to)?);
    loop {
        let left = from.fill_buf()?;
        let right = to.fill_buf()?;
        let count = left.len().min(right.len());
        if count == 0 {
            return Ok(left.is_empty() && right.is_empty());
        }
        if left[..count] != right[..count] {
            return Ok(false);
        }
        from.consume(count);
        to.consume(count);
    }
}

const MODEL_COMPARE_BUFFER: usize = 128 * 1024;
fn link(source: &Path, target: &Path, destination: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let _ = source;
        std::os::unix::fs::symlink(target, destination)?;
    }
    #[cfg(windows)]
    {
        if junction::exists(source).unwrap_or(false) {
            junction::create(target, destination)?;
        } else if source.is_dir() {
            std::os::windows::fs::symlink_dir(target, destination)?;
        } else {
            std::os::windows::fs::symlink_file(target, destination)?;
        }
    }
    Ok(())
}
fn copy(source: &Path, destination: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        return link(source, &fs::read_link(source)?, destination);
    }
    if metadata.is_dir() {
        fs::create_dir_all(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else if metadata.is_file() {
        fs::copy(source, destination)?;
    } else {
        bail!("Unsupported file in models folder: {}", source.display());
    }
    Ok(())
}
struct Relocation<'a> {
    source: PathBuf,
    physical: &'a Path,
    destination: &'a Path,
    data: &'a Path,
}
impl Relocation<'_> {
    fn path(&self, value: &str) -> Result<String> {
        let path = absolute(&self.data.join(value))?;
        for root in [self.physical, &self.source] {
            if let Ok(relative) = path.strip_prefix(root) {
                return Ok(self
                    .destination
                    .join(relative)
                    .to_string_lossy()
                    .replace('\\', "/"));
            }
        }
        Ok(value.into())
    }
    fn text(&self, text: &str) -> Result<String> {
        let mut moved = String::with_capacity(text.len());
        for (line_index, line) in text.split('\n').enumerate() {
            if line_index > 0 {
                moved.push('\n');
            }
            for (field, value) in line
                .strip_suffix('\r')
                .unwrap_or(line)
                .split('|')
                .enumerate()
            {
                if field > 0 {
                    moved.push('|');
                }
                if field < 4 && !value.is_empty() {
                    moved.push_str(&self.path(value)?);
                } else {
                    moved.push_str(value);
                }
            }
        }
        Ok(moved)
    }
}
fn same_link(actual: &Path, expected: &Path) -> Result<bool> {
    if expected.is_absolute() && actual.is_absolute() {
        Ok(absolute(actual)? == absolute(expected)?)
    } else {
        Ok(actual == expected)
    }
}
fn verify(source: &Path, destination: &Path, relocation: Option<&Relocation<'_>>) -> Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        let other = fs::symlink_metadata(&to)
            .with_context(|| format!("Could not verify copied file: {}", from.display()))?;
        let matches = if kind.is_dir() && other.is_dir() && !other.file_type().is_symlink() {
            verify(&from, &to, relocation)?;
            true
        } else if kind.is_symlink() && other.file_type().is_symlink() {
            let target = fs::read_link(&from)?;
            let expected = if let Some(relocation) = relocation.filter(|_| target.is_absolute()) {
                PathBuf::from(relocation.path(&target.to_string_lossy())?)
            } else {
                target
            };
            same_link(&fs::read_link(&to)?, &expected)?
        } else if kind.is_file() && other.is_file() && !other.file_type().is_symlink() {
            if let Some(relocation) = relocation.filter(|_| entry.file_name() == "filelist.txt") {
                relocation.text(&fs::read_to_string(&from)?)? == fs::read_to_string(&to)?
            } else {
                entry.metadata()?.len() == other.len()
                    && file_contents_equal(&from, &to, MODEL_COMPARE_BUFFER)?
            }
        } else {
            false
        };
        if !matches {
            bail!("Could not verify copied file: {}", from.display());
        }
    }
    Ok(())
}
fn merge(source: &Path, destination: &Path) -> Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        match fs::symlink_metadata(&to) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => copy(&from, &to)?,
            Err(error) => return Err(error.into()),
            Ok(other) => {
                let kind = entry.file_type()?;
                if kind.is_dir() && other.is_dir() && !other.file_type().is_symlink() {
                    merge(&from, &to)?;
                } else if !kind.is_file()
                    || !other.is_file()
                    || other.file_type().is_symlink()
                    || entry.metadata()?.len() != other.len()
                    || !file_contents_equal(&from, &to, MODEL_COMPARE_BUFFER)?
                {
                    bail!(
                        "Destination contains a conflicting file: {}",
                        from.display()
                    );
                }
            }
        }
    }
    Ok(())
}
fn relocate(directory: &Path, paths: &Relocation<'_>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let file = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            relocate(&file, paths)?;
        } else if kind.is_file() && entry.file_name() == "filelist.txt" {
            fs::write(&file, paths.text(&fs::read_to_string(&file)?)?)?;
        } else if kind.is_symlink() {
            let target = fs::read_link(&file)?;
            if target.is_absolute() {
                let moved = PathBuf::from(paths.path(&target.to_string_lossy())?);
                if !same_link(&target, &moved)? {
                    // Preserve the link kind before removing the staged link.
                    #[cfg(windows)]
                    let directory_link = junction::exists(&file).unwrap_or(false) || file.is_dir();
                    remove_link(&file)?;
                    #[cfg(unix)]
                    {
                        std::os::unix::fs::symlink(moved, &file)?;
                    }
                    #[cfg(windows)]
                    {
                        if directory_link {
                            junction::create(moved, &file)?;
                        } else {
                            std::os::windows::fs::symlink_file(moved, &file)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
fn remove_link(path: &Path) -> Result<()> {
    #[cfg(windows)]
    if junction::exists(path).unwrap_or(false) {
        junction::delete(path)?;
        fs::remove_dir(path)?;
        return Ok(());
    }
    #[cfg(unix)]
    fs::remove_file(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if fs::symlink_metadata(path)?.file_attributes() & 0x10 != 0 {
            fs::remove_dir(path)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}
fn remove_tree(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(metadata) if metadata.file_type().is_symlink() => remove_link(path),
        Ok(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(path)?;
            Ok(())
        }
        Ok(_) => {
            fs::remove_file(path)?;
            Ok(())
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Journal {
    source: PathBuf,
    destination: PathBuf,
    stage: PathBuf,
    backup: PathBuf,
    prepared: bool,
    #[serde(default)]
    had_destination: bool,
}
impl Journal {
    fn check(&self) -> Result<()> {
        validate_move(&self.source, &self.destination)?;
        for path in [&self.stage, &self.backup] {
            if absolute(path)? == absolute(&self.source)?
                || absolute(path)? == absolute(&self.destination)?
            {
                bail!("Invalid migration staging path");
            }
        }
        let parent = self
            .destination
            .parent()
            .context("Invalid models destination")?;
        for (path, prefix) in [
            (&self.stage, ".applio-logs-move-"),
            (&self.backup, ".applio-logs-backup-"),
        ] {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .context("Invalid migration staging path")?;
            let id = name
                .strip_prefix(prefix)
                .context("Invalid migration staging path")?;
            Uuid::parse_str(id)?;
            if absolute(path.parent().context("Invalid migration staging path")?)?
                != absolute(parent)?
            {
                bail!("Invalid migration staging path");
            }
        }
        Ok(())
    }
}
fn recover(journal_file: &Path, committed: bool) -> Result<()> {
    let journal: Journal = serde_json::from_slice(&fs::read(journal_file)?)?;
    journal.check()?;
    if !committed && journal.prepared {
        if journal.backup.exists() {
            if journal.destination.exists() {
                if journal.stage.exists() {
                    bail!(
                        "Models migration recovery needs both staged copies; originals were kept"
                    );
                }
                fs::rename(&journal.destination, &journal.stage)?;
            }
            fs::rename(&journal.backup, &journal.destination)?;
        } else if !journal.had_destination
            && !journal.stage.exists()
            && journal.destination.exists()
        {
            fs::rename(&journal.destination, &journal.stage)?;
        }
    }
    remove_tree(&journal.stage)?;
    if committed {
        remove_tree(&journal.backup)?;
    }
    fs::remove_file(journal_file)?;
    Ok(())
}
fn move_directory(
    source: &Path,
    destination: &Path,
    data: &Path,
    journal_file: &Path,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    validate_move(source, destination)?;
    if !source.exists() || physical(source)? == physical(destination)? {
        fs::create_dir_all(destination)?;
        return commit();
    }
    let parent = destination
        .parent()
        .context("Models destination has no parent")?;
    fs::create_dir_all(parent)?;
    let mut journal = Journal {
        source: source.into(),
        destination: destination.into(),
        stage: parent.join(format!(".applio-logs-move-{}", Uuid::new_v4())),
        backup: parent.join(format!(".applio-logs-backup-{}", Uuid::new_v4())),
        prepared: false,
        had_destination: destination.exists(),
    };
    journal.check()?;
    atomic_json(journal_file, &serde_json::to_value(&journal)?)?;
    let result = (|| -> Result<()> {
        let from = physical(source)?;
        copy(&from, &journal.stage)?;
        verify(&from, &journal.stage, None)?;
        if destination.exists() {
            merge(destination, &journal.stage)?;
        }
        relocate(
            &journal.stage,
            &Relocation {
                source: absolute(source)?,
                physical: &from,
                destination,
                data,
            },
        )?;
        journal.prepared = true;
        atomic_json(journal_file, &serde_json::to_value(&journal)?)?;
        if destination.exists() {
            fs::rename(destination, &journal.backup)?;
        }
        fs::rename(&journal.stage, destination)?;
        commit()
    })();
    match result {
        Ok(()) => recover(journal_file, true),
        Err(error) => {
            recover(journal_file, false)
                .with_context(|| format!("Models move failed: {error:#}; rollback failed"))?;
            Err(error)
        }
    }
}
fn cleanup(source: &Path, destination: &Path, data: &Path) -> Result<()> {
    validate_move(source, destination)?;
    if !destination.is_dir() {
        bail!("The new logs folder is missing; the original files were kept.");
    }
    match fs::symlink_metadata(source) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(metadata) if metadata.file_type().is_symlink() && !source.exists() => {
            return remove_link(source)
        }
        _ => {}
    }
    let from = physical(source)?;
    let to = physical(destination)?;
    if from == to {
        return Ok(());
    }
    verify(
        &from,
        &to,
        Some(&Relocation {
            source: absolute(source)?,
            physical: &from,
            destination,
            data,
        }),
    )?;
    // Both canonical roots have been checked for overlap, drive roots and full
    // copied content. A failed verification leaves the original intact.
    remove_tree(&from)?;
    if fs::symlink_metadata(source).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        remove_link(source)?;
    }
    Ok(())
}
pub fn initialize(
    config: &ConfigStore,
    data: &Path,
    config_dir: &Path,
) -> Result<(PathBuf, Option<String>)> {
    let preferences = config.load()?;
    let destination = absolute(
        &preferences["logs_dir"]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| data.join("logs")),
    )?;
    let journal_file = config_dir.join("logs-move.json");
    let result = (|| -> Result<()> {
        if journal_file.exists() {
            let journal: Journal = serde_json::from_slice(&fs::read(&journal_file)?)?;
            let committed = preferences["logs_move_from"]
                .as_str()
                .unwrap_or_default()
                .is_empty()
                && physical(&journal.destination)? == physical(&destination)?;
            recover(&journal_file, committed)?;
        }
        let source = preferences["logs_move_from"]
            .as_str()
            .filter(|source| !source.is_empty());
        if let Some(source) = source {
            move_directory(Path::new(source), &destination, data, &journal_file, || {
                config
                    .modify(|value| {
                        value["logs_move_from"] = json!("");
                        value["logs_cleanup_from"] = json!(source);
                        Ok(())
                    })
                    .map(|_| ())
            })?;
        }
        let next = config.load()?;
        if let Some(source) = next["logs_cleanup_from"]
            .as_str()
            .filter(|source| !source.is_empty())
        {
            cleanup(Path::new(source), &destination, data)?;
            config.modify(|value| {
                value.as_object_mut().unwrap().remove("logs_cleanup_from");
                Ok(())
            })?;
        }
        Ok(())
    })();
    let error = result.err().map(|error| format!("{error:#}"));
    let pending = config.load()?;
    let active = if error.is_some() {
        pending["logs_move_from"]
            .as_str()
            .filter(|source| !source.is_empty())
            .map(PathBuf::from)
            .unwrap_or(destination)
    } else {
        destination
    };
    Ok((absolute(&active)?, error))
}

pub const LAYOUT_MARKER: &str = ".layout-v2";
const TRAINING_FIXTURES: &[&str] = &["mute", "mute_spin", "mute_spin-v2", "reference"];

pub struct LayoutRoots<'a> {
    pub code: &'a Path,
    pub data: &'a Path,
    pub config_dir: &'a Path,
    pub logs: &'a Path,
    pub models: &'a Path,
    pub training: &'a Path,
    pub weights: &'a Path,
    pub outputs: &'a Path,
}

fn is_linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn is_inference_model_file(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pth") => !name.starts_with("G_") && !name.starts_with("D_"),
        Some("onnx") => true,
        Some("index") => !name.contains("trained"),
        _ => false,
    }
}

fn is_training_dir_name(name: &str) -> bool {
    matches!(
        name,
        "0_gt_wavs"
            | "1_16k_wavs"
            | "2a_f0"
            | "2b-f0nsf"
            | "sliced_audios"
            | "sliced_audios_16k"
            | "f0"
            | "f0_voiced"
            | "extracted"
            | "eval"
    ) || name.starts_with("3_feature")
}

fn is_training_file_name(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    matches!(name, "filelist.txt" | "config.json" | "training_data.json")
        || name.starts_with("events.out.tfevents")
        || (ext.as_deref() == Some("pth") && (name.starts_with("G_") || name.starts_with("D_")))
        || (ext.as_deref() == Some("index") && name.contains("trained"))
}

fn scan_folder_roles(directory: &Path) -> Result<(bool, bool)> {
    let mut has_training = false;
    let mut has_models = false;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if is_linked(&metadata) {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".gitkeep" || name_str == ".DS_Store" {
            continue;
        }
        if metadata.is_dir() {
            if name_str.eq_ignore_ascii_case(".onnx-cache")
                || name_str
                    .get(..".onnx-export-".len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(".onnx-export-"))
            {
                continue;
            }
            if is_training_dir_name(&name_str) {
                has_training = true;
            } else {
                let (sub_train, sub_models) = scan_folder_roles(&path)?;
                has_training |= sub_train;
                has_models |= sub_models;
            }
        } else if metadata.is_file() {
            if is_inference_model_file(&name_str) {
                has_models = true;
            } else if is_training_file_name(&name_str) {
                has_training = true;
            }
        }
    }
    Ok((has_training, has_models))
}

fn copy_verified_keep_source(source: &Path, destination: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if is_linked(&metadata) {
        return Ok(());
    }
    if metadata.is_dir() {
        fs::create_dir_all(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_verified_keep_source(&entry.path(), &destination.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Ok(());
    }
    let source_len = metadata.len();
    if let Ok(dest_meta) = fs::symlink_metadata(destination) {
        if dest_meta.is_file()
            && !is_linked(&dest_meta)
            && dest_meta.len() == source_len
            && file_contents_equal(source, destination, MODEL_COMPARE_BUFFER)?
        {
            return Ok(());
        }
        return Ok(());
    }
    let parent = destination.parent().context("Destination has no parent")?;
    fs::create_dir_all(parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    io::copy(&mut fs::File::open(source)?, &mut staged)?;
    staged.as_file().sync_all()?;
    if let Err(error) = staged.persist_noclobber(destination) {
        if error.error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error.error.into());
        }
    }
    let verified = fs::symlink_metadata(destination)
        .is_ok_and(|meta| meta.is_file() && !is_linked(&meta) && meta.len() == source_len)
        && file_contents_equal(source, destination, MODEL_COMPARE_BUFFER)?;
    if !verified {
        bail!("Could not verify copied file: {}", source.display());
    }
    Ok(())
}

fn migrate_file(
    source: &Path,
    destination: &Path,
    relocation: Option<&Relocation<'_>>,
) -> Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if is_linked(&metadata) || !metadata.is_file() {
        return Ok(());
    }
    let name = source.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name == ".gitkeep" {
        return Ok(());
    }
    let parent = destination.parent().context("Destination has no parent")?;
    fs::create_dir_all(parent)?;

    if let Some(reloc) = relocation.filter(|_| name == "filelist.txt") {
        let rewritten = reloc.text(&fs::read_to_string(source)?)?;
        if let Ok(dest_meta) = fs::symlink_metadata(destination) {
            if dest_meta.is_file()
                && !is_linked(&dest_meta)
                && fs::read_to_string(destination).ok().as_deref() == Some(rewritten.as_str())
            {
                fs::remove_file(source)?;
            }
            return Ok(());
        }
        crate::app_runtime::publish(destination, rewritten.as_bytes(), false)?;
        if fs::read_to_string(destination)? != rewritten {
            bail!("Could not verify relocated filelist: {}", source.display());
        }
        fs::remove_file(source)?;
        return Ok(());
    }

    let source_len = metadata.len();
    if let Ok(dest_meta) = fs::symlink_metadata(destination) {
        if dest_meta.is_file()
            && !is_linked(&dest_meta)
            && dest_meta.len() == source_len
            && file_contents_equal(source, destination, MODEL_COMPARE_BUFFER)?
        {
            fs::remove_file(source)?;
        }
        return Ok(());
    }
    copy_verified_keep_source(source, destination)?;
    fs::remove_file(source)?;
    Ok(())
}

fn remove_dir_if_empty(directory: &Path) -> Result<()> {
    if directory.is_dir()
        && !fs::symlink_metadata(directory)?.file_type().is_symlink()
        && fs::read_dir(directory)?.next().is_none()
    {
        let _ = fs::remove_dir(directory);
    }
    Ok(())
}

fn migrate_tree(
    source: &Path,
    destination: &Path,
    relocation: Option<&Relocation<'_>>,
) -> Result<()> {
    if !source.exists() {
        return Ok(());
    }
    let metadata = fs::symlink_metadata(source)?;
    if is_linked(&metadata) || !metadata.is_dir() {
        return Ok(());
    }
    if destination.exists() && physical(source)? == physical(destination)? {
        return Ok(());
    }
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let name = entry.file_name();
        if name == ".gitkeep" {
            continue;
        }
        let item_meta = fs::symlink_metadata(&from)?;
        if is_linked(&item_meta) {
            continue;
        }
        let to = destination.join(&name);
        if item_meta.is_dir() {
            migrate_tree(&from, &to, relocation)?;
            remove_dir_if_empty(&from)?;
        } else if item_meta.is_file() {
            migrate_file(&from, &to, relocation)?;
        }
    }
    Ok(())
}

fn split_mixed_directory(
    source: &Path,
    models_dest: &Path,
    training_dest: &Path,
    relocation: &Relocation<'_>,
) -> Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".gitkeep" {
            continue;
        }
        let metadata = fs::symlink_metadata(&from)?;
        if is_linked(&metadata) {
            continue;
        }
        if metadata.is_file() {
            if name_str == "model_info.json" {
                // Keep model_info.json in both destinations when splitting so
                // inference metadata stays with the model and training resume keeps embedder info.
                copy_verified_keep_source(&from, &models_dest.join(&name))?;
                migrate_file(&from, &training_dest.join(&name), None)?;
            } else if is_inference_model_file(&name_str) {
                migrate_file(&from, &models_dest.join(&name), None)?;
            } else {
                migrate_file(&from, &training_dest.join(&name), Some(relocation))?;
            }
        } else if metadata.is_dir() {
            if name_str.eq_ignore_ascii_case(".onnx-cache") {
                migrate_tree(&from, &models_dest.join(&name), None)?;
            } else if is_training_dir_name(&name_str) {
                migrate_tree(&from, &training_dest.join(&name), Some(relocation))?;
            } else {
                let (sub_train, sub_models) = scan_folder_roles(&from)?;
                match (sub_train, sub_models) {
                    (false, true) => migrate_tree(&from, &models_dest.join(&name), None)?,
                    (true, true) => split_mixed_directory(
                        &from,
                        &models_dest.join(&name),
                        &training_dest.join(&name),
                        relocation,
                    )?,
                    _ => migrate_tree(&from, &training_dest.join(&name), Some(relocation))?,
                }
            }
            remove_dir_if_empty(&from)?;
        }
    }
    remove_dir_if_empty(source)?;
    Ok(())
}

fn migrate_logs_root(log_root: &Path, roots: &LayoutRoots<'_>) -> Result<()> {
    if !log_root.exists() {
        return Ok(());
    }
    let root_meta = fs::symlink_metadata(log_root)?;
    if is_linked(&root_meta) || !root_meta.is_dir() {
        return Ok(());
    }
    let log_phys = physical(log_root)?;
    for target in [roots.models, roots.training, roots.weights, roots.outputs] {
        if target.exists() && physical(target)? == log_phys {
            return Ok(());
        }
    }
    for entry in fs::read_dir(log_root)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".gitkeep"
            || name_str == ".DS_Store"
            || name_str.starts_with(".applio-")
            || TRAINING_FIXTURES.contains(&name_str.as_ref())
        {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)?;
        if is_linked(&metadata) {
            eprintln!(
                "Skipping linked folder during layout migration: {}",
                path.display()
            );
            continue;
        }
        if metadata.is_file() {
            if is_inference_model_file(&name_str) {
                migrate_file(&path, &roots.models.join(&name), None)?;
            } else if is_training_file_name(&name_str) {
                let reloc = Relocation {
                    source: absolute(log_root)?,
                    physical: &log_phys,
                    destination: roots.training,
                    data: roots.data,
                };
                migrate_file(&path, &roots.training.join(&name), Some(&reloc))?;
            }
            continue;
        }
        if !metadata.is_dir() {
            continue;
        }
        if name_str == "zips" {
            remove_dir_if_empty(&path)?;
            continue;
        }
        let (has_training, has_models) = scan_folder_roles(&path)?;
        match (has_training, has_models) {
            (false, false) => {
                remove_dir_if_empty(&path)?;
            }
            (false, true) => {
                migrate_tree(&path, &roots.models.join(&name), None)?;
                remove_dir_if_empty(&path)?;
            }
            (true, false) => {
                let folder_phys = physical(&path)?;
                let train_dest = roots.training.join(&name);
                let reloc = Relocation {
                    source: absolute(&path)?,
                    physical: &folder_phys,
                    destination: &train_dest,
                    data: roots.data,
                };
                migrate_tree(&path, &train_dest, Some(&reloc))?;
                remove_dir_if_empty(&path)?;
            }
            (true, true) => {
                let folder_phys = physical(&path)?;
                let model_dest = roots.models.join(&name);
                let train_dest = roots.training.join(&name);
                let reloc = Relocation {
                    source: absolute(&path)?,
                    physical: &folder_phys,
                    destination: &train_dest,
                    data: roots.data,
                };
                split_mixed_directory(&path, &model_dest, &train_dest, &reloc)?;
            }
        }
    }
    Ok(())
}

fn confined_subpath(raw: &str) -> Option<PathBuf> {
    let mut output = PathBuf::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => output.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    (!output.as_os_str().is_empty()).then_some(output)
}

fn starts_with_fixture(rel: &Path) -> bool {
    rel.components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .is_some_and(|first| TRAINING_FIXTURES.contains(&first))
}

fn is_clearly_training_rel(rel: &Path) -> bool {
    if let Some(name) = rel.file_name().and_then(|n| n.to_str()) {
        if is_training_file_name(name) {
            return true;
        }
    }
    rel.components()
        .filter_map(|c| c.as_os_str().to_str())
        .any(is_training_dir_name)
}

struct RebasePaths<'a> {
    roots: &'a LayoutRoots<'a>,
    log_roots: Vec<PathBuf>,
    audio_roots: Vec<PathBuf>,
    weight_roots: Vec<PathBuf>,
    protected: Vec<PathBuf>,
}

fn push_root_variants(list: &mut Vec<PathBuf>, candidate: &Path) {
    if let Ok(abs) = absolute(candidate) {
        if !list.contains(&abs) {
            list.push(abs);
        }
    }
    if let Ok(phys) = physical(candidate) {
        if !list.contains(&phys) {
            list.push(phys);
        }
    }
}

impl<'a> RebasePaths<'a> {
    fn new(roots: &'a LayoutRoots<'a>, log_roots: &[PathBuf]) -> Self {
        let mut audio_roots = Vec::new();
        push_root_variants(&mut audio_roots, &roots.data.join("assets/audios"));
        let mut weight_roots = Vec::new();
        push_root_variants(&mut weight_roots, &roots.data.join("rvc/models"));
        let mut protected = Vec::new();
        for dir in [roots.models, roots.training, roots.weights, roots.outputs] {
            push_root_variants(&mut protected, dir);
        }
        Self {
            roots,
            log_roots: log_roots.to_vec(),
            audio_roots,
            weight_roots,
            protected,
        }
    }
}

fn rebase_logs_string(value: &str, ctx: &RebasePaths<'_>) -> String {
    let roots = ctx.roots;
    let log_roots = &ctx.log_roots;
    let normalized = value.replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("logs/") {
        let Some(rel) = confined_subpath(rest) else {
            return value.to_owned();
        };
        if starts_with_fixture(&rel) {
            return value.to_owned();
        }
        let slash = rel.to_string_lossy().replace('\\', "/");
        let in_legacy = log_roots.iter().any(|root| root.join(&rel).exists());
        if is_clearly_training_rel(&rel) {
            if roots.training.join(&rel).exists() || !in_legacy {
                return format!("training/{slash}");
            }
        } else if roots.models.join(&rel).exists() {
            return format!("models/{slash}");
        } else if roots.training.join(&rel).exists() && !in_legacy {
            return format!("training/{slash}");
        }
        return value.to_owned();
    }
    let path = Path::new(value);
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return value.to_owned();
    }
    let Ok(abs) = absolute(path) else {
        return value.to_owned();
    };
    for protected in &ctx.protected {
        if abs.starts_with(protected) {
            return value.to_owned();
        }
    }
    for log_root in log_roots {
        if let Ok(rel) = abs.strip_prefix(log_root) {
            if rel.as_os_str().is_empty() || starts_with_fixture(rel) {
                return value.to_owned();
            }
            let in_legacy = abs.exists();
            if is_clearly_training_rel(rel) && (roots.training.join(rel).exists() || !in_legacy) {
                return roots.training.join(rel).to_string_lossy().into_owned();
            } else if roots.models.join(rel).exists() {
                return roots.models.join(rel).to_string_lossy().into_owned();
            } else if roots.training.join(rel).exists() && !in_legacy {
                return roots.training.join(rel).to_string_lossy().into_owned();
            }
            return value.to_owned();
        }
    }
    for audio_root in &ctx.audio_roots {
        if let Ok(rel) = abs.strip_prefix(audio_root) {
            if rel.as_os_str().is_empty() {
                return value.to_owned();
            }
            let dest = roots.outputs.join(rel);
            if dest.exists() {
                return dest.to_string_lossy().into_owned();
            }
            return value.to_owned();
        }
    }
    for weight_root in &ctx.weight_roots {
        if let Ok(rel) = abs.strip_prefix(weight_root) {
            if rel.as_os_str().is_empty() {
                return value.to_owned();
            }
            let dest = roots.weights.join(rel);
            if dest.exists() {
                return dest.to_string_lossy().into_owned();
            }
            return value.to_owned();
        }
    }
    value.to_owned()
}

fn rebase_json_strings(value: &mut Value, ctx: &RebasePaths<'_>) -> bool {
    match value {
        Value::String(text) => {
            let updated = rebase_logs_string(text, ctx);
            if updated != *text {
                *text = updated;
                true
            } else {
                false
            }
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= rebase_json_strings(item, ctx);
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for item in map.values_mut() {
                changed |= rebase_json_strings(item, ctx);
            }
            changed
        }
        _ => false,
    }
}

fn rebase_saved_configs(roots: &LayoutRoots<'_>, log_roots: &[PathBuf]) -> Result<()> {
    let ctx = RebasePaths::new(roots, log_roots);
    let config_path = roots.config_dir.join("config.json");
    if config_path.is_file() {
        if let Ok(mut config_val) = serde_json::from_slice::<Value>(&fs::read(&config_path)?) {
            if let Some(obj) = config_val.as_object_mut() {
                let mut changed = false;
                for (key, val) in obj.iter_mut() {
                    if matches!(
                        key.as_str(),
                        "logs_dir" | "logs_move_from" | "logs_cleanup_from" | "version"
                    ) {
                        continue;
                    }
                    changed |= rebase_json_strings(val, &ctx);
                }
                if changed {
                    obj.remove("version");
                    atomic_json(&config_path, &config_val)?;
                }
            }
        }
    }

    let presets_path = roots.config_dir.join("model-presets.json");
    if presets_path.is_file() {
        if let Ok(mut presets_val) = serde_json::from_slice::<Value>(&fs::read(&presets_path)?) {
            if let Some(presets) = presets_val
                .get_mut("presets")
                .and_then(Value::as_object_mut)
            {
                let original = std::mem::take(presets);
                let mut updated = serde_json::Map::with_capacity(original.len());
                let mut changed = false;
                for (key, mut entry) in original {
                    changed |= rebase_json_strings(&mut entry, &ctx);
                    let new_key = if let Some((scope, model)) = key.split_once(':') {
                        let rebased = rebase_logs_string(model, &ctx);
                        format!("{scope}:{rebased}")
                    } else {
                        key.clone()
                    };
                    if new_key != key {
                        changed = true;
                        updated.entry(new_key).or_insert(entry);
                    } else {
                        updated.insert(key, entry);
                    }
                }
                *presets = updated;
                if changed {
                    atomic_json(&presets_path, &presets_val)?;
                }
            }
        }
    }

    let jobs_path = roots.config_dir.join("jobs.json");
    if jobs_path.is_file() {
        if let Ok(mut jobs_val) = serde_json::from_slice::<Value>(&fs::read(&jobs_path)?) {
            if let Some(jobs) = jobs_val.as_array_mut() {
                let mut changed = false;
                for job in jobs {
                    let Some(obj) = job.as_object_mut() else {
                        continue;
                    };
                    for field in ["params", "result", "outputFile"] {
                        if let Some(val) = obj.get_mut(field) {
                            changed |= rebase_json_strings(val, &ctx);
                        }
                    }
                }
                if changed {
                    atomic_json(&jobs_path, &jobs_val)?;
                }
            }
        }
    }
    Ok(())
}

fn collect_log_roots(roots: &LayoutRoots<'_>) -> Vec<PathBuf> {
    let data_logs = roots.data.join("logs");
    let mut log_roots = Vec::new();
    for candidate in [roots.logs, data_logs.as_path()] {
        push_root_variants(&mut log_roots, candidate);
    }
    log_roots
}

pub fn migrate_layout(roots: &LayoutRoots<'_>) -> Result<()> {
    let marker = roots.config_dir.join(LAYOUT_MARKER);
    if fs::symlink_metadata(&marker).is_ok_and(|meta| meta.is_file() && !is_linked(&meta)) {
        migrate_legacy_weights(roots.data, roots.weights)?;
        let log_roots = collect_log_roots(roots);
        rebase_saved_configs(roots, &log_roots)?;
        return Ok(());
    }
    fs::create_dir_all(roots.config_dir)?;
    for directory in [roots.models, roots.training, roots.weights, roots.outputs] {
        fs::create_dir_all(directory)?;
    }

    let data_logs = roots.data.join("logs");
    let code_logs = roots.code.join("logs");
    for fixture in TRAINING_FIXTURES {
        let dest = roots.training.join(fixture);
        if !dest.exists() {
            for candidate_root in [roots.logs, data_logs.as_path(), code_logs.as_path()] {
                let candidate = candidate_root.join(fixture);
                if candidate.is_dir()
                    && fs::symlink_metadata(&candidate).is_ok_and(|m| !is_linked(&m))
                {
                    copy_verified_keep_source(&candidate, &dest)?;
                    break;
                }
            }
        }
    }

    let mut seen_phys = Vec::new();
    let mut log_roots_for_rebase = Vec::new();
    for candidate in [roots.logs, data_logs.as_path()] {
        if let Ok(abs) = absolute(candidate) {
            if !log_roots_for_rebase.contains(&abs) {
                log_roots_for_rebase.push(abs);
            }
        }
        if candidate.exists() {
            if let Ok(phys) = physical(candidate) {
                if !log_roots_for_rebase.contains(&phys) {
                    log_roots_for_rebase.push(phys.clone());
                }
                if !seen_phys.contains(&phys) {
                    seen_phys.push(phys);
                    migrate_logs_root(candidate, roots)?;
                }
            }
        }
    }

    migrate_legacy_weights(roots.data, roots.weights)?;
    migrate_tree(&roots.data.join("assets/audios"), roots.outputs, None)?;
    rebase_saved_configs(roots, &log_roots_for_rebase)?;

    crate::app_runtime::publish(&marker, b"layout-v2\n", true)?;
    Ok(())
}

fn prune_empty_or_ignorable_dirs(directory: &Path) -> Result<bool> {
    let meta = match fs::symlink_metadata(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error.into()),
        Ok(meta) => meta,
    };
    if is_linked(&meta) || !meta.is_dir() {
        return Ok(false);
    }
    let mut ignorable_files = Vec::new();
    let mut has_remaining = false;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let entry_meta = fs::symlink_metadata(&path)?;
        if is_linked(&entry_meta) {
            has_remaining = true;
        } else if entry_meta.is_dir() {
            if !prune_empty_or_ignorable_dirs(&path)? {
                has_remaining = true;
            }
        } else {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str == ".gitkeep" || name_str == ".DS_Store" {
                ignorable_files.push(path);
            } else {
                has_remaining = true;
            }
        }
    }
    if has_remaining {
        return Ok(false);
    }
    for file in ignorable_files {
        let _ = fs::remove_file(file);
    }
    fs::remove_dir(directory)?;
    Ok(true)
}

/// Migrate `<data>/rvc/models/**` into `weights` when `<data>/rvc/models` is a
/// real directory, pruning empty legacy folders without creating a symlink.
fn migrate_legacy_weights(data: &Path, weights: &Path) -> Result<()> {
    let legacy = absolute(&data.join("rvc/models"))?;
    let target = absolute(weights)?;
    fs::create_dir_all(&target)?;
    if legacy == target {
        return Ok(());
    }
    match fs::symlink_metadata(&legacy) {
        Ok(meta) if is_linked(&meta) => {
            if legacy.exists() && physical(&legacy)? == physical(&target)? {
                remove_link(&legacy)?;
                if let Some(parent) = legacy.parent() {
                    remove_dir_if_empty(parent)?;
                }
            }
            Ok(())
        }
        Ok(meta) if meta.is_dir() => {
            if physical(&legacy)? == physical(&target)? {
                return Ok(());
            }
            migrate_tree(&legacy, &target, None)?;
            if prune_empty_or_ignorable_dirs(&legacy)? {
                if let Some(parent) = legacy.parent() {
                    remove_dir_if_empty(parent)?;
                }
            }
            Ok(())
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_move_verifies_equal_contents_and_relocates_training_paths() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path();
        let source = data.join("logs");
        let destination = data.join("relocated");
        let journal = data.join("journal.json");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        let checkpoint = vec![7; MODEL_COMPARE_BUFFER + 17];
        fs::write(source.join("voice.pth"), &checkpoint).unwrap();
        fs::write(destination.join("voice.pth"), &checkpoint).unwrap();
        fs::write(destination.join("extra.index"), b"index").unwrap();
        let filelist = "logs/voice.pth||external|logs/voice.pth|logs/keep-as-metadata\r\n";
        fs::write(source.join("filelist.txt"), filelist).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(source.join("voice.pth"), source.join("voice-link")).unwrap();

        move_directory(&source, &destination, data, &journal, || Ok(())).unwrap();
        assert!(!journal.exists());
        assert_eq!(fs::read(destination.join("voice.pth")).unwrap(), checkpoint);
        assert_eq!(fs::read(destination.join("extra.index")).unwrap(), b"index");
        let moved = destination
            .join("voice.pth")
            .to_string_lossy()
            .replace('\\', "/");
        assert_eq!(
            fs::read_to_string(destination.join("filelist.txt")).unwrap(),
            format!("{moved}||external|{moved}|logs/keep-as-metadata\n")
        );
        #[cfg(unix)]
        assert_eq!(
            fs::read_link(destination.join("voice-link")).unwrap(),
            destination.join("voice.pth")
        );

        let mut changed = checkpoint.clone();
        *changed.last_mut().unwrap() = 6;
        fs::write(destination.join("voice.pth"), changed).unwrap();
        assert!(cleanup(&source, &destination, data).is_err());
        assert_eq!(fs::read(source.join("voice.pth")).unwrap(), checkpoint);
        fs::write(destination.join("voice.pth"), &checkpoint).unwrap();
        cleanup(&source, &destination, data).unwrap();
        assert!(!source.exists());
    }

    #[test]
    fn model_move_rolls_back_a_conflict_or_failed_preferences_write() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path();
        let source = data.join("logs");
        let destination = data.join("relocated");
        let journal = data.join("journal.json");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(source.join("voice.pth"), b"source").unwrap();
        fs::write(destination.join("voice.pth"), b"target").unwrap();
        fs::write(destination.join("extra.index"), b"index").unwrap();

        let error = move_directory(&source, &destination, data, &journal, || {
            panic!("preferences cannot be committed when the destination conflicts");
        })
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("Destination contains a conflicting file"));
        assert!(!journal.exists());
        assert_eq!(fs::read(destination.join("voice.pth")).unwrap(), b"target");
        assert_eq!(fs::read(source.join("voice.pth")).unwrap(), b"source");

        fs::remove_file(destination.join("voice.pth")).unwrap();
        let error = move_directory(&source, &destination, data, &journal, || {
            bail!("injected preferences write failure");
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "injected preferences write failure");
        assert!(!journal.exists());
        assert!(!destination.join("voice.pth").exists());
        assert_eq!(fs::read(destination.join("extra.index")).unwrap(), b"index");
        assert_eq!(fs::read(source.join("voice.pth")).unwrap(), b"source");
    }

    #[test]
    fn layout_v2_migration_splits_logs_migrates_weights_and_outputs_and_rebases_json() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let code = root.join("code");
        let data = root.join("data");
        let config_dir = root.join("config");
        let logs = data.join("logs");
        let models = data.join("models");
        let training = data.join("training");
        let weights = data.join("weights");
        let outputs = data.join("outputs");

        let write = |path: &Path, bytes: &[u8]| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        };

        // Fixtures in logs/ and code/logs/
        write(&logs.join("mute/sliced_audios/mute40000.wav"), b"mute-wav");
        write(&code.join("logs/reference/pitch_coarse.npy"), b"ref-pitch");

        // 1. Mixed folder with BOTH training scratch + inference exports
        write(&logs.join("voice/G_100.pth"), b"gen-ckpt");
        write(&logs.join("voice/D_100.pth"), b"disc-ckpt");
        write(&logs.join("voice/voice_10e_1s.pth"), b"infer-ckpt");
        write(&logs.join("voice/voice.index"), b"infer-index");
        write(&logs.join("voice/trained_IVF.index"), b"train-index");
        write(
            &logs.join("voice/model_info.json"),
            br#"{"embedder_model":"spin","speakers_id":1}"#,
        );
        write(&logs.join("voice/config.json"), br#"{"train":{}}"#);
        write(&logs.join("voice/extracted/0.npy"), b"feat-0");
        let abs_slice = logs
            .join("voice/sliced_audios/0.wav")
            .to_string_lossy()
            .replace('\\', "/");
        let mute_slice = logs
            .join("mute/sliced_audios/mute40000.wav")
            .to_string_lossy()
            .replace('\\', "/");
        let filelist = format!("{abs_slice}|logs/voice/extracted/0.npy|||0\n{mute_slice}||||0\n");
        write(&logs.join("voice/filelist.txt"), filelist.as_bytes());

        // 2. Pure inference folder
        write(&logs.join("aria/aria.onnx"), b"onnx-model");
        write(&logs.join("aria/aria.index"), b"aria-index");
        write(&logs.join("aria/model_info.json"), br#"{"speakers_id":1}"#);

        // 3. Pure training folder
        write(&logs.join("wip/G_10.pth"), b"wip-gen");
        write(&logs.join("wip/0_gt_wavs/a.wav"), b"gt");
        write(&logs.join("wip/3_feature768/a.npy"), b"feat768");
        write(&logs.join("wip/config.json"), br#"{}"#);
        write(&logs.join("wip/model_info.json"), br#"{"speakers_id":1}"#);

        // 4. Top-level blended model + empty zips dir
        write(&logs.join("fusion.pth"), b"blended");
        fs::create_dir_all(logs.join("zips")).unwrap();

        // 5. Legacy weights under data/rvc/models/** (including a placeholder .gitkeep)
        write(
            &data.join("rvc/models/pretraineds/hifi-gan/f0G40k.pth"),
            b"hifigan-g",
        );
        write(&data.join("rvc/models/pretraineds/.gitkeep"), b"");
        write(
            &data.join("rvc/models/embedders/contentvec/config.json"),
            b"{}",
        );
        write(&data.join("rvc/models/predictors/rmvpe.pt"), b"rmvpe");
        write(&data.join("rvc/models/formant/stftpitchshift"), b"formant");
        write(&data.join("rvc/models/uvr/mdx-main/model.onnx"), b"uvr");

        // 6. Legacy audios under data/assets/audios/** (including _uploads and .gitkeep)
        write(&data.join("assets/audios/sample.wav"), b"sample-audio");
        write(
            &data.join("assets/audios/_uploads/staged.wav"),
            b"staged-upload",
        );
        write(&data.join("assets/audios/audio-others/.gitkeep"), b"");

        // 7. Config, model-presets, and jobs referencing legacy logs/
        let custom_pref = root.join("custom-logs-pref");
        write(
            &config_dir.join("config.json"),
            serde_json::to_string_pretty(&json!({
                "logs_dir": custom_pref,
                "realtime": {
                    "model_file": "logs/voice/voice_10e_1s.pth",
                    "index_file": "logs\\voice\\voice.index"
                }
            }))
            .unwrap()
            .as_bytes(),
        );
        write(
            &config_dir.join("model-presets.json"),
            serde_json::to_string_pretty(&json!({
                "version": 1,
                "presets": {
                    "conversion:logs/voice/voice_10e_1s.pth": {
                        "indexPath": "logs/voice/voice.index",
                        "pitch": 3
                    },
                    "realtime:logs/ghost/missing.pth": {
                        "indexPath": "logs/ghost/missing.index"
                    }
                }
            }))
            .unwrap()
            .as_bytes(),
        );
        write(
            &config_dir.join("jobs.json"),
            serde_json::to_string_pretty(&json!([
                {
                    "id": "00000000-0000-0000-0000-000000000001",
                    "type": "train",
                    "status": "done",
                    "createdAt": "2026-01-01T00:00:00.000Z",
                    "updatedAt": "2026-01-01T00:01:00.000Z",
                    "params": {
                        "modelName": "voice",
                        "checkpoint": "logs/voice/G_100.pth"
                    },
                    "logs": ["Saved logs/voice/voice_10e_1s.pth"],
                    "outputFile": "logs/voice/voice_10e_1s.pth",
                    "result": {"file": "logs/fusion.pth"}
                }
            ]))
            .unwrap()
            .as_bytes(),
        );

        let roots = LayoutRoots {
            code: &code,
            data: &data,
            config_dir: &config_dir,
            logs: &logs,
            models: &models,
            training: &training,
            weights: &weights,
            outputs: &outputs,
        };
        migrate_layout(&roots).unwrap();
        assert!(config_dir.join(LAYOUT_MARKER).is_file());

        // Mixed folder assertions
        assert_eq!(
            fs::read(models.join("voice/voice_10e_1s.pth")).unwrap(),
            b"infer-ckpt"
        );
        assert_eq!(
            fs::read(models.join("voice/voice.index")).unwrap(),
            b"infer-index"
        );
        assert!(models.join("voice/model_info.json").is_file());
        assert!(!models.join("voice/G_100.pth").exists());
        assert!(!models.join("voice/D_100.pth").exists());
        assert!(!models.join("voice/trained_IVF.index").exists());
        assert!(!models.join("voice/extracted").exists());

        assert_eq!(
            fs::read(training.join("voice/G_100.pth")).unwrap(),
            b"gen-ckpt"
        );
        assert_eq!(
            fs::read(training.join("voice/D_100.pth")).unwrap(),
            b"disc-ckpt"
        );
        assert_eq!(
            fs::read(training.join("voice/trained_IVF.index")).unwrap(),
            b"train-index"
        );
        assert_eq!(
            fs::read(training.join("voice/extracted/0.npy")).unwrap(),
            b"feat-0"
        );
        assert!(training.join("voice/config.json").is_file());
        assert!(training.join("voice/model_info.json").is_file());
        assert!(!training.join("voice/voice_10e_1s.pth").exists());
        assert!(!training.join("voice/voice.index").exists());
        assert!(!logs.join("voice").exists());
        assert!(logs.is_dir());

        let expected_slice = training
            .join("voice/sliced_audios/0.wav")
            .to_string_lossy()
            .replace('\\', "/");
        let expected_feat = training
            .join("voice/extracted/0.npy")
            .to_string_lossy()
            .replace('\\', "/");
        assert_eq!(
            fs::read_to_string(training.join("voice/filelist.txt")).unwrap(),
            format!("{expected_slice}|{expected_feat}|||0\n{mute_slice}||||0\n")
        );

        // Pure inference & pure training & top-level assertions
        assert!(models.join("aria/aria.onnx").is_file());
        assert!(models.join("aria/aria.index").is_file());
        assert!(models.join("aria/model_info.json").is_file());
        assert!(!training.join("aria").exists());
        assert!(!logs.join("aria").exists());

        assert!(training.join("wip/G_10.pth").is_file());
        assert!(training.join("wip/0_gt_wavs/a.wav").is_file());
        assert!(training.join("wip/3_feature768/a.npy").is_file());
        assert!(training.join("wip/model_info.json").is_file());
        assert!(!models.join("wip").exists());
        assert!(!logs.join("wip").exists());

        assert_eq!(fs::read(models.join("fusion.pth")).unwrap(), b"blended");
        assert!(!logs.join("fusion.pth").exists());
        assert!(!logs.join("zips").exists());

        // Fixtures preserved in logs/ and ensured in training/
        assert!(logs.join("mute/sliced_audios/mute40000.wav").is_file());
        assert!(training.join("mute/sliced_audios/mute40000.wav").is_file());
        assert!(training.join("reference/pitch_coarse.npy").is_file());

        // Weights and outputs assertions (weights migrated into weights/; no rvc/models symlink required)
        assert_eq!(
            fs::read(weights.join("pretraineds/hifi-gan/f0G40k.pth")).unwrap(),
            b"hifigan-g"
        );
        assert!(weights.join("embedders/contentvec/config.json").is_file());
        assert!(weights.join("predictors/rmvpe.pt").is_file());
        assert!(weights.join("formant/stftpitchshift").is_file());
        assert_eq!(
            fs::read(weights.join("uvr/mdx-main/model.onnx")).unwrap(),
            b"uvr"
        );
        assert!(!data.join("rvc/models").exists());
        assert!(!data.join("rvc").exists());

        assert_eq!(
            fs::read(outputs.join("sample.wav")).unwrap(),
            b"sample-audio"
        );
        assert_eq!(
            fs::read(outputs.join("_uploads/staged.wav")).unwrap(),
            b"staged-upload"
        );
        assert!(data.join("assets/audios/audio-others/.gitkeep").is_file());

        // JSON rebasing assertions
        let saved_config: Value =
            serde_json::from_slice(&fs::read(config_dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(saved_config["logs_dir"], json!(custom_pref));
        assert_eq!(
            saved_config["realtime"]["model_file"],
            "models/voice/voice_10e_1s.pth"
        );
        assert_eq!(
            saved_config["realtime"]["index_file"],
            "models/voice/voice.index"
        );

        let saved_presets: Value =
            serde_json::from_slice(&fs::read(config_dir.join("model-presets.json")).unwrap())
                .unwrap();
        assert_eq!(
            saved_presets["presets"]["conversion:models/voice/voice_10e_1s.pth"]["indexPath"],
            "models/voice/voice.index"
        );
        assert!(saved_presets["presets"]
            .get("conversion:logs/voice/voice_10e_1s.pth")
            .is_none());
        assert_eq!(
            saved_presets["presets"]["realtime:logs/ghost/missing.pth"]["indexPath"],
            "logs/ghost/missing.index"
        );

        let saved_jobs: Value =
            serde_json::from_slice(&fs::read(config_dir.join("jobs.json")).unwrap()).unwrap();
        assert_eq!(
            saved_jobs[0]["params"]["checkpoint"],
            "training/voice/G_100.pth"
        );
        assert_eq!(saved_jobs[0]["outputFile"], "models/voice/voice_10e_1s.pth");
        assert_eq!(saved_jobs[0]["result"]["file"], "models/fusion.pth");
        assert_eq!(
            saved_jobs[0]["logs"][0],
            "Saved logs/voice/voice_10e_1s.pth"
        );

        // Idempotency: a new file added to logs/ after marker is NOT re-migrated
        write(&logs.join("post_marker/keep.pth"), b"stay");
        migrate_layout(&roots).unwrap();
        assert!(logs.join("post_marker/keep.pth").is_file());

        // Early-path rebasing when .layout-v2 already exists: absolute legacy
        // assets/audios (including _uploads) and rvc/models paths are rewritten
        // in config, presets, and jobs while protected keys and missing files stay untouched.
        let legacy_audio = data.join("assets/audios/sample.wav");
        let legacy_upload = data.join("assets/audios/_uploads/staged.wav");
        let legacy_missing_audio = data.join("assets/audios/missing.wav");
        let legacy_weight = data.join("rvc/models/pretraineds/hifi-gan/f0G40k.pth");
        let legacy_uvr = data.join("rvc/models/uvr/mdx-main/model.onnx");
        let legacy_missing_weight = data.join("rvc/models/pretraineds/missing.pth");
        let logs_dir_protected = data.join("assets/audios/sample.wav");

        write(
            &config_dir.join("config.json"),
            serde_json::to_string_pretty(&json!({
                "logs_dir": logs_dir_protected,
                "logs_move_from": legacy_weight,
                "logs_cleanup_from": legacy_audio,
                "realtime": {
                    "input_wav": legacy_upload,
                    "missing_wav": legacy_missing_audio
                }
            }))
            .unwrap()
            .as_bytes(),
        );
        write(
            &config_dir.join("model-presets.json"),
            serde_json::to_string_pretty(&json!({
                "version": 1,
                "presets": {
                    format!("conversion:{}", legacy_weight.display()): {
                        "audioPath": legacy_audio,
                        "missingWeight": legacy_missing_weight
                    }
                }
            }))
            .unwrap()
            .as_bytes(),
        );
        write(
            &config_dir.join("jobs.json"),
            serde_json::to_string_pretty(&json!([
                {
                    "id": "00000000-0000-0000-0000-000000000002",
                    "type": "other",
                    "status": "done",
                    "createdAt": "2026-01-01T00:00:00.000Z",
                    "updatedAt": "2026-01-01T00:01:00.000Z",
                    "params": {
                        "inputPath": legacy_upload,
                        "gPretrainedPath": legacy_weight,
                        "missingPath": legacy_missing_audio
                    },
                    "outputFile": legacy_audio,
                    "result": {
                        "uvrModel": legacy_uvr
                    }
                }
            ]))
            .unwrap()
            .as_bytes(),
        );

        migrate_layout(&roots).unwrap();

        let rebased_config: Value =
            serde_json::from_slice(&fs::read(config_dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(rebased_config["logs_dir"], json!(logs_dir_protected));
        assert_eq!(rebased_config["logs_move_from"], json!(legacy_weight));
        assert_eq!(rebased_config["logs_cleanup_from"], json!(legacy_audio));
        assert_eq!(
            rebased_config["realtime"]["input_wav"],
            json!(outputs.join("_uploads/staged.wav"))
        );
        assert_eq!(
            rebased_config["realtime"]["missing_wav"],
            json!(legacy_missing_audio)
        );

        let rebased_presets: Value =
            serde_json::from_slice(&fs::read(config_dir.join("model-presets.json")).unwrap())
                .unwrap();
        let expected_preset_key = format!(
            "conversion:{}",
            weights.join("pretraineds/hifi-gan/f0G40k.pth").display()
        );
        assert_eq!(
            rebased_presets["presets"][&expected_preset_key]["audioPath"],
            json!(outputs.join("sample.wav"))
        );
        assert_eq!(
            rebased_presets["presets"][&expected_preset_key]["missingWeight"],
            json!(legacy_missing_weight)
        );

        let rebased_jobs: Value =
            serde_json::from_slice(&fs::read(config_dir.join("jobs.json")).unwrap()).unwrap();
        assert_eq!(
            rebased_jobs[0]["params"]["inputPath"],
            json!(outputs.join("_uploads/staged.wav"))
        );
        assert_eq!(
            rebased_jobs[0]["params"]["gPretrainedPath"],
            json!(weights.join("pretraineds/hifi-gan/f0G40k.pth"))
        );
        assert_eq!(
            rebased_jobs[0]["params"]["missingPath"],
            json!(legacy_missing_audio)
        );
        assert_eq!(
            rebased_jobs[0]["outputFile"],
            json!(outputs.join("sample.wav"))
        );
        assert_eq!(
            rebased_jobs[0]["result"]["uvrModel"],
            json!(weights.join("uvr/mdx-main/model.onnx"))
        );

        // Second pass on early .layout-v2 path is idempotent (no further mutations).
        let before_jobs = fs::read(config_dir.join("jobs.json")).unwrap();
        migrate_layout(&roots).unwrap();
        assert_eq!(fs::read(config_dir.join("jobs.json")).unwrap(), before_jobs);
    }
}
