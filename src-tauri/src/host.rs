// The GUI host. It spawns the engine, owns the pipe ends, and is the only
// process allowed to touch the SQLite index.
//
// No HTTP, no socket, no listener: Tauri's IPC delivers these commands to the
// renderer, and the renderer talks to the engine only through this host.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use tauri::{AppHandle, Emitter};
use tokio::sync::{broadcast, Mutex};

use crate::db::Db;

pub struct Host {
    pub db: Arc<Db>,
    /// The model key lives in the OS keychain, never the DB. The host holds
    /// this handle only; no method here ever returns the secret over IPC.
    pub vault: crate::vault::KeyVault,
    pub children: Mutex<HashMap<String, Arc<crate::engine::child::EngineChild>>>,
    /// Live indexers, one per running child: they turn the pipe's lines into
    /// index rows as they arrive instead of waiting for the file tail.
    pub live: StdMutex<HashMap<String, Arc<crate::engine::ingester::LiveIndex>>>,
    pub watcher: Arc<crate::engine::watch::Watcher>,
    pub events: broadcast::Sender<crate::engine::child::EngineEvent>,
    pub pty: Arc<crate::pty::PtyManager>,
}

impl Host {
    pub fn new(db: Arc<Db>) -> Arc<Self> {
        let (events, _) = broadcast::channel(8192);
        Arc::new(Self {
            db,
            vault: crate::vault::KeyVault::new(),
            children: Mutex::new(HashMap::new()),
            live: StdMutex::new(HashMap::new()),
            watcher: Arc::new(crate::engine::watch::Watcher::new()),
            events,
            pty: Arc::new(crate::pty::PtyManager::default()),
        })
    }

    /// Forward every engine event to the renderer over Tauri's own IPC with a
    /// 28ms delta-coalescing window for high-frequency `content_block_delta`
    /// text/thinking tokens so the renderer never sees `engine://lagged`.
    pub fn start_pump(self: &Arc<Self>, app: AppHandle) {
        let mut rx = self.events.subscribe();
        let host = self.clone();
        tauri::async_runtime::spawn(async move {
            use std::collections::BTreeMap;
            let mut pending_deltas: BTreeMap<(String, i64, String), Value> = BTreeMap::new();
            let mut flush_tick = tokio::time::interval(std::time::Duration::from_millis(28));
            flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            fn flush_all(app: &AppHandle, map: &mut BTreeMap<(String, i64, String), Value>) {
                for ((sid, _, _), line) in std::mem::take(map) {
                    let _ = app.emit(
                        "engine://event",
                        json!({"sessionId": sid, "line": line}),
                    );
                }
            }

            fn try_coalesce(
                map: &mut BTreeMap<(String, i64, String), Value>,
                session_id: &str,
                line: &Value,
            ) -> bool {
                if line.get("type").and_then(Value::as_str) != Some("stream_event") {
                    return false;
                }
                let Some(ev) = line.get("event") else { return false };
                if ev.get("type").and_then(Value::as_str) != Some("content_block_delta") {
                    return false;
                }
                let Some(index) = ev.get("index").and_then(Value::as_i64) else {
                    return false;
                };
                let Some(delta) = ev.get("delta") else { return false };
                let dtype = delta.get("type").and_then(Value::as_str).unwrap_or("");
                let field = match dtype {
                    "text_delta" => "text",
                    "thinking_delta" => "thinking",
                    _ => return false,
                };
                let chunk = delta.get(field).and_then(Value::as_str).unwrap_or("");
                let key = (session_id.to_string(), index, dtype.to_string());
                if let Some(existing) = map.get_mut(&key) {
                    if let Some(prev) = existing
                        .pointer_mut(&format!("/event/delta/{field}"))
                        .and_then(|v| {
                            let cur = v.as_str().unwrap_or("").to_string();
                            *v = json!(format!("{cur}{chunk}"));
                            Some(())
                        })
                    {
                        let _ = prev;
                        return true;
                    }
                }
                map.insert(key, line.clone());
                true
            }

            loop {
                tokio::select! {
                    recv = rx.recv() => {
                        match recv {
                            Ok(ev) => {
                                let is_exit = ev.line.get("type").and_then(Value::as_str) == Some("system")
                                    && ev.line.get("subtype").and_then(Value::as_str) == Some("engine_exited");
                                if is_exit {
                                    flush_all(&app, &mut pending_deltas);
                                    host.remove_child(&ev.session_id).await;
                                    let _ = app.emit(
                                        "engine://exited",
                                        json!({"sessionId": ev.session_id}),
                                    );
                                }
                                if !try_coalesce(&mut pending_deltas, &ev.session_id, &ev.line) {
                                    flush_all(&app, &mut pending_deltas);
                                    let _ = app.emit(
                                        "engine://event",
                                        json!({"sessionId": ev.session_id, "line": ev.line}),
                                    );
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                                flush_all(&app, &mut pending_deltas);
                                let _ = app.emit("engine://lagged", json!({"dropped": n}));
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                flush_all(&app, &mut pending_deltas);
                                break;
                            }
                        }
                    }
                    _ = flush_tick.tick(), if !pending_deltas.is_empty() => {
                        flush_all(&app, &mut pending_deltas);
                    }
                }
            }
        });
    }

    pub async fn child(&self, session_id: &str) -> Option<Arc<crate::engine::child::EngineChild>> {
        self.children.lock().await.get(session_id).cloned()
    }

    pub async fn insert_child(
        &self,
        session_id: &str,
        child: Arc<crate::engine::child::EngineChild>,
    ) {
        self.watcher.mark_live(session_id).await;
        self.children
            .lock()
            .await
            .insert(session_id.to_string(), child);
    }

    pub async fn remove_child(&self, session_id: &str) {
        self.children.lock().await.remove(session_id);
        self.watcher.unmark_live(session_id).await;
        if let Ok(mut live) = self.live.lock() {
            live.remove(session_id);
        }
    }
}
