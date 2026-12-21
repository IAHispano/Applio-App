use crate::gpu_runtime::TorchPolicy;
use anyhow::{bail, Context, Result};
use regex::Regex;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub fn read(path: &Path) -> Result<String> {
    flatten(path, &mut HashSet::new())
}
fn flatten(path: &Path, ancestors: &mut HashSet<PathBuf>) -> Result<String> {
    let path = std::fs::canonicalize(path)
        .with_context(|| format!("Missing requirements file {}", path.display()))?;
    if !ancestors.insert(path.clone()) {
        bail!("Circular requirements include: {}", path.display());
    }
    static INCLUDE: OnceLock<Regex> = OnceLock::new();
    let include =
        INCLUDE.get_or_init(|| Regex::new(r"^(?:-r\s*|--requirement(?:\s+|=))(.+)$").unwrap());
    let mut output = Vec::new();
    for line in std::fs::read_to_string(&path)?.lines() {
        if let Some(found) = include.captures(line.trim()) {
            output.push(flatten(
                &path.parent().unwrap().join(found[1].trim()),
                ancestors,
            )?);
        } else {
            output.push(line.to_owned());
        }
    }
    ancestors.remove(&path);
    Ok(output.join("\n"))
}
pub fn distribution(platform: &str, policy: &TorchPolicy) -> &'static str {
    if platform == "win32" && matches!(policy, TorchPolicy::Wheel(tag) if tag.starts_with("cu")) {
        "onnxruntime-gpu"
    } else {
        "onnxruntime"
    }
}
pub fn resolve(content: &str, platform: &str, policy: &TorchPolicy) -> Result<String> {
    static ONNX: OnceLock<Regex> = OnceLock::new();
    let onnx = ONNX.get_or_init(|| Regex::new(r"(?i)^onnxruntime(?:-gpu)?(?:[<>=;\s]|$)").unwrap());
    let distribution = distribution(platform, policy);
    let lines = content.lines().collect::<Vec<_>>();
    let selected = lines
        .iter()
        .find(|line| {
            let name = line
                .trim()
                .split(['<', '>', '=', ';', ' ', '\t'])
                .next()
                .unwrap_or("");
            name == distribution
        })
        .context(format!("Missing {distribution} requirement"))?
        .split(';')
        .next()
        .unwrap()
        .trim();
    let mut output = lines
        .into_iter()
        .filter(|line| !onnx.is_match(line.trim()))
        // An existing wheel with another accelerator still satisfies torch==X.Y.Z.
        .map(|line| match policy {
            TorchPolicy::Wheel(tag) if line.trim().starts_with("torch==") => {
                format!("{}+{tag}", line.trim())
            }
            _ => line.to_owned(),
        })
        .collect::<Vec<_>>();
    output.push(selected.into());
    let content = output.join("\n");
    if *policy == TorchPolicy::WindowsRocm {
        static AMD: OnceLock<Regex> = OnceLock::new();
        let omitted = AMD.get_or_init(|| {
            Regex::new(r"(?i)^(?:torch==|torchaudio==|torchvision|nvidia-|onnxruntime-gpu)")
                .unwrap()
        });
        return Ok(content
            .lines()
            .filter(|line| !omitted.is_match(line.trim()))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repair_requires_matching_runtime_even_when_torch_is_already_installed() {
        let requirements =
            "torch==2.11.0\nonnxruntime>=1.22,<2\nonnxruntime-gpu==1.22.0; sys_platform == 'win32'";
        for tag in ["rocm7.2", "cpu", "cu128"] {
            let result = resolve(requirements, "linux", &TorchPolicy::Wheel(tag.into())).unwrap();
            assert_eq!(result, format!("torch==2.11.0+{tag}\nonnxruntime>=1.22,<2"));
        }
        let win = resolve(requirements, "win32", &TorchPolicy::WindowsRocm).unwrap();
        assert_eq!(win, "onnxruntime>=1.22,<2");
        assert_eq!(
            resolve(requirements, "win32", &TorchPolicy::Wheel("cu128".into())).unwrap(),
            "torch==2.11.0+cu128\nonnxruntime-gpu==1.22.0"
        );
    }
}
