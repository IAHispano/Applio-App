//! Native training normalization checked against the legacy Zod/CLI contract.
use crate::{
    infer_params::{ParameterSchema, ValidationErrors},
    processing_routes::string,
};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, sync::OnceLock};
pub fn cores() -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(32)
}
pub fn normalize(kind: &str, input: &Value) -> Result<Value, ValidationErrors> {
    static SCHEMAS: OnceLock<HashMap<String, ParameterSchema>> = OnceLock::new();
    let schemas = SCHEMAS.get_or_init(|| {
        serde_json::from_str::<HashMap<String, Value>>(include_str!("training-schema.json"))
            .unwrap()
            .into_iter()
            .map(|(key, value)| (key, ParameterSchema::from_json(&value.to_string())))
            .collect()
    });
    let Some(schema) = schemas.get(kind) else {
        let mut error = ValidationErrors::default();
        error.form_errors.push("Unknown training step".into());
        return Err(error);
    };
    let mut input = input.clone();
    if input.is_object() && kind != "index" && input.get("cpuCores").is_none() {
        input["cpuCores"] = json!(cores());
    }
    schema.normalize(&input)
}
fn number(params: &Value, key: &str) -> String {
    params[key]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| params[key].to_string())
}
fn boolean(params: &Value, key: &str) -> String {
    if params[key] == true { "True" } else { "False" }.into()
}
// JavaScript toFixed(1) rounds the exact stored binary float, not value*10
// rounded as another binary float (e.g. 1.15 -> 1.1, 1.25 -> 1.3).
fn fixed_one(value: f64) -> String {
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = (bits & ((1_u64 << 52) - 1)) | if exponent == 0 { 0 } else { 1_u64 << 52 };
    let shift = if exponent == 0 {
        -1074
    } else {
        exponent - 1023 - 52
    };
    let scaled = mantissa as u128 * 10;
    let rounded = if shift >= 0 {
        scaled << shift
    } else if -shift >= 128 {
        0
    } else {
        (scaled + (1_u128 << (-shift - 1))) >> (-shift)
    };
    format!("{}.{}", rounded / 10, rounded % 10)
}
pub fn is_hsvc(params: &Value) -> bool {
    string(params, "architecture").eq_ignore_ascii_case("hsvc")
        || string(params, "vocoder").eq_ignore_ascii_case("hsvc")
}
pub fn preprocess(params: &Value, logs: &Path) -> Vec<String> {
    vec![
        "backend/train/preprocess/preprocess.py".into(),
        logs.join(string(params, "modelName"))
            .to_string_lossy()
            .into_owned(),
        string(params, "datasetPath"),
        string(params, "sampleRate"),
        number(params, "cpuCores"),
        string(params, "cutPreprocess"),
        boolean(params, "processEffects"),
        fixed_one(params["chunkLen"].as_f64().unwrap_or_default()),
        fixed_one(params["overlapLen"].as_f64().unwrap_or_default()),
        string(params, "normalizationMode"),
    ]
}
pub fn hsvc_prepare(params: &Value, logs: &Path, data: &Path) -> Vec<String> {
    let exp_dir = logs
        .join(string(params, "modelName"))
        .to_string_lossy()
        .into_owned();
    let embedder_raw = string(params, "embedderModel");
    let embedder_label = if embedder_raw.is_empty() {
        "spin-v2".to_owned()
    } else {
        embedder_raw
    };
    let embedder_custom = params["embedderModelCustom"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let chosen_label = if embedder_label == "custom" && !embedder_custom.is_empty() {
        embedder_custom.clone()
    } else {
        embedder_label.clone()
    };
    let mut resolved_embedder = chosen_label.clone();
    if embedder_label == "custom" && !embedder_custom.is_empty() {
        let candidate = Path::new(&embedder_custom);
        if candidate.is_dir() {
            resolved_embedder = candidate.to_string_lossy().into_owned();
        } else {
            let under_data = data.join(&embedder_custom);
            if under_data.is_dir() {
                resolved_embedder = under_data.to_string_lossy().into_owned();
            }
        }
    } else {
        let sub = match embedder_label.to_ascii_lowercase().as_str() {
            "contentvec" => Some("contentvec"),
            "spin" => Some("spin"),
            "spin-v2" => Some("spin-v2"),
            "chinese-hubert-base" => Some("chinese_hubert_base"),
            "japanese-hubert-base" => Some("japanese_hubert_base"),
            "korean-hubert-base" => Some("korean_hubert_base"),
            _ => None,
        };
        if let Some(sub) = sub {
            for base in [
                data.join("models/embedders").join(sub),
                data.join("rvc/models/embedders").join(sub),
            ] {
                if base.join("pytorch_model.bin").is_file() {
                    resolved_embedder = base.to_string_lossy().into_owned();
                    break;
                }
            }
        }
    }

    let norm_raw = string(params, "normalizationMode").to_ascii_lowercase();
    let norm = match norm_raw.as_str() {
        "active_rms" | "pre" | "post" | "none" => norm_raw,
        _ => "active_rms".into(),
    };
    let f0_raw = string(params, "f0Method").to_ascii_lowercase();
    let f0 = match f0_raw.as_str() {
        "rmvpe" | "rmvpe_high" | "swiftf0" | "hybrid" | "hspe" | "hspe_fast" => f0_raw,
        "hspe-fast" => "hspe_fast".into(),
        "swift" => "swiftf0".into(),
        _ => "rmvpe".into(),
    };
    let sr_raw = string(params, "sampleRate");
    let sr = if sr_raw.trim().is_empty() || sr_raw.eq_ignore_ascii_case("auto") {
        "auto".to_owned()
    } else {
        sr_raw.trim().to_owned()
    };
    let workers = params["cpuCores"].as_u64().unwrap_or(4).clamp(1, 8);
    let gpu = string(params, "gpu");
    let gpu = if gpu.is_empty() { "0".to_owned() } else { gpu };

    let mut args = vec![
        "-m".into(),
        "hsvc.cli".into(),
        "prepare".into(),
        "--dataset-dir".into(),
        string(params, "datasetPath"),
        "--exp-dir".into(),
        exp_dir,
        "--sample-rate".into(),
        sr,
        "--cut-mode".into(),
        string(params, "cutPreprocess"),
        "--normalization".into(),
        norm,
        "--chunk-len".into(),
        fixed_one(params["chunkLen"].as_f64().unwrap_or(6.0)),
        "--overlap-len".into(),
        fixed_one(params["overlapLen"].as_f64().unwrap_or(0.3)),
        "--embedder".into(),
        resolved_embedder,
        "--embedder-label".into(),
        chosen_label,
        "--f0-method".into(),
        f0.clone(),
        "--gpu".into(),
        gpu,
        "--workers".into(),
        workers.to_string(),
        "--batch-size".into(),
        "8".into(),
        "--overwrite".into(),
    ];
    if params["processEffects"] == true {
        args.push("--highpass".into());
    }
    if params["hsvcFilterBadSlices"] != false {
        args.push("--filter-bad-slices".into());
    }
    for candidate in [
        data.join("models/predictors/rmvpe.pt"),
        data.join("rvc/models/predictors/rmvpe.pt"),
    ] {
        if candidate.is_file() {
            args.extend([
                "--rmvpe-path".into(),
                candidate.to_string_lossy().into_owned(),
            ]);
            break;
        }
    }
    for candidate in [
        data.join("models/predictors/swift.onnx"),
        data.join("rvc/models/predictors/swift.onnx"),
    ] {
        if candidate.is_file() {
            args.extend([
                "--swift-path".into(),
                candidate.to_string_lossy().into_owned(),
            ]);
            break;
        }
    }
    if f0 == "hspe" || f0 == "hspe_fast" {
        let filename = if f0 == "hspe_fast" {
            "hspe_fast_v2.1.0.onnx"
        } else {
            "hspe_offline_v2.1.0.onnx"
        };
        for candidate in [
            data.join("models/predictors").join(filename),
            data.join("rvc/models/predictors").join(filename),
        ] {
            if candidate.is_file() {
                args.extend([
                    "--hspe-path".into(),
                    candidate.to_string_lossy().into_owned(),
                ]);
                break;
            }
        }
    }
    args
}
pub fn extract(params: &Value, logs: &Path) -> Vec<String> {
    vec![
        if cfg!(windows) && params["gpu"] != "-" {
            "backend/python/extract.py"
        } else {
            "backend/train/extract/extract.py"
        }
        .into(),
        logs.join(string(params, "modelName"))
            .to_string_lossy()
            .into_owned(),
        string(params, "f0Method"),
        number(params, "cpuCores"),
        string(params, "gpu"),
        string(params, "sampleRate"),
        string(params, "embedderModel"),
        params["embedderModelCustom"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("None")
            .into(),
        number(params, "includeMutes"),
    ]
}
pub fn train(params: &Value, pretrained: &[String; 2], logs: &Path) -> Vec<String> {
    if is_hsvc(params) {
        let exp_dir = logs
            .join(string(params, "modelName"))
            .to_string_lossy()
            .into_owned();
        let sr_raw = string(params, "sampleRate");
        let sr = if sr_raw.trim().is_empty() || sr_raw.eq_ignore_ascii_case("auto") {
            "auto".to_owned()
        } else {
            sr_raw.trim().to_owned()
        };
        let mut args = vec![
            "-m".into(),
            "hsvc.cli".into(),
            "train".into(),
            "--exp-dir".into(),
            exp_dir,
            "--model-name".into(),
            string(params, "modelName"),
            "--sample-rate".into(),
            sr,
            "--epochs".into(),
            number(params, "totalEpoch"),
            "--save-every-epoch".into(),
            number(params, "saveEveryEpoch"),
            "--batch-size".into(),
            number(params, "batchSize"),
            "--base-package".into(),
            pretrained[0].clone(),
            "--base-discriminator".into(),
            pretrained[1].clone(),
            "--gpu".into(),
            string(params, "gpu"),
        ];
        if params["saveOnlyLatest"] == true {
            args.push("--save-only-latest".into());
        }
        if params["saveEveryWeights"] == true {
            args.push("--save-every-weights".into());
        }
        if params["cleanup"] == true {
            args.push("--cleanup".into());
        }
        if params["cacheDataInGpu"] == true {
            args.push("--cache-data-in-gpu".into());
        }
        if string(params, "indexAlgorithm").eq_ignore_ascii_case("skip") {
            args.push("--no-embed-index".into());
        }
        return args;
    }
    vec![
        "backend/architectures/rvc/train.py".into(),
        string(params, "modelName"),
        number(params, "saveEveryEpoch"),
        number(params, "totalEpoch"),
        pretrained[0].clone(),
        pretrained[1].clone(),
        string(params, "gpu"),
        number(params, "batchSize"),
        string(params, "sampleRate"),
        boolean(params, "saveOnlyLatest"),
        boolean(params, "saveEveryWeights"),
        boolean(params, "cacheDataInGpu"),
        boolean(params, "cleanup"),
        string(params, "vocoder"),
        boolean(params, "checkpointing"),
    ]
}
pub fn index(params: &Value, logs: &Path) -> Vec<String> {
    vec![
        "backend/train/process/extract_index.py".into(),
        logs.join(string(params, "modelName"))
            .to_string_lossy()
            .into_owned(),
        string(params, "indexAlgorithm"),
    ]
}
pub fn hsvc_embed_index(model_file: &Path, directory: &Path) -> Vec<String> {
    let prepared_feats = directory.join("hsvc_prepared").join("features");
    let feat_dir = if prepared_feats.is_dir() {
        prepared_feats
    } else {
        directory.join("extracted")
    };
    vec![
        "-m".into(),
        "hsvc.cli".into(),
        "embed-index".into(),
        "--model".into(),
        model_file.to_string_lossy().into_owned(),
        "--feat-dir".into(),
        feat_dir.to_string_lossy().into_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extraction_bounds_uncached_work_per_gpu() {
        let root = tempfile::tempdir().unwrap();
        let adapter = Path::new(env!("CARGO_MANIFEST_DIR")).join("../python/extract.py");
        let status = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
            .current_dir(root.path())
            .args([
                "-c",
                r#"
import runpy, sys
from pathlib import Path

run = runpy.run_path(sys.argv[1])["run_embeddings"]
files = [(i, None, None, f"{i}.npy") for i in range(514)]
Path("1.npy").touch()
calls = []
def record(batch, devices, *args):
    calls.append((batch, devices, args))

gpus = ["cuda:0", "cuda:1"]
args = ("contentvec", None, 6)
run(record, files, gpus, *args)
assert calls == [(files[:1] + files[2:513], gpus, args), (files[513:], gpus[:1], args)]
calls.clear()
run(record, files[1:2], gpus, *args)
assert not calls
run(record, files, ["cpu"], *args)
assert calls == [(files, ["cpu"], args)]
"#,
            ])
            .arg(adapter)
            .status()
            .unwrap();
        assert!(status.success());
    }
}
