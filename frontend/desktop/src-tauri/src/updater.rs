use crate::AppState;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::{Update, UpdaterExt};

const REPO: &str = "IAHispano/Applio-App";
const RELEASE_CHANNEL_ID: &str = "release";
const RELEASE_ENDPOINT: &str =
    "https://github.com/IAHispano/Applio-App/releases/latest/download/latest.json";

pub struct UpdateState {
    status: std::sync::Mutex<Value>,
    operation: tokio::sync::Mutex<Operation>,
}
#[derive(Default)]
struct Operation {
    update: Option<Update>,
    bytes: Option<Vec<u8>>,
    channel: String,
}
impl Default for UpdateState {
    fn default() -> Self {
        Self {
            status: std::sync::Mutex::new(if cfg!(debug_assertions) {
                json!({"status": "dev-mode", "message": "Updates are disabled in development."})
            } else {
                json!({"status": "idle"})
            }),
            operation: tokio::sync::Mutex::new(Operation::default()),
        }
    }
}
fn publish(app: &AppHandle, state: &UpdateState, status: Value) -> Value {
    *state.status.lock().unwrap() = status.clone();
    let _ = app.emit("updater-status", &status);
    status
}

fn is_valid_exp_tag(tag: &str) -> bool {
    tag.starts_with("exp-")
        && tag.len() > 4
        && !tag.contains("..")
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

fn resolve_channel(channel: Option<&str>) -> Result<(String, String), String> {
    let id = channel.unwrap_or(RELEASE_CHANNEL_ID).trim();
    if id.is_empty() || id == RELEASE_CHANNEL_ID {
        return Ok((RELEASE_CHANNEL_ID.to_string(), RELEASE_ENDPOINT.to_string()));
    }
    if !is_valid_exp_tag(id) {
        return Err("Invalid update channel.".into());
    }
    Ok((
        id.to_string(),
        format!("https://github.com/{REPO}/releases/download/{id}/latest.json"),
    ))
}

fn branch_label_from_release(tag: &str, name: Option<&str>) -> String {
    if let Some(title) = name {
        if let Some(branch) = title.strip_prefix("Experimental: ") {
            let trimmed = branch.trim();
            if trimmed.starts_with("exp/") {
                return trimmed.to_string();
            }
        }
    }
    format!("exp/{}", &tag[4..])
}

fn slug_from_exp_branch(branch: &str) -> Option<String> {
    let suffix = branch.strip_prefix("exp/")?;
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in suffix.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '.' || lower == '_' || lower == '-' {
            slug.push(lower);
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(format!("exp-{trimmed}"))
    }
}

async fn fetch_channels() -> Vec<Value> {
    let mut channels = vec![json!({
        "id": RELEASE_CHANNEL_ID,
        "label": "Release",
        "branch": "main",
        "prerelease": false,
        "hasBuild": true,
    })];

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent("Applio-App")
        .build()
    {
        Ok(c) => c,
        Err(_) => return channels,
    };

    let releases_url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let branches_url = format!("https://api.github.com/repos/{REPO}/branches?per_page=100");
    let (releases_res, branches_res) = tokio::join!(
        client.get(releases_url).send(),
        client.get(branches_url).send()
    );

    let mut seen_ids = std::collections::HashSet::new();
    seen_ids.insert(RELEASE_CHANNEL_ID.to_string());

    if let Ok(r) = releases_res {
        if r.status().is_success() {
            if let Ok(releases) = r.json::<Vec<Value>>().await {
                for release in releases {
                    let Some(tag) = release.get("tag_name").and_then(Value::as_str) else {
                        continue;
                    };
                    if release.get("draft").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    if release.get("prerelease").and_then(Value::as_bool) != Some(true) {
                        continue;
                    }
                    if !is_valid_exp_tag(tag) {
                        continue;
                    }
                    let has_manifest =
                        release
                            .get("assets")
                            .and_then(Value::as_array)
                            .is_some_and(|assets| {
                                assets.iter().any(|asset| {
                                    asset.get("name").and_then(Value::as_str) == Some("latest.json")
                                })
                            });
                    if !has_manifest {
                        continue;
                    }
                    let branch =
                        branch_label_from_release(tag, release.get("name").and_then(Value::as_str));
                    if seen_ids.insert(tag.to_string()) {
                        channels.push(json!({
                            "id": tag,
                            "label": branch,
                            "branch": branch,
                            "prerelease": true,
                            "hasBuild": true,
                        }));
                    }
                }
            }
        }
    }

    if let Ok(r) = branches_res {
        if r.status().is_success() {
            if let Ok(branches) = r.json::<Vec<Value>>().await {
                for item in branches {
                    let Some(name) = item.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    if !name.starts_with("exp/") {
                        continue;
                    }
                    let Some(tag) = slug_from_exp_branch(name) else {
                        continue;
                    };
                    if !is_valid_exp_tag(&tag) || !seen_ids.insert(tag.clone()) {
                        continue;
                    }
                    channels.push(json!({
                        "id": tag,
                        "label": name,
                        "branch": name,
                        "prerelease": true,
                        "hasBuild": false,
                    }));
                }
            }
        }
    }

    channels
}

#[tauri::command]
pub async fn updater_command(
    app: AppHandle,
    state: State<'_, AppState>,
    action: String,
    channel: Option<String>,
    allow_downgrade: Option<bool>,
) -> Result<Value, String> {
    let updates = &state.updates;
    if action == "channels" {
        return Ok(json!({"channels": fetch_channels().await}));
    }
    if action == "status" || cfg!(debug_assertions) {
        return Ok(updates.status.lock().unwrap().clone());
    }
    let mut operation = updates.operation.lock().await;
    let result: Result<Value, String> = async {
        match action.as_str() {
            "check" => {
                let (channel_id, endpoint) = resolve_channel(channel.as_deref())?;
                let switching = allow_downgrade.unwrap_or(false);
                let current = updates.status.lock().unwrap().clone();
                if current["status"] == "downloaded"
                    && operation.channel == channel_id
                    && !switching
                {
                    return Ok(current);
                }
                let configured = app
                    .config()
                    .plugins
                    .0
                    .get("updater")
                    .and_then(|value| value["pubkey"].as_str());
                let key = option_env!("APPLIO_UPDATER_PUBLIC_KEY")
                    .filter(|k| !k.is_empty())
                    .or(configured)
                    .filter(|k| !k.is_empty())
                    .ok_or("Signed updates are not configured for this build. Download the installer from the releases page.")?;
                publish(
                    &app,
                    updates,
                    json!({"status": "checking", "channel": channel_id}),
                );
                let mut builder = app
                    .updater_builder()
                    .pubkey(key)
                    .endpoints(vec![endpoint.parse().map_err(|e| format!("{e}"))?])
                    .map_err(|e| e.to_string())?;
                if switching {
                    // Allow switching from an experimental build back to Release
                    // (or to another exp/* branch) even when semver is lower.
                    builder = builder.version_comparator(|current_ver, remote| {
                        remote.version != current_ver
                    });
                }
                let updater = builder.build().map_err(|e| e.to_string())?;
                operation.bytes = None;
                operation.update = None;
                operation.channel = channel_id.clone();
                let update = updater.check().await.map_err(|e| e.to_string())?;
                if let Some(update) = update {
                    let status = json!({
                        "status": "available",
                        "version": update.version,
                        "releaseNotes": update.body,
                        "channel": channel_id,
                    });
                    operation.update = Some(update);
                    Ok(publish(&app, updates, status))
                } else {
                    operation.update = None;
                    Ok(publish(
                        &app,
                        updates,
                        json!({
                            "status": "not-available",
                            "version": env!("CARGO_PKG_VERSION"),
                            "channel": channel_id,
                        }),
                    ))
                }
            }
            "download" => {
                operation.bytes = None;
                let channel_id = operation.channel.clone();
                let update = operation.update.as_ref().ok_or("Check for updates first")?;
                let mut transferred = 0_u64;
                let started = std::time::Instant::now();
                let bytes = update
                    .download(
                        |chunk, total| {
                            transferred += chunk as u64;
                            let percent = total
                                .filter(|n| *n > 0)
                                .map(|n| transferred as f64 / n as f64 * 100.0)
                                .unwrap_or(0.0);
                            publish(
                                &app,
                                updates,
                                json!({
                                    "status": "downloading",
                                    "percent": percent,
                                    "transferred": transferred,
                                    "total": total.unwrap_or(0),
                                    "bytesPerSecond": transferred as f64 / started.elapsed().as_secs_f64().max(0.001),
                                    "channel": channel_id,
                                }),
                            );
                        },
                        || {},
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                let version = update.version.clone();
                let notes = update.body.clone();
                operation.bytes = Some(bytes);
                Ok(publish(
                    &app,
                    updates,
                    json!({
                        "status": "downloaded",
                        "version": version,
                        "releaseNotes": notes,
                        "channel": channel_id,
                    }),
                ))
            }
            "install" => {
                let bytes = operation.bytes.as_ref().ok_or("Download the update first")?;
                let update = operation.update.as_ref().ok_or("No update available")?;
                state.stop().await;
                if let Err(error) = update.install(bytes) {
                    let handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = crate::startup(handle).await {
                            eprintln!("Recovery after update install failure: {error}");
                        }
                    });
                    return Err(error.to_string());
                }
                #[cfg(not(windows))]
                app.restart();
                #[cfg(windows)]
                Ok(Value::Null)
            }
            _ => Err("Unknown updater action".into()),
        }
    }
    .await;
    if let Err(message) = &result {
        publish(
            &app,
            updates,
            json!({"status": "error", "message": message}),
        );
    }
    result
}
