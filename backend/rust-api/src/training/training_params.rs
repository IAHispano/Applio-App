//! Native training normalization checked against the legacy Zod/CLI contract.
use crate::{
    infer_params::{ParameterSchema, ValidationErrors},
    processing_routes::string,
};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::OnceLock};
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
fn args(command: &str, params: &Value, fields: &[(&str, &str)]) -> Vec<String> {
    let mut args = vec![
        command.into(),
        "--model-name".into(),
        string(params, "modelName"),
    ];
    for &(key, flag) in fields {
        if params[key].is_boolean() {
            if params[key] == true {
                args.push(flag.into());
            }
        } else if !params[key].is_null() {
            args.extend([flag.into(), number(params, key)]);
        }
    }
    args
}
pub fn preprocess(p: &Value) -> Vec<String> {
    let mut a = args(
        "preprocess",
        p,
        &[
            ("datasetPath", "--dataset-path"),
            ("sampleRate", "--sample-rate"),
            ("cpuCores", "--cpu-cores"),
            ("cutPreprocess", "--cut-preprocess"),
            ("processEffects", "--process-effects"),
            ("normalizationMode", "--normalization-mode"),
        ],
    );
    for (field, flag) in [("chunkLen", "--chunk-len"), ("overlapLen", "--overlap-len")] {
        a.extend([
            flag.into(),
            fixed_one(p[field].as_f64().unwrap_or_default()),
        ]);
    }
    a
}
pub fn extract(p: &Value) -> Vec<String> {
    let mut a = args(
        "extract",
        p,
        &[
            ("f0Method", "--f0-method"),
            ("cpuCores", "--cpu-cores"),
            ("gpu", "--gpu"),
            ("sampleRate", "--sample-rate"),
            ("embedderModel", "--embedder-model"),
            ("includeMutes", "--include-mutes"),
        ],
    );
    if p["embedderModel"] == "custom" {
        a.extend([
            "--embedder-model-custom".into(),
            string(p, "embedderModelCustom"),
        ]);
    }
    a
}
pub fn train(p: &Value, pretrained: &[String; 2]) -> Vec<String> {
    let mut a = args(
        "train",
        p,
        &[
            ("saveEveryEpoch", "--save-every-epoch"),
            ("totalEpoch", "--total-epoch"),
            ("gpu", "--gpu"),
            ("batchSize", "--batch-size"),
            ("sampleRate", "--sample-rate"),
            ("saveOnlyLatest", "--save-only-latest"),
            ("cacheDataInGpu", "--cache-data-in-gpu"),
            ("cleanup", "--cleanup"),
            ("vocoder", "--vocoder"),
            ("checkpointing", "--checkpointing"),
        ],
    );
    // The scheduler runs indexing separately and owns the training stop pipe.
    a.extend(["--no-index".into(), "--stop-on-stdin".into()]);
    if p["saveEveryWeights"] != true {
        a.push("--no-save-every-weights".into());
    }
    if pretrained[0].is_empty() {
        a.push("--no-pretrained".into());
    } else {
        a.extend([
            "--custom-pretrained".into(),
            "--g-pretrained-path".into(),
            pretrained[0].clone(),
            "--d-pretrained-path".into(),
            pretrained[1].clone(),
        ]);
    }
    a
}
pub fn index(p: &Value) -> Vec<String> {
    args("index", p, &[("indexAlgorithm", "--index-algorithm")])
}
