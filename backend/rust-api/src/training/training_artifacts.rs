//! Validate this run's inference export instead of accepting stale exports or
//! optimizer/discriminator checkpoints as a successfully trained voice model.
use anyhow::{bail, Result};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::SystemTime,
};
#[derive(Eq, PartialEq)]
pub struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    changed: Option<(i64, i64)>,
}
pub fn snapshot(directory: &Path) -> Result<HashMap<String, Stamp>> {
    let mut result = HashMap::new();
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(result),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_file() || !name.ends_with(".pth") {
            continue;
        }
        let metadata = entry.metadata()?;
        #[cfg(unix)]
        let changed = {
            use std::os::unix::fs::MetadataExt;
            Some((metadata.ctime(), metadata.ctime_nsec()))
        };
        #[cfg(not(unix))]
        let changed = None;
        result.insert(
            name,
            Stamp {
                size: metadata.len(),
                modified: metadata.modified().ok(),
                created: metadata.created().ok(),
                changed,
            },
        );
    }
    Ok(result)
}
pub fn trained(
    directory: &Path,
    name: &str,
    before: &HashMap<String, Stamp>,
    epochs: u64,
) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    for (file, stamp) in snapshot(directory)? {
        if before.get(&file) == Some(&stamp) || stamp.size == 0 {
            continue;
        }
        if file == format!("{name}.pth") {
            candidates.push((None, None, file));
        } else if let Some(suffix) = file
            .strip_prefix(&format!("{name}_"))
            .and_then(|suffix| suffix.strip_suffix("s.pth"))
        {
            if let Some((epoch, step)) = suffix.split_once("e_") {
                if let (Ok(epoch), Ok(step)) = (epoch.parse::<u64>(), step.parse::<u64>()) {
                    if epoch >= epochs {
                        candidates.push((Some(epoch), Some(step), file));
                    }
                }
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    if let Some((_, _, file)) = candidates.first() {
        return Ok(directory.join(file));
    }
    bail!("Training did not save a new voice model in {}. Expected {name}_<epoch>e_<step>s.pth or {name}.pth. Check the training logs for model export errors; G_/D_ files are training checkpoints.",directory.display())
}
pub fn index(directory: &Path, name: &str) -> Result<PathBuf> {
    let file = directory.join(format!("{name}.index"));
    if !file
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    {
        bail!("Index generation produced no usable index file: {}. Check the feature extraction and index logs.",file.display());
    }
    Ok(file)
}
pub fn best_checkpoint(directory: &Path, name: &str) -> Result<Option<PathBuf>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() || entry.metadata()?.len() == 0 {
            continue;
        }
        let file = entry.file_name().to_string_lossy().into_owned();
        if !Path::new(&file)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pth"))
            || file.starts_with("G_")
            || file.starts_with("D_")
        {
            continue;
        }
        if let Some((epoch, step)) = parse_epoch_step(&file, name) {
            candidates.push((2u8, epoch, step, file));
        } else if file == format!("{name}.pth") {
            candidates.push((1u8, 0, 0, file));
        } else {
            candidates.push((0u8, 0, 0, file));
        }
    }
    candidates.sort_by(|a, b| b.cmp(a));
    Ok(candidates
        .into_iter()
        .next()
        .map(|(_, _, _, file)| directory.join(file)))
}
fn parse_epoch_step(file: &str, name: &str) -> Option<(u64, u64)> {
    let rest = file.strip_prefix(&format!("{name}_"))?;
    let split_at = rest.len().checked_sub("s.pth".len())?;
    let suffix = rest.get(split_at..)?;
    if !suffix.eq_ignore_ascii_case("s.pth") {
        return None;
    }
    let stem = rest.get(..split_at)?;
    if stem.is_empty() {
        return None;
    }
    let (epoch, step) = stem.split_once("e_")?;
    Some((epoch.parse().ok()?, step.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_epoch_step_handles_multibyte_utf8_without_panicking() {
        assert_eq!(parse_epoch_step("nova_声.pth", "nova"), None);
        assert_eq!(parse_epoch_step("nova_s.pth", "nova"), None);
        assert_eq!(
            parse_epoch_step("nova_20e_200s.pth", "nova"),
            Some((20, 200))
        );
        assert_eq!(
            parse_epoch_step("nova_20e_200S.PTH", "nova"),
            Some((20, 200))
        );

        let dir = tempfile::tempdir().unwrap();
        let unicode_file = dir.path().join("nova_声.pth");
        std::fs::write(&unicode_file, b"checkpoint").unwrap();
        assert_eq!(
            best_checkpoint(dir.path(), "nova").unwrap(),
            Some(unicode_file)
        );
    }
}
