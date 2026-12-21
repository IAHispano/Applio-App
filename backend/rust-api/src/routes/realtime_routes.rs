use crate::{engine::NativeEngine, processing_routes::Error, uploads};
use anyhow::{bail, ensure, Result};
use axum::{
    extract::{
        ws::{Message, WebSocketUpgrade},
        DefaultBodyLimit, Request, State,
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn router(engine: Arc<NativeEngine>) -> Router {
    Router::new()
        .route("/api/realtime/status", get(status))
        .route("/api/realtime/prewarm", post(prewarm))
        .route("/api/realtime/start", post(start))
        .route("/api/realtime/stop", post(stop))
        .route("/api/realtime/record", post(record))
        .route("/api/realtime/config", get(config).put(save_config))
        .route("/api/realtime/ws-audio", get(audio))
        .route("/api/realtime/change-config", get(change_config))
        .layer(DefaultBodyLimit::disable())
        .with_state(engine)
}
async fn status(State(engine): State<Arc<NativeEngine>>) -> Json<Value> {
    let running = engine.realtime.active().is_some();
    let mut status = engine.realtime.status();
    status["running"] = json!(running);
    status["scheduling"] = json!(engine.scheduler.status());
    Json(status)
}
async fn ready(engine: &NativeEngine) -> Result<(), Error> {
    engine.require_ready(false).await.map_err(|error| {
        Error(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":error.to_string()}),
        )
    })
}
async fn prewarm(State(engine): State<Arc<NativeEngine>>) -> Result<Json<Value>, Error> {
    let generation = engine.realtime.generation();
    ready(&engine).await?;
    let (started_at, _) = engine
        .realtime
        .start(&engine, generation)
        .await
        .map_err(Error::internal)?;
    Ok(Json(
        json!({"ok":true,"running":true,"startedAt":started_at}),
    ))
}
async fn start(State(engine): State<Arc<NativeEngine>>) -> Result<Json<Value>, Error> {
    engine
        .scheduler
        .preempt_background_gpu(&engine.cancellation_token())
        .await
        .map_err(Error::internal)?;
    let generation = engine.realtime.generation();
    if engine.scheduler.gpu_busy() {
        return Err(Error(
            StatusCode::CONFLICT,
            json!({"error":"A GPU job is running. Stop it or wait for it to finish before starting realtime."}),
        ));
    }
    ready(&engine).await?;
    let (started_at, reused) = engine
        .realtime
        .start(&engine, generation)
        .await
        .map_err(Error::internal)?;
    Ok(Json(
        json!({"ok":true,"startedAt":started_at,"reused":reused}),
    ))
}
async fn stop(State(engine): State<Arc<NativeEngine>>) -> Result<Json<Value>, Error> {
    engine.realtime.stop().await.map_err(Error::internal)?;
    Ok(Json(json!({"ok":true})))
}
async fn config(State(engine): State<Arc<NativeEngine>>) -> Result<Json<Value>, Error> {
    let config = engine.runtime.config.load().map_err(Error::internal)?;
    Ok(Json(
        json!({"realtime":config.get("realtime").filter(|v|!v.is_null()).cloned().unwrap_or_else(||json!({}))}),
    ))
}
async fn save_config(
    State(engine): State<Arc<NativeEngine>>,
    request: Request,
) -> Result<Json<Value>, Error> {
    let input = uploads::parse(request, &engine.runtime.uploads, &[]).await?;
    let body = input
        .body
        .as_object()
        .ok_or_else(|| Error::input("Settings must be an object"))?;
    let config = engine
        .runtime
        .config
        .modify(|config| {
            if !config["realtime"].is_object() {
                config["realtime"] = json!({});
            }
            let realtime = config["realtime"].as_object_mut().unwrap();
            for (key, value) in body {
                if !matches!(key.as_str(), "__proto__" | "constructor" | "prototype") {
                    realtime.insert(key.clone(), value.clone());
                }
            }
            Ok(())
        })
        .map_err(Error::internal)?;
    Ok(Json(json!({"ok":true,"realtime":config["realtime"]})))
}
async fn record(
    State(engine): State<Arc<NativeEngine>>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Error> {
    let input = uploads::parse(request, &engine.runtime.uploads, &[]).await?;
    let (_, cancelled) = engine.realtime.active().ok_or_else(|| {
        Error(
            StatusCode::BAD_GATEWAY,
            json!({"error":"Engine unreachable: realtime is stopped"}),
        )
    })?;
    let starting = match input.body["record_button"].as_str() {
        Some("Start") => true,
        Some("Stop") => false,
        _ => return Err(Error::input("Invalid recording request")),
    };
    let body = if starting {
        json!({"command":"record_start","record_audio_path":input.body["record_audio_path"],"export_format":input.body["export_format"]})
    } else {
        json!({"command":"record_stop"})
    };
    let (result, _) = engine
        .realtime
        .request(&cancelled, body, Default::default())
        .await
        .map_err(Error::internal)?;
    if result["type"] == "error" {
        return Err(Error::input(&result["error"]));
    }
    Ok((
        StatusCode::OK,
        Json(
            json!({"type":"info","value":if starting {"Start recording..."}else{"Stop recording!"},"button": if starting {"Stop"}else{"Start"},"path":if starting {Value::Null}else{result["path"].clone()}}),
        ),
    ))
}
async fn audio(State(engine): State<Arc<NativeEngine>>, ws: WebSocketUpgrade) -> Response {
    socket(engine, ws, true).await
}
async fn change_config(State(engine): State<Arc<NativeEngine>>, ws: WebSocketUpgrade) -> Response {
    socket(engine, ws, false).await
}
async fn socket(engine: Arc<NativeEngine>, ws: WebSocketUpgrade, audio: bool) -> Response {
    let Some((_, mut cancelled)) = engine.realtime.active() else {
        return Error(
            StatusCode::BAD_GATEWAY,
            json!({"error":"Realtime engine unavailable"}),
        )
        .into_response();
    };
    let session = if audio {
        if let Err(error) = engine.scheduler.preempt_background_gpu(&cancelled).await {
            return Error::internal(error).into_response();
        }
        let Some(guard) = engine.realtime.begin_audio(&engine) else {
            return Error(StatusCode::CONFLICT, json!({"error":"GPU is busy."})).into_response();
        };
        cancelled = guard.stopped.clone();
        // Guard cancellation retains the lease in the supervisor until the
        // process is stopped, even if this upgrade request is abandoned.
        let result = tokio::select! {_=cancelled.cancelled()=>Err(anyhow::anyhow!("Realtime stopped")),result=engine.worker.stop()=>result};
        if let Err(error) = result {
            return Error::internal(error).into_response();
        }
        Some(guard)
    } else {
        None
    };
    ws.max_message_size(48000 * 4)
        .on_upgrade(move |ws| async move {
            let _guard = session;
            serve_socket(ws, engine, cancelled, audio).await;
        })
        .into_response()
}
async fn serve_socket(
    mut ws: axum::extract::ws::WebSocket,
    engine: Arc<NativeEngine>,
    cancelled: tokio_util::sync::CancellationToken,
    audio: bool,
) {
    let mut opened = false;
    loop {
        let frame = tokio::select! {
            _=cancelled.cancelled()=>break,
            msg=ws.recv()=>match msg { Some(Ok(frame))=>frame,_=>break }
        };
        let (body, pcm) = match frame {
            Message::Text(text) => match command(&text, audio && !opened) {
                Ok(body) => (body, Default::default()),
                Err(error) => {
                    let _ = ws.send(error_frame(&error.to_string())).await;
                    break;
                }
            },
            Message::Binary(bytes)
                if audio && opened && !bytes.is_empty() && bytes.len() % 4 == 0 =>
            {
                (
                    json!({"command":"block_pcm","pcm_bytes":bytes.len(),"pad_block":true}),
                    bytes,
                )
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => break,
        };
        let configure = body["command"] == "configure";
        let (mut reply, pcm) = match engine.realtime.request(&cancelled, body, pcm).await {
            Ok(response) => response,
            Err(error) => {
                let _ = ws.send(error_frame(&error.to_string())).await;
                break;
            }
        };
        match reply["type"].as_str() {
            Some("stream_ready") => {
                opened = true;
                reply["type"] = json!("ready");
            }
            Some("audio") => {
                reply =
                    json!({"type":"latency","value":reply["latency_ms"],"volume":reply["volume"]});
            }
            Some("error") if configure => {
                reply = json!({"type":"config_error","id":reply["id"],"message":reply["error"]});
            }
            Some("error") => {
                let _ = ws
                    .send(error_frame(
                        reply["error"].as_str().unwrap_or("Realtime failed"),
                    ))
                    .await;
                break;
            }
            _ => {}
        }
        let send = async {
            ws.send(Message::Text(reply.to_string().into())).await?;
            if !pcm.is_empty() {
                ws.send(Message::Binary(pcm)).await?;
            }
            Ok::<_, axum::Error>(())
        };
        tokio::select! {_=cancelled.cancelled()=>break,result=send=>if result.is_err(){break}}
    }
}
fn error_frame(message: &str) -> Message {
    Message::Text(json!({"type":"error","message":message}).to_string().into())
}
fn command(text: &str, can_open: bool) -> Result<Value> {
    let mut msg: Value = serde_json::from_str(text)?;
    let open = match msg["type"].as_str() {
        Some("init") if can_open => true,
        Some("configure") => false,
        _ => bail!("Invalid realtime operation"),
    };
    let id = msg["id"].clone();
    let mut params = if open { msg } else { msg["changes"].take() };
    ensure!(params.is_object(), "Missing stream parameters");
    // Recording is controlled separately. WebAudio supplies 48 kHz mono PCM
    // and uses percentages for the input gain.
    if let Some(gain) = params.get_mut("input_audio_gain") {
        let value = gain
            .as_f64()
            .filter(|v| (0.0..=200.0).contains(v))
            .ok_or_else(|| anyhow::anyhow!("Invalid input gain"))?;
        *gain = json!(value / 100.);
    }
    if open {
        params["record_audio"] = json!(false);
        params["audio_sample_rate"] = json!(48000);
        Ok(json!({"command":"open","id":id,"params":params}))
    } else {
        Ok(json!({"command":"configure","id":id,"changes":params}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_audio_can_open_and_gain_is_scaled_once() {
        let init = r#"{"type":"init","input_audio_gain":100,"record_audio":true}"#;
        assert!(command(init, false).is_err());
        let request = command(init, true).unwrap();
        assert_eq!(request["params"]["record_audio"], false);
        assert_eq!(request["params"]["input_audio_gain"], 1.0);
        let change = command(
            r#"{"type":"configure","id":42,"changes":{"input_audio_gain":50}}"#,
            false,
        )
        .unwrap();
        assert_eq!(change["changes"]["input_audio_gain"], 0.5);
        assert_eq!(change["id"], 42);
        assert!(command(r#"{"command":"shutdown"}"#, true).is_err());
    }
}
