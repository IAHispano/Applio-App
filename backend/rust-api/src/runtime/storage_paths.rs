//! Single parser for relative logical storage paths (`models/`, `training/`,
//! `weights/`, `outputs/`, `logs/`, and legacy `assets/audios/`, `rvc/models/`).
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageRoot {
    Models,
    Training,
    Weights,
    Outputs,
    Logs,
    LegacyAudios,
    LegacyEngineModels,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LogicalPath {
    pub root: Option<StorageRoot>,
    pub relative: PathBuf,
}

const PREFIXES: &[(&str, StorageRoot)] = &[
    ("assets/audios", StorageRoot::LegacyAudios),
    ("rvc/models", StorageRoot::LegacyEngineModels),
    ("models", StorageRoot::Models),
    ("training", StorageRoot::Training),
    ("weights", StorageRoot::Weights),
    ("outputs", StorageRoot::Outputs),
    ("logs", StorageRoot::Logs),
];

pub(crate) fn trim_logical_input(value: &str) -> &str {
    let trimmed = value.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

fn parse_normal_components(raw: &str) -> Result<PathBuf, String> {
    let mut output = PathBuf::new();
    for part in raw.split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "." || part == ".." {
            return Err("Path escapes the selected storage folder".into());
        }
        let mut components = Path::new(part).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(component)), None) => output.push(component),
            _ => return Err("Path must stay inside the selected storage folder".into()),
        }
    }
    Ok(output)
}

pub fn parse_logical_path(value: &str) -> Result<LogicalPath, String> {
    let value = trim_logical_input(value);
    if value.trim().is_empty() {
        return Err("Path is required".into());
    }
    if value.contains('\0') {
        return Err("Path contains NUL byte".into());
    }
    let normalized = value.replace('\\', "/");
    if Path::new(value).is_absolute()
        || Path::new(&normalized).is_absolute()
        || normalized.starts_with('/')
    {
        return Err("Path must be relative".into());
    }
    if normalized.split('/').any(|part| part == "..") {
        return Err("Path escapes the selected storage folder".into());
    }

    for &(prefix, root) in PREFIXES {
        if normalized == prefix {
            return Ok(LogicalPath {
                root: Some(root),
                relative: PathBuf::new(),
            });
        }
        if let Some(rest) = normalized
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('/'))
        {
            let relative = parse_normal_components(rest)?;
            return Ok(LogicalPath {
                root: Some(root),
                relative,
            });
        }
    }

    let relative = parse_normal_components(&normalized)?;
    if relative.as_os_str().is_empty() {
        return Err("Invalid path".into());
    }
    Ok(LogicalPath {
        root: None,
        relative,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_storage_prefix_and_preserves_nested_names() {
        assert_eq!(
            parse_logical_path("models/logs/logs.pth").unwrap(),
            LogicalPath {
                root: Some(StorageRoot::Models),
                relative: PathBuf::from("logs").join("logs.pth"),
            }
        );
        assert_eq!(
            parse_logical_path("logs/voice/voice.pth").unwrap(),
            LogicalPath {
                root: Some(StorageRoot::Logs),
                relative: PathBuf::from("voice").join("voice.pth"),
            }
        );
        assert_eq!(
            parse_logical_path("assets/audios/a.wav").unwrap(),
            LogicalPath {
                root: Some(StorageRoot::LegacyAudios),
                relative: PathBuf::from("a.wav"),
            }
        );
        assert_eq!(
            parse_logical_path("rvc/models/pretraineds/f0G40k.pth").unwrap(),
            LogicalPath {
                root: Some(StorageRoot::LegacyEngineModels),
                relative: PathBuf::from("pretraineds").join("f0G40k.pth"),
            }
        );
        assert_eq!(
            parse_logical_path("voice.pth").unwrap(),
            LogicalPath {
                root: None,
                relative: PathBuf::from("voice.pth"),
            }
        );
    }

    #[test]
    fn handles_quotes_backslashes_exact_roots_and_rejects_invalid_inputs() {
        assert_eq!(
            parse_logical_path("  \"training\\nova\\nova_10e_100s.pth\"  ").unwrap(),
            LogicalPath {
                root: Some(StorageRoot::Training),
                relative: PathBuf::from("nova").join("nova_10e_100s.pth"),
            }
        );
        assert_eq!(
            parse_logical_path(" 'outputs' ").unwrap(),
            LogicalPath {
                root: Some(StorageRoot::Outputs),
                relative: PathBuf::new(),
            }
        );
        assert_eq!(
            parse_logical_path("weights").unwrap(),
            LogicalPath {
                root: Some(StorageRoot::Weights),
                relative: PathBuf::new(),
            }
        );

        for invalid in [
            "",
            "   ",
            "\"\"",
            "''",
            "models/bad\0.pth",
            "training/../x",
            "../models/x",
            "logs/voice/..",
            "/abs/models/voice.pth",
            "\\abs\\models\\voice.pth",
            ".",
            "models/.",
        ] {
            assert!(
                parse_logical_path(invalid).is_err(),
                "expected error for {invalid:?}"
            );
        }
    }
}
