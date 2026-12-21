//! A single supervisor owns the worker and the realtime lease. Commands and
//! binary PCM share an ordered pipe, with no second HTTP server or audio copies
//! through JSON.
use crate::{
    engine::NativeEngine, engine_runtime::EngineRuntime, process::ManagedProcess,
    scheduler::RealtimeLease,
};
use anyhow::{bail, ensure, Context, Result};
use axum::body::Bytes;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    sync::{mpsc, oneshot, watch},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct Request {
    body: Value,
    pcm: Bytes,
    reply: oneshot::Sender<Result<(Value, Bytes)>>,
}
async fn header(output: &mut BufReader<ChildStdout>) -> Result<Value> {
    let mut line = String::new();
    output.take(65536).read_line(&mut line).await?;
    ensure!(line.ends_with('\n'), "Missing or oversized realtime reply");
    Ok(serde_json::from_str(&line)?)
}
async fn exchange(
    input: &mut ChildStdin,
    output: &mut BufReader<ChildStdout>,
    req: &Request,
) -> Result<(Value, Bytes)> {
    let mut bytes = serde_json::to_vec(&req.body)?;
    bytes.push(b'\n');
    input.write_all(&bytes).await?;
    input.write_all(&req.pcm).await?;
    input.flush().await?;
    let message = header(output).await?;
    let n = message["pcm_bytes"].as_u64().unwrap_or_default();
    ensure!(n <= 48000 * 4 && n % 4 == 0, "Invalid realtime PCM length");
    let mut data = vec![0; n as usize];
    output.read_exact(&mut data).await?;
    Ok((message, Bytes::from(data)))
}
struct Session {
    id: Uuid,
    stop: CancellationToken,
    done: watch::Receiver<bool>,
    started_at: Option<String>,
    send: mpsc::Sender<Request>,
}
#[derive(Default)]
struct State {
    generation: u64,
    session: Option<Session>,
    lease: Option<RealtimeLease>,
    logs: VecDeque<String>,
}
pub struct Realtime {
    runtime: EngineRuntime,
    state: Mutex<State>,
    operation: tokio::sync::Mutex<()>,
}
struct Completion {
    manager: Arc<Realtime>,
    id: Uuid,
    done: watch::Sender<bool>,
}
impl Drop for Completion {
    fn drop(&mut self) {
        // The supervisor declares its process after this guard. Rust drops the
        // process first even if the supervisor task is aborted during an await.
        let mut state = self.manager.state.lock().unwrap();
        if state
            .session
            .as_ref()
            .is_some_and(|session| session.id == self.id)
        {
            state.lease.take();
            state.session.take();
        }
        self.done.send_replace(true);
    }
}
pub struct AudioSession {
    manager: Arc<Realtime>,
    id: Uuid,
    pub stopped: CancellationToken,
}
impl Drop for AudioSession {
    fn drop(&mut self) {
        let state = self.manager.state.lock().unwrap();
        if let Some(session) = state.session.as_ref().filter(|s| s.id == self.id) {
            session.stop.cancel();
        }
    }
}
impl Realtime {
    pub fn new(runtime: EngineRuntime) -> Arc<Self> {
        Arc::new(Self {
            runtime,
            state: Mutex::default(),
            operation: tokio::sync::Mutex::new(()),
        })
    }
    pub fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }
    pub fn active(&self) -> Option<(String, CancellationToken)> {
        let state = self.state.lock().unwrap();
        state
            .session
            .as_ref()
            .filter(|s| !*s.done.borrow() && !s.stop.is_cancelled())
            .and_then(|s| Some((s.started_at.clone()?, s.stop.clone())))
    }
    pub fn status(&self) -> Value {
        let state = self.state.lock().unwrap();
        json!({"startedAt":state.session.as_ref().and_then(|s|s.started_at.as_ref()),"wsAudio":"/api/realtime/ws-audio","wsConfig":"/api/realtime/change-config","logs":state.logs.iter().skip(state.logs.len().saturating_sub(30)).collect::<Vec<_>>()})
    }
    fn log(&self, line: &str) {
        let mut state = self.state.lock().unwrap();
        state.logs.push_back(line.chars().take(2000).collect());
        while state.logs.len() > 200 {
            state.logs.pop_front();
        }
    }
    pub async fn start(
        self: &Arc<Self>,
        engine: &Arc<NativeEngine>,
        expected: u64,
    ) -> Result<(String, bool)> {
        let _operation = self.operation.lock().await;
        let root = engine.cancellation_token();
        if root.is_cancelled() {
            bail!("Applio is shutting down");
        }
        let pending = {
            let state = self.state.lock().unwrap();
            if state.generation != expected {
                bail!("Realtime start cancelled by stop");
            }
            if let Some(session) = &state.session {
                if !session.stop.is_cancelled() {
                    if let Some(started_at) = &session.started_at {
                        return Ok((started_at.clone(), true));
                    }
                }
                Some(session.done.clone())
            } else {
                None
            }
        };
        if let Some(mut done) = pending {
            while !*done.borrow() {
                if done.changed().await.is_err() {
                    break;
                }
            }
        }
        let (done, receiver) = watch::channel(false);
        let id = Uuid::new_v4();
        let stop = root.child_token();
        let started_at = crate::jobs::timestamp();
        let completion = Completion {
            manager: self.clone(),
            id,
            done,
        };

        let (send, mut requests) = mpsc::channel::<Request>(4);
        // A stop or shutdown during library loading must also reach the child.
        // Do not admit audio until the worker has negotiated binary framing.
        {
            let mut state = self.state.lock().unwrap();
            ensure!(
                state.generation == expected && !stop.is_cancelled(),
                "Realtime start cancelled by stop"
            );
            state.logs.clear();
            state.session = Some(Session {
                id,
                stop: stop.clone(),
                done: receiver,
                started_at: None,
                send,
            });
        }
        let spec = self.runtime.native_command(["realtime-worker"])?;
        let (mut child, stdout, _) = ManagedProcess::spawn_piped(&spec)?;
        let mut input = child.take_input()?;
        let mut output = BufReader::new(stdout);
        {
            let handshake = tokio::time::timeout(Duration::from_secs(30), header(&mut output));
            tokio::pin!(handshake);
            let ready = loop {
                tokio::select! {
                    _=stop.cancelled()=>bail!("Realtime start cancelled by stop"),
                    result=&mut handshake=>break result??,
                    diagnostic=child.next_line()=> {
                        let (_,line)=diagnostic?.context("Realtime worker exited before handshake")?;
                        self.log(&line);
                    }
                }
            };
            ensure!(
                ready["type"] == "ready" && ready["pcm_f32le"] == true,
                "Invalid realtime worker handshake"
            );
        }
        {
            let mut state = self.state.lock().unwrap();
            ensure!(!stop.is_cancelled(), "Realtime start cancelled by stop");
            state
                .session
                .as_mut()
                .context("Realtime stopped")?
                .started_at = Some(started_at.clone());
        }
        let manager = self.clone();
        tokio::spawn(async move {
            let _completion = completion;
            let mut child = child;
            // Keep stderr draining even while an expensive model load is running.
            {
                let serve = async {
                    while let Some(req) = requests.recv().await {
                        let result = tokio::time::timeout(
                            Duration::from_secs(90),
                            exchange(&mut input, &mut output, &req),
                        )
                        .await
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("Realtime worker timed out")));
                        let fatal = result.is_err();
                        let _ = req.reply.send(result);
                        if fatal {
                            break;
                        }
                    }
                };
                tokio::pin!(serve);
                loop {
                    tokio::select! {
                        _=stop.cancelled()=>break,
                        _=&mut serve=>break,
                        line=child.next_line()=>match line {
                            Ok(Some((_,line)))=>manager.log(&line),
                            _=>break,
                        }
                    }
                }
            }
            stop.cancel();
            // EOF lets the engine finalize recordings before it exits.
            drop(input);
            if !matches!(
                tokio::time::timeout(Duration::from_secs(4), child.wait()).await,
                Ok(Ok(_))
            ) {
                let _ = child.stop().await;
            }
        });
        Ok((started_at, false))
    }
    pub async fn request(
        &self,
        stop: &CancellationToken,
        body: Value,
        pcm: Bytes,
    ) -> Result<(Value, Bytes)> {
        let send = {
            let state = self.state.lock().unwrap();
            ensure!(!stop.is_cancelled(), "Realtime stopped");
            ensure!(state.lease.is_some(), "No active audio stream");
            state
                .session
                .as_ref()
                .context("Realtime stopped")?
                .send
                .clone()
        };
        let (reply, rx) = oneshot::channel();
        tokio::select! {
            _=stop.cancelled()=>bail!("Realtime stopped"),
            result=async {
                send.send(Request{body,pcm,reply}).await.map_err(|_|anyhow::anyhow!("Realtime stopped"))?;
                rx.await?
            }=>result
        }
    }
    pub fn begin_audio(self: &Arc<Self>, engine: &NativeEngine) -> Option<AudioSession> {
        let mut state = self.state.lock().unwrap();
        let session = state
            .session
            .as_ref()
            .filter(|s| s.started_at.is_some() && !s.stop.is_cancelled())?;
        let (id, stopped) = (session.id, session.stop.clone());
        if state.lease.is_some() {
            return None;
        }
        state.lease = Some(engine.scheduler.begin_realtime()?);
        Some(AudioSession {
            manager: self.clone(),
            id,
            stopped,
        })
    }
    pub async fn stop(&self) -> Result<()> {
        let pending = {
            let mut state = self.state.lock().unwrap();
            state.generation += 1;
            state.session.as_ref().map(|session| {
                session.stop.cancel();
                session.done.clone()
            })
        };
        if let Some(mut done) = pending {
            tokio::time::timeout(Duration::from_secs(10), async {
                while !*done.borrow() {
                    if done.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await
            .map_err(|_| anyhow::anyhow!("Realtime did not stop in time"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::RuntimeReadiness, ApiConfig};

    fn fixture(script: &str) -> Result<(tempfile::TempDir, Arc<NativeEngine>)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let backend = root.join("backend/applio");
        std::fs::create_dir_all(&backend)?;
        std::fs::create_dir_all(root.join("assets"))?;
        std::fs::write(root.join("assets/config_template.json"), "{}")?;
        std::fs::write(backend.join("requirements-engine.txt"), "")?;
        std::fs::write(backend.join("realtime-worker.py"), script)?;
        let runtime = EngineRuntime::with_python(
            &ApiConfig {
                code_root: root.into(),
                data_root: root.join("data"),
                config_dir: root.join("cfg"),
            },
            Some(if cfg!(windows) { "python" } else { "python3" }.into()),
        )?;
        let engine = NativeEngine::open(
            runtime.clone(),
            Arc::new(RuntimeReadiness::new(runtime, true)),
        )?;
        Ok((temp, engine))
    }
    #[tokio::test]
    async fn stop_interrupts_an_unresponsive_handshake() -> Result<()> {
        let (_temp, engine) = fixture("import time; time.sleep(60)")?;
        let rt = &engine.realtime;
        let running = engine.clone();
        let start = tokio::spawn(async move { running.realtime.start(&running, 0).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while rt.state.lock().unwrap().session.is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert!(rt.begin_audio(&engine).is_none());
        assert!(rt.active().is_none());
        tokio::time::timeout(Duration::from_secs(5), rt.stop()).await??;
        assert!(start.await?.is_err());
        assert!(rt.state.lock().unwrap().session.is_none());
        engine.shutdown().await
    }
    #[tokio::test]
    async fn binary_stream_keeps_frames_aligned_and_releases_gpu_on_disconnect() -> Result<()> {
        let (_temp, engine) = fixture(
            r#"
import json, sys
print(json.dumps(dict(type="ready",pcm_f32le=True)),flush=True)
inp=sys.stdin.buffer
while line:=inp.readline():
    req=json.loads(line)
    block=inp.read(req["pcm_bytes"])
    print(json.dumps(dict(type="audio",pcm_bytes=len(block))),flush=True)
    sys.stdout.buffer.write(block)
    sys.stdout.buffer.flush()
"#,
        )?;
        let rt = &engine.realtime;
        let generation = rt.generation();
        rt.start(&engine, generation).await?;
        assert!(!engine.scheduler.status().realtime);
        let guard = rt.begin_audio(&engine).unwrap();
        assert!(rt.begin_audio(&engine).is_none());
        for len in [480 * 4, 48000 * 4, 12000 * 4] {
            let frame = Bytes::from(vec![b'\n'; len]);
            let (msg, output) = rt
                .request(
                    &guard.stopped,
                    json!({"command":"block_pcm","pcm_bytes":len}),
                    frame.clone(),
                )
                .await?;
            assert_eq!(frame, output);
            assert_eq!(msg["type"], "audio");
        }
        drop(guard);
        rt.stop().await?;
        assert!(!engine.scheduler.status().realtime);
        assert!(rt.start(&engine, generation).await.is_err());
        engine.shutdown().await
    }
}
