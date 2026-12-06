// Tauri commands. These are the renderer's only door to the host: no HTTP route
// exists anywhere in the product, by construction.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::db::{history, projects, transcript, Scope};
use crate::engine::child::EngineChild;
use crate::host::Host;

#[tauri::command]
pub async fn open_project(
    path: String,
    name: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let canonical = std::fs::canonicalize(&path).map_err(|e| e.to_string())?;
    let path_str = canonical.to_string_lossy().to_string();
    let name = name.unwrap_or_else(|| {
        canonical
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| path_str.clone())
    });

    let scope = Scope::root();
    let p = host
        .db
        .read(&scope, |conn| Ok(projects::open_project(conn, &path_str, &name)?))
        .map_err(|e| e.to_string())?;

    Ok(json!({"id": p.id, "path": p.path, "name": p.name}))
}

#[tauri::command]
pub async fn list_projects(host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let scope = Scope::root();
    let rows = host
        .db
        .read(&scope, |conn| Ok(projects::list_projects(conn)?))
        .map_err(|e| e.to_string())?;
    Ok(Value::Array(rows))
}

#[tauri::command]
pub async fn list_sessions(
    project_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id.clone());
    let rows = host
        .db
        .read(&scope, |conn| Ok(history::list_sessions(conn, &project_id)?))
        .map_err(|e| e.to_string())?;
    Ok(Value::Array(rows))
}

#[tauri::command]
pub async fn get_session(
    project_id: String,
    session_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id.clone());
    let row = host
        .db
        .read(&scope, |conn| {
            Ok(history::get_session(conn, &project_id, &session_id)?)
        })
        .map_err(|e| e.to_string())?;
    Ok(row.unwrap_or(Value::Null))
}

#[tauri::command]
pub async fn delete_session(
    project_id: String,
    session_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    if let Some(child) = host.child(&session_id).await {
        child.shutdown().await.map_err(|e| e.to_string())?;
        host.remove_child(&session_id).await;
    }
    let scope = Scope::write_all(Scope::read(project_id));
    host.db
        .write(&scope, |tx| {
            history::delete_session(tx, &scope, &session_id)?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn read_messages(
    project_id: String,
    session_id: String,
    limit: Option<i64>,
    before_rowid: Option<i64>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id);
    let rows = host
        .db
        .read(&scope, |conn| {
            Ok(transcript::read_messages(
                conn,
                &scope,
                &session_id,
                limit.unwrap_or(200),
                before_rowid,
            )?)
        })
        .map_err(|e| e.to_string())?;
    Ok(Value::Array(rows))
}

#[tauri::command]
pub async fn list_rules(project_id: String, host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let scope = Scope::read(project_id);
    let rows = host
        .db
        .read(&scope, |conn| {
            Ok(crate::db::decisions::list_rules(conn, &scope.project_id)?)
        })
        .map_err(|e| e.to_string())?;
    Ok(Value::Array(rows))
}

#[tauri::command]
pub async fn upsert_rule(
    project_id: String,
    rule_type: String,
    tool: String,
    pattern: Option<String>,
    scope_name: Option<String>,
    origin: Option<String>,
    enabled: Option<bool>,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let scope = Scope::write_all(Scope::read(&project_id));
    let input = crate::db::decisions::RuleInput {
        rule_type,
        tool,
        pattern,
        scope: scope_name.unwrap_or_else(|| "local".to_string()),
        origin: origin.unwrap_or_else(|| "user".to_string()),
        enabled: enabled.unwrap_or(true),
    };
    host.db
        .write(&scope, |tx| {
            crate::db::decisions::upsert_rule(tx, &scope.project_id, &input)?;
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    sync_rules_to_engine(&host, &project_id).await;
    Ok(())
}

#[tauri::command]
pub async fn delete_rule(
    project_id: String,
    id: String,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let scope = Scope::write_all(Scope::read(project_id.clone()));
    host.db
        .write(&scope, |tx| {
            crate::db::decisions::delete_rule(tx, &scope, &id)?;
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    sync_rules_to_engine(&host, &project_id).await;
    Ok(())
}

async fn sync_rules_to_engine(host: &Arc<Host>, project_id: &str) {
    let scope = Scope::read(project_id.to_string());
    let Ok(rules) = host.db.read(&scope, |c| Ok(crate::db::decisions::list_rules(c, project_id)?)) else { return };
    let Ok(path) = host.db.read(&scope, |c| {
        Ok(c.query_row("select path from projects where id = ?1", [project_id], |r| r.get::<_, String>(0)).ok())
    }) else { return };
    let Some(path) = path else { return };
    let settings_path = std::path::Path::new(&path).join(".kiri").join("settings.local.json");
    let mut root = std::fs::read_to_string(&settings_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_else(|| json!({}));
    let mut allow = Vec::new();
    let mut deny = Vec::new();
    let mut ask = Vec::new();
    for r in rules {
        if !r.get("enabled").and_then(Value::as_bool).unwrap_or(false) { continue; }
        let tool = r.get("tool").and_then(Value::as_str).unwrap_or("");
        let pattern = r.get("pattern").and_then(Value::as_str).unwrap_or("*");
        let text = format!("{tool}({pattern})");
        match r.get("ruleType").and_then(Value::as_str).unwrap_or("") {
            "allow" => allow.push(text),
            "deny" => deny.push(text),
            "ask" => ask.push(text),
            _ => {}
        }
    }
    let Some(obj) = root.as_object_mut() else { return };
    let perms = obj.entry("permissions".to_string()).or_insert_with(|| json!({}));
    if let Some(p) = perms.as_object_mut() {
        p.insert("allow".into(), json!(allow));
        p.insert("deny".into(), json!(deny));
        p.insert("ask".into(), json!(ask));
    }
    if let Some(dir) = settings_path.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::write(&settings_path, serde_json::to_string_pretty(&root).unwrap_or_default());

    let Ok(ids) = host.db.read(&Scope::root(), |c| {
        let mut st = c.prepare("select id from sessions where project_id = ?1")?;
        let rows = st.query_map([project_id], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }) else { return };
    for id in ids {
        if let Some(child) = host.child(&id).await {
            let _ = child.request("reinitialize", json!({}), Duration::from_secs(5)).await;
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageAttachment {
    pub sha256: String,
    pub mime_type: String,
}

struct TempFileGuard(std::path::PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn safe_git_cmd() -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    let keep: Vec<(&str, String)> = [
        "PATH", "HOME", "USERPROFILE", "TEMP", "TMP", "LANG", "TERM",
        "SYSTEMROOT", "COMSPEC", "PATHEXT", "WINDIR",
    ]
    .iter()
    .filter_map(|k| std::env::var(k).ok().map(|v| (*k, v)))
    .collect();
    cmd.env_clear();
    for (k, v) in keep {
        cmd.env(k, v);
    }
    cmd
}

pub(crate) async fn spawn_child_wired(
    host: &Arc<Host>,
    id: &str,
    project_id: &str,
    workdir: &str,
    transcript: &std::path::Path,
    extra: &[String],
    resource_dir: Option<&std::path::Path>,
    provider_id: Option<&str>,
    permission_mode: &str,
) -> Result<Arc<EngineChild>, String> {
    let db = host.db.clone();
    let provider = {
        let scope = Scope::root();
        let pid_opt = provider_id.map(str::to_string).or_else(|| {
            db.read(&scope, |c| Ok(crate::db::providers::active_id(c)))
                .unwrap_or(None)
        });
        db.read(&scope, |c| match pid_opt {
            Some(pid) => Ok(crate::db::providers::get(c, &pid)?),
            None => Ok(crate::db::providers::active(c)?),
        })
        .map_err(|e| e.to_string())?
    };

    let child = EngineChild::spawn(id, workdir, extra, resource_dir, provider.as_ref())
        .map_err(|e| e.to_string())?;

    let live = crate::engine::ingester::LiveIndex::new(db.clone(), project_id, id);
    if let Ok(mut l) = host.live.lock() {
        l.insert(id.to_string(), live.clone());
    }
    let mut rx = child.events.subscribe();
    let tx = host.events.clone();
    tauri::async_runtime::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            live.line(&ev.line).await;
            if tx.send(ev).is_err() {
                break;
            }
        }
    });

    host.insert_child(id, child.clone()).await;
    host.watcher
        .register(transcript.to_path_buf(), id.to_string(), project_id.to_string(), 0)
        .await;

    let init_child = child.clone();
    let events = host.events.clone();
    let sid = id.to_string();
    let mode = permission_mode.to_string();
    tauri::async_runtime::spawn(async move {
        match init_child
            .request(
                "initialize",
                json!({
                    "clientInfo": {"name": "kiri", "version": env!("CARGO_PKG_VERSION")},
                    "permissionMode": mode,
                }),
                Duration::from_secs(5),
            )
            .await
        {
            Ok(reply) => {
                let inner = reply.get("response").cloned().unwrap_or(reply);
                let mut obj = inner.as_object().cloned().unwrap_or_default();
                obj.insert("type".into(), json!("system"));
                obj.insert("subtype".into(), json!("init"));
                obj.insert("session_id".into(), json!(sid));
                let _ = events.send(crate::engine::child::EngineEvent {
                    session_id: sid.clone(),
                    line: Value::Object(obj),
                });
            }
            Err(e) => eprintln!("[kiri] initialize: {e}"),
        }
    });

    Ok(child)
}

/// Return a live `EngineChild` for `session_id`, transparently resuming it
/// from SQLite if it was hibernated due to idle timeout.
pub async fn ensure_live_child(
    host: &Arc<Host>,
    session_id: &str,
    resource_dir: Option<&std::path::Path>,
) -> Result<Arc<EngineChild>, String> {
    if let Some(child) = host.child(session_id).await {
        return Ok(child);
    }

    let row: Option<(String, String, String, String, String, String)> = {
        let scope = Scope::root();
        host.db
            .read(&scope, |c| {
                Ok(c.query_row(
                    "select s.project_id, s.model, coalesce(s.effort, ''), s.permission_mode, s.transcript_path, p.path
                       from sessions s
                       join projects p on p.id = s.project_id
                      where s.id = ?1",
                    [session_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    },
                )
                .ok())
            })
            .map_err(|e| e.to_string())?
    };

    let Some((project_id, model, effort, mode, transcript_path, workdir)) = row else {
        return Err(format!("no live engine for session {session_id}"));
    };

    let resume_arg = if !transcript_path.is_empty() && std::path::Path::new(&transcript_path).exists() {
        transcript_path.clone()
    } else {
        session_id.to_string()
    };

    let mut extra = vec![
        "--resume".to_string(),
        resume_arg,
        "--model".to_string(),
        model,
        "--permission-mode".to_string(),
        mode.clone(),
    ];
    if !effort.trim().is_empty() {
        extra.push("--effort".into());
        extra.push(effort);
    }

    let transcript_pb = if transcript_path.is_empty() {
        crate::db::projects_dir()
            .join(crate::engine::ingester::slug(std::path::Path::new(&workdir)))
            .join(format!("{session_id}.jsonl"))
    } else {
        std::path::PathBuf::from(&transcript_path)
    };

    let child = spawn_child_wired(
        host,
        session_id,
        &project_id,
        &workdir,
        &transcript_pb,
        &extra,
        resource_dir,
        None,
        &mode,
    )
    .await?;

    let pid = child.pid.map(|p| p as i64).unwrap_or(0);
    let _ = host.db.write(&Scope::root(), |tx| {
        tx.execute(
            "update sessions set pid = ?1, status = 'active', ended_at = null where id = ?2",
            rusqlite::params![pid, session_id],
        )?;
        Ok(())
    });

    Ok(child)
}

#[tauri::command]
pub async fn spawn_session(
    app: AppHandle,
    project_id: String,
    workspace_id: Option<String>,
    session_id: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    permission_mode: Option<String>,
    resume: Option<String>,
    fork_of: Option<String>,
    provider_id: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let db = host.db.clone();
    let project = {
        let scope = Scope::root();
        db.read(&scope, |c| {
            Ok(crate::db::projects::project_for_path(c, cwd.as_deref().unwrap_or(""))?)
        })
        .map_err(|e| e.to_string())?
    };

    let workdir = cwd.unwrap_or_else(|| {
        project
            .as_ref()
            .map(|p| p.path.clone())
            .unwrap_or_else(|| ".".to_string())
    });
    let resume_stem = resume.as_deref().map(|t| {
        let p = std::path::Path::new(t);
        p.file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| t.to_string())
    });
    let id = if fork_of.is_some() {
        session_id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    } else {
        resume_stem
            .clone()
            .or_else(|| session_id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    };
    let transcript = crate::db::projects_dir()
        .join(crate::engine::ingester::slug(std::path::Path::new(&workdir)))
        .join(format!("{id}.jsonl"));

    let mut extra: Vec<String> = Vec::new();
    if let Some(m) = &model {
        extra.push("--model".into());
        extra.push(m.clone());
    }
    if let Some(e) = &effort {
        extra.push("--effort".into());
        extra.push(e.clone());
    }
    if let Some(m) = &permission_mode {
        extra.push("--permission-mode".into());
        extra.push(m.clone());
    }
    if let Some(r) = &resume {
        extra.push("--resume".into());
        extra.push(r.clone());
        // A fork must be told to fork: `--resume` alone continues the source
        // transcript, which is the opposite of what the picker's button says.
        if fork_of.is_some() {
            extra.push("--fork-session".into());
        }
    }
    // The host owns the transcript path it writes to `sessions`, so a fresh
    // session must use the id the host just minted. A resumed one does
    // not: the engine derives the id from `--resume`, and the row above points
    // at that same file. Sending `--session-id` there would override the
    // resume and fork silently.
    if resume.is_none() {
        extra.push("--session-id".into());
        extra.push(id.clone());
    }

    let resource_dir = app.path().resource_dir().ok();
    let mode = permission_mode.clone().unwrap_or_else(|| "default".to_string());
    let child = spawn_child_wired(
        &host,
        &id,
        &project_id,
        &workdir,
        &transcript,
        &extra,
        resource_dir.as_deref(),
        provider_id.as_deref(),
        &mode,
    )
    .await?;

    // The session row is written before the first prompt, so a GUI crash during
    // spawn still leaves a session that can be reopened.
    let scope = Scope::root();
    let pid = child.pid.map(|p| p as i64).unwrap_or(0);
    db.write(&scope, |tx| {
        crate::db::history::upsert_session(
            tx,
            &project_id,
            workspace_id.as_deref(),
            &id,
            None,
            model.as_deref().unwrap_or("claude-opus-5-5"),
            effort.as_deref(),
            &mode,
            &transcript.to_string_lossy(),
            Some(pid),
            fork_of.as_deref(),
        )?;
        Ok(())
    })
    .map_err(|e| e.to_string())?;

    let _ = app.emit(
        "engine://spawned",
        json!({"sessionId": id, "pid": pid, "transcript": transcript}),
    );

    Ok(json!({"sessionId": id, "pid": pid}))
}

#[tauri::command]
pub async fn send_prompt(
    app: AppHandle,
    session_id: String,
    text: String,
    images: Option<Vec<ImageAttachment>>,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let resource_dir = app.path().resource_dir().ok();
    let child = ensure_live_child(&host, &session_id, resource_dir.as_deref()).await?;

    let ctx = {
        let scope = Scope::root();
        host.db
            .read(&scope, |c| {
                Ok(c.query_row(
                    "select model, coalesce(effort, ''), permission_mode
                       from sessions where id = ?1",
                    [&session_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
                .ok())
            })
            .ok()
            .flatten()
    };

    if let Some(imgs) = images.as_ref().filter(|v| !v.is_empty()) {
        let mut blocks = vec![json!({"type": "text", "text": text})];
        for img in imgs {
            if !crate::db::checkpoints::is_valid_sha256(&img.sha256) {
                return Err(format!("invalid image sha256: {}", img.sha256));
            }
            blocks.push(json!({
                "type": "image_blob",
                "sha256": img.sha256,
                "mime_type": img.mime_type,
            }));
        }
        child
            .send_user_blocks(blocks)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        child.send_user_prompt(&text).await.map_err(|e| e.to_string())?;
    }

    if let Ok(live) = host.live.lock() {
        if let Some(l) = live.get(&session_id) {
            if let Some((model, effort, mode)) = ctx {
                l.prompt_sent(&text, &mode, &effort, &model);
            } else {
                l.prompt_sent(&text, "", "", "");
            }
        }
    }

    Ok(())
}

#[tauri::command]
pub async fn interrupt_session(
    session_id: String,
    cancel_queued: Option<bool>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let child = host
        .child(&session_id)
        .await
        .ok_or_else(|| format!("no live engine for session {session_id}"))?;
    let reply = child
        .request(
            "interrupt",
            json!({"cancel_queued": cancel_queued.unwrap_or(false)}),
            Duration::from_secs(10),
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(reply.get("response").cloned().unwrap_or(reply))
}

#[tauri::command]
pub async fn answer_permission(
    session_id: String,
    request_id: String,
    behavior: String,
    message: Option<String>,
    updated_input: Option<Value>,
    destination: Option<String>,
    rule: Option<Value>,
    answers: Option<Value>,
    response: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let child = host
        .child(&session_id)
        .await
        .ok_or_else(|| format!("no live engine for session {session_id}"))?;
    let mut extra = json!({});
    if let Some(m) = message.clone() {
        extra["message"] = Value::String(m);
    }
    if let Some(u) = updated_input {
        extra["updated_input"] = u;
    }
    if let Some(d) = destination.clone() {
        extra["destination"] = Value::String(d);
    }
    if let Some(r) = rule.clone() {
        extra["rule"] = r;
    }
    if let Some(a) = answers.clone() {
        extra["answers"] = a;
    }
    if let Some(r) = response.clone() {
        extra["response"] = Value::String(r);
    }
    let scope = Scope::root();
    if answers.is_some() || response.is_some() {
        let payload = json!({"answers": answers.clone().unwrap_or(Value::Null), "response": response.clone()});
        host.db
            .write(&scope, |tx| {
                let won = crate::db::decisions::answer_question(tx, &request_id, &payload)?;
                if !won {
                    return Err(anyhow::anyhow!("too_late"));
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
    } else if matches!(behavior.as_str(), "allow" | "deny") {
        host.db
            .write(&scope, |tx| {
                let won = crate::db::decisions::resolve(
                    tx,
                    &request_id,
                    if behavior == "allow" { "allowed" } else { "denied" },
                    message.as_deref(),
                )?;
                if !won {
                    return Err(anyhow::anyhow!("too_late"));
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
    }

    child
        .answer_permission(&request_id, &behavior, extra)
        .await
        .map_err(|e| e.to_string())?;

    if behavior == "allow" {
        if let Some(r) = rule.clone() {
            let text = r.get("rule").and_then(Value::as_str).or_else(|| r.as_str()).unwrap_or("");
            if !text.is_empty() {
                let (tool, pattern) = match text.split_once('(') {
                    Some((t, rest)) => (t.to_string(), Some(rest.trim_end_matches(')').to_string()).filter(|p| p != "*")),
                    None => (text.to_string(), None),
                };
                let scope_name = match destination.as_deref() {
                    Some("userSettings") => "user",
                    Some("projectSettings") => "project",
                    _ => "local",
                };
                let _ = host.db.write(&Scope::root(), |tx| {
                    let project_id: Option<String> = tx.query_row(
                        "select project_id from sessions where id = ?1",
                        [&session_id],
                        |row| row.get(0),
                    ).ok();
                    if let Some(pid) = project_id {
                        crate::db::decisions::upsert_rule(tx, &pid, &crate::db::decisions::RuleInput {
                            rule_type: "allow".into(),
                            tool,
                            pattern,
                            scope: scope_name.into(),
                            origin: "always_allow".into(),
                            enabled: true,
                        })?;
                    }
                    Ok(())
                });
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn set_permission_mode(
    app: AppHandle,
    session_id: String,
    mode: String,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let resource_dir = app.path().resource_dir().ok();
    let child = ensure_live_child(&host, &session_id, resource_dir.as_deref()).await?;
    child
        .request("setPermissionMode", json!({"mode": mode}), Duration::from_secs(10))
        .await
        .map_err(|e| e.to_string())?;
    host.db
        .write(&Scope::root(), |tx| {
            tx.execute(
                "update sessions set permission_mode = ?1 where id = ?2",
                rusqlite::params![mode, session_id],
            )?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_model(
    app: AppHandle,
    session_id: String,
    model: String,
    effort: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let resource_dir = app.path().resource_dir().ok();
    let child = ensure_live_child(&host, &session_id, resource_dir.as_deref()).await?;
    child
        .request(
            "setModel",
            json!({"model": model, "effort": effort}),
            Duration::from_secs(10),
        )
        .await
        .map_err(|e| e.to_string())?;
    host.db
        .write(&Scope::root(), |tx| {
            tx.execute(
                "update sessions set model = ?1, effort = coalesce(?2, effort) where id = ?3",
                rusqlite::params![model, effort, session_id],
            )?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn context_usage(
    app: AppHandle,
    session_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let resource_dir = app.path().resource_dir().ok();
    let child = ensure_live_child(&host, &session_id, resource_dir.as_deref()).await?;
    let reply = child
        .request("getContextUsage", json!({}), Duration::from_secs(15))
        .await
        .map_err(|e| e.to_string())?;
    Ok(reply.get("response").cloned().unwrap_or(reply))
}

#[tauri::command]
pub async fn compact_session(
    app: AppHandle,
    session_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let resource_dir = app.path().resource_dir().ok();
    let child = ensure_live_child(&host, &session_id, resource_dir.as_deref()).await?;
    let reply = child
        .request("compact", json!({}), Duration::from_secs(60))
        .await
        .map_err(|e| e.to_string())?;
    Ok(reply.get("response").cloned().unwrap_or(reply))
}

#[tauri::command]
pub async fn list_tasks(session_id: String, host: State<'_, Arc<Host>>) -> Result<Value, String> {
    if let Some(child) = host.child(&session_id).await {
        if let Ok(reply) = child.request("listTasks", json!({}), Duration::from_secs(5)).await {
            let inner = reply.get("response").cloned().unwrap_or(reply);
            let tasks = inner.get("tasks").and_then(Value::as_array).cloned()
                .or_else(|| inner.as_array().cloned())
                .unwrap_or_default();
            let scope = Scope::root();
            let _ = host.db.write(&scope, |tx| {
                for t in tasks {
                    let id = t.get("id").and_then(Value::as_str).unwrap_or_default();
                    if id.is_empty() { continue; }
                    let kind = t.get("kind").and_then(Value::as_str).unwrap_or("bash");
                    let subject = t.get("subject").or_else(|| t.get("description")).and_then(Value::as_str).unwrap_or(id);
                    let status = match t.get("status").and_then(Value::as_str).unwrap_or("running") {
                        "running" => "in_progress",
                        "done" => "completed",
                        "error" => "failed",
                        other => other,
                    };
                    crate::db::background::upsert_task(
                        tx, id, &session_id, None, kind, subject,
                        t.get("description").and_then(Value::as_str),
                        t.get("activeForm").and_then(Value::as_str),
                        status, None,
                        t.get("subagentId").and_then(Value::as_str),
                        &t,
                    )?;
                }
                Ok(())
            });
        }
    }
    let scope = Scope::root();
    let rows = host
        .db
        .read(&scope, |c| Ok(crate::db::background::list_tasks(c, &session_id)?))
        .map_err(|e| e.to_string())?;
    Ok(Value::Array(rows))
}

#[tauri::command]
pub async fn stop_task(session_id: String, task_id: String, host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let child = host
        .child(&session_id)
        .await
        .ok_or_else(|| format!("no live engine for session {session_id}"))?;
    let reply = child
        .request("stopTask", json!({"path": task_id, "task_id": task_id}), Duration::from_secs(10))
        .await
        .map_err(|e| e.to_string())?;
    let scope = Scope::root();
    let _ = host.db.write(&scope, |tx| {
        crate::db::background::set_task_status(tx, &task_id, "stopped")?;
        Ok(())
    });
    Ok(reply.get("response").cloned().unwrap_or(reply))
}

#[tauri::command]
pub async fn search_blocks(
    project_id: String,
    query: String,
    limit: Option<i64>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id);
    let hits = host
        .db
        .read(&scope, |c| {
            Ok(crate::db::search::search(
                c,
                &scope.project_id,
                &query,
                limit.unwrap_or(50),
            )?)
        })
        .map_err(|e| e.to_string())?;
    Ok(serde_json::to_value(hits).unwrap_or(Value::Null))
}

#[tauri::command]
pub async fn export_session(
    project_id: String,
    session_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<String, String> {
    let scope = Scope::read(project_id);
    host.db
        .read(&scope, |c| {
            Ok(crate::db::search::export_markdown(
                c,
                &scope.project_id,
                &session_id,
            )?)
        })
        .map_err(|e| e.to_string())
}

/// Write an exported transcript to disk.
///
/// This used to be `std::fs::write(path, content)` with both arguments chosen by
/// the renderer: an arbitrary-file-write primitive reachable from any renderer
/// compromise (or from model output that reaches an export button). The scope is
/// now enforced here, in the host, because the renderer's own checks are
/// advisory once the IPC boundary is crossed.
#[tauri::command]
pub async fn write_export(path: String, content: String) -> Result<(), String> {
    let target = safe_export_path(&path).map_err(|e| e.to_string())?;
    if content.len() > MAX_EXPORT_BYTES {
        return Err(format!(
            "export is {} bytes; the limit is {MAX_EXPORT_BYTES}",
            content.len()
        ));
    }
    std::fs::write(&target, content).map_err(|e| e.to_string())
}

/// 32 MiB. A transcript export is text and a long session is a few hundred KiB;
/// a ceiling this far above real use only ever stops an accident or an abuse.
const MAX_EXPORT_BYTES: usize = 32 * 1024 * 1024;

/// Resolve and vet an export destination.
///
/// Allowed: an existing directory under the user's home that is a normal
/// documents/download area, and only a plain file name inside it. Refused:
/// relative paths, paths outside home, executable and script extensions,
/// anything inside `.git` or a config directory, and symlinks (a symlink is how
/// a "safe" path becomes an unsafe one after the check).
fn safe_export_path(raw: &str) -> anyhow::Result<std::path::PathBuf> {
    use anyhow::{bail, Context};

    let path = std::path::PathBuf::from(raw);
    if !path.is_absolute() {
        bail!("export path must be absolute");
    }
    if path.components().any(|c| c.as_os_str() == "..") {
        bail!("export path must not contain ..");
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("export path has no file name")?;

    // Extension allowlist rather than a blocklist: a blocklist has to name every
    // executable form on every platform, and this only has to name the four
    // things an export actually is.
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "md" | "markdown" | "txt" | "json") {
        bail!("export must be .md, .markdown, .txt or .json");
    }

    let home = dirs::home_dir().context("no home directory")?;
    let home = home.canonicalize().unwrap_or(home);
    let parent = path.parent().context("export path has no parent")?;
    let parent = parent
        .canonicalize()
        .with_context(|| format!("export directory does not exist: {}", parent.display()))?;
    if !parent.starts_with(&home) {
        bail!("export directory must be inside your home folder");
    }

    // Refuse dot-directories: `~/.ssh/authorized_keys.md` is still a config file
    // an attacker would love to reach, and no user exports into one by accident.
    for component in parent.components() {
        let name = component.as_os_str().to_string_lossy();
        if name.starts_with('.') && name != "." && name != ".." {
            bail!("export directory must not be a hidden or config directory");
        }
    }

    let target = parent.join(file_name);
    // A pre-existing symlink or hardlink at the destination would redirect the
    // write; refuse rather than follow.
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            bail!("refusing to write through a symlink");
        }
        if !meta.is_file() {
            bail!("export destination is not a regular file");
        }
    }
    Ok(target)
}

/// `readFile` through the engine's own path rules: attachments and the diff
/// viewer must not read what the engine would refuse. The engine owns the
/// ceiling (10 MB) and the refusal text; this is a thin pass-through.
#[tauri::command]
pub async fn read_file(
    session_id: String,
    path: String,
    offset: Option<u64>,
    limit: Option<u64>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let child = host
        .child(&session_id)
        .await
        .ok_or_else(|| format!("no live engine for session {session_id}"))?;
    let reply = child
        .request(
            "readFile",
            json!({"path": path, "offset": offset, "limit": limit}),
            Duration::from_secs(30),
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(reply.get("response").cloned().unwrap_or(reply))
}

// ---- settings console (S14), task/MCP panel (S10), resume & fork picker (S09) ----

#[tauri::command]
pub async fn list_settings(project_id: String, host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let scope = Scope::read(project_id);
    host.db
        .read(&scope, |c| {
            let mut st = c.prepare(
                "select key, value, source, file_path, updated_at
                   from settings where project_id = ?1 order by key asc, source asc",
            )?;
            let rows = st
                .query_map([scope.project_id().unwrap_or_default()], |r| {
                    Ok(json!({
                        "key": r.get::<_, String>(0)?,
                        "value": r.get::<_, String>(1)?,
                        "source": r.get::<_, String>(2)?,
                        "filePath": r.get::<_, Option<String>>(3)?,
                        "updatedAt": r.get::<_, String>(4)?,
                    }))
                })?
                .filter_map(|r| r.ok())
                .collect::<Vec<_>>();
            Ok(Value::Array(rows))
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_setting(
    project_id: String,
    key: String,
    value: String,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let scope = Scope::write_all(Scope::read(project_id));
    host.db
        .write(&scope, |tx| {
            tx.execute(
                "insert into settings (project_id, key, value, source, updated_at)
                 values (?1, ?2, ?3, 'project', strftime('%Y-%m-%dT%H:%M:%fZ','now'))
                 on conflict (project_id, key, source) do update set
                   value = excluded.value, updated_at = excluded.updated_at",
                rusqlite::params![scope.project_id().unwrap_or_default(), key, value],
            )?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_memory(project_id: String, host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let scope = Scope::read(project_id.clone());
    let path = host
        .db
        .read(&scope, |c| {
            Ok(c.query_row("select path from projects where id = ?1", [&project_id], |r| r.get::<_, String>(0)).ok())
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    if let Some(path) = path {
        let mut dir = std::path::PathBuf::from(path);
        loop {
            for name in ["CLAUDE.md", "KIRI.md", "AGENTS.md"] {
                let p = dir.join(name);
                if p.is_file() {
                    out.push(json!({"path": p.to_string_lossy(), "scope": "project"}));
                }
            }
            if !dir.pop() { break; }
        }
    }
    if let Some(home) = dirs::home_dir() {
        for p in [home.join(".kiri").join("CLAUDE.md"), home.join("CLAUDE.md")] {
            if p.is_file() {
                out.push(json!({"path": p.to_string_lossy(), "scope": "user"}));
            }
        }
    }
    Ok(Value::Array(out))
}

/// The API key never crosses the IPC boundary in either direction. `has_key`
/// is the only question the renderer may ask, and setting one is write-only.
#[tauri::command]
pub async fn vault_status(host: State<'_, Arc<Host>>) -> Result<Value, String> {
    Ok(json!({
        "present": host.vault.is_present("anthropic"),
        "backend": host.vault.backend(),
        "available": host.vault.is_available(),
        "hasEnvKey": std::env::var("ANTHROPIC_API_KEY").map(|s| !s.trim().is_empty()).unwrap_or(false),
    }))
}

#[tauri::command]
pub async fn vault_set_key(
    key: String,
    provider_id: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let pid = provider_id.unwrap_or_else(|| "anthropic".to_string());
    host.vault.set(&pid, &key)?;
    Ok(json!({"present": host.vault.is_present(&pid), "provider_id": pid}))
}

#[tauri::command]
pub async fn vault_clear(
    provider_id: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let pid = provider_id.unwrap_or_else(|| "anthropic".to_string());
    host.vault.clear(&pid)?;
    Ok(json!({"present": false, "provider_id": pid}))
}

// ---- providers (S14) ----
//
// The renderer owns the form and the validation messages; the host owns the
// table and the keychain. Every response carries `key_present` and never a key.

/// One row as the renderer sees it, with its keychain presence resolved.
fn provider_json(host: &Host, p: &crate::db::providers::Provider) -> Value {
    p.to_json(host.vault.is_present(&p.id))
}

#[tauri::command]
pub async fn list_providers(host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let scope = Scope::root();
    let rows = host
        .db
        .read(&scope, |c| Ok(crate::db::providers::list(c)?))
        .map_err(|e| e.to_string())?;
    // Seed on read rather than at migration time: a row the user deleted must
    // stay deleted, and `seed_builtin` only ever inserts what is missing.
    let _ = host
        .db
        .write(&scope, |tx| Ok(crate::db::providers::seed_builtin(tx)?));
    let rows = if rows.is_empty() {
        host.db
            .read(&scope, |c| Ok(crate::db::providers::list(c)?))
            .map_err(|e| e.to_string())?
    } else {
        rows
    };
    let ids: Vec<String> = rows.iter().map(|p| p.id.clone()).collect();
    host.vault.probe(&ids);
    let out: Vec<Value> = rows.iter().map(|p| provider_json(&host, p)).collect();
    Ok(json!({
        "providers": out,
        "active": host.db
            .read(&scope, |c| Ok(crate::db::providers::active(c)?.map(|p| p.id)))
            .map_err(|e| e.to_string())?,
    }))
}

/// Insert or update a provider, and optionally its key.
///
/// The key is optional and separate on purpose: editing a base URL must not
/// require re-typing a credential, and an empty key means "keep what is stored",
/// not "erase it". Erasing is `delete_provider` or an explicit empty save on a
/// brand-new provider.
#[tauri::command]
pub async fn save_provider(
    provider: Value,
    api_key: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::root();
    let id = provider
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if id.is_empty() {
        return Err("provider id is required".into());
    }
    let p = crate::db::providers::Provider {
        id: id.clone(),
        name: provider
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        kind: provider
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("anthropic")
            .to_string(),
        base_url: provider
            .get("base_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        default_model: provider
            .get("default_model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        models: provider
            .get("models")
            .cloned()
            .filter(Value::is_array)
            .unwrap_or_else(|| json!([])),
        is_builtin: provider
            .get("is_builtin")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    host.db
        .write(&scope, |tx| Ok(crate::db::providers::upsert(tx, &p)?))
        .map_err(|e| e.to_string())?;

    if let Some(key) = api_key {
        if !key.trim().is_empty() {
            host.vault.set(&id, &key)?;
        }
    }
    let saved = host
        .db
        .read(&scope, |c| Ok(crate::db::providers::get(c, &id)?))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "provider vanished after save".to_string())?;
    Ok(provider_json(&host, &saved))
}

/// Remove a provider and its key. Refuses the last one: an install with no
/// provider cannot start a session and has no UI path back to a working state.
#[tauri::command]
pub async fn delete_provider(
    provider_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::root();
    let count = host
        .db
        .read(&scope, |c| Ok(crate::db::providers::count(c)?))
        .map_err(|e| e.to_string())?;
    if count <= 1 {
        return Err("the last provider cannot be deleted".into());
    }
    host.db
        .write(&scope, |tx| Ok(crate::db::providers::delete(tx, &provider_id)?))
        .map_err(|e| e.to_string())?;
    // Drop the credential with the row. A key left behind is a secret with no
    // owner that nothing will ever clean up.
    let _ = host.vault.clear(&provider_id);
    // If that was the active provider, point at a survivor.
    let active = host
        .db
        .read(&scope, |c| Ok(crate::db::providers::active(c)?))
        .map_err(|e| e.to_string())?;
    if let Some(p) = &active {
        let _ = host
            .db
            .write(&scope, |tx| Ok(crate::db::providers::set_active(tx, &p.id)?));
    }
    Ok(json!({"deleted": provider_id, "active": active.map(|p| p.id)}))
}

#[tauri::command]
pub async fn set_active_provider(
    provider_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::root();
    host.db
        .write(&scope, |tx| Ok(crate::db::providers::set_active(tx, &provider_id)?))
        .map_err(|e| e.to_string())?;
    Ok(json!({"active": provider_id}))
}

#[tauri::command]
pub async fn get_active_provider(host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let scope = Scope::root();
    let p = host
        .db
        .read(&scope, |c| Ok(crate::db::providers::active(c)?))
        .map_err(|e| e.to_string())?;
    Ok(match p {
        Some(p) => provider_json(&host, &p),
        None => Value::Null,
    })
}

/// Ask the provider whether the configured key works.
///
/// One cheap request, no streaming, and the response body is clipped before it
/// can reach the renderer: a provider's 401 body sometimes echoes part of the
/// key back, and that must not land in a UI log.
#[tauri::command]
pub async fn test_provider(
    provider_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::root();
    let p = host
        .db
        .read(&scope, |c| Ok(crate::db::providers::get(c, &provider_id)?))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no such provider: {provider_id}"))?;
    let Some(key) = host.vault.get(&provider_id) else {
        return Ok(json!({
            "ok": false,
            "status": Value::Null,
            "message": "no API key stored for this provider",
        }));
    };
    let model = if p.default_model.trim().is_empty() {
        p.models
            .get(0)
            .and_then(|m| m.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    } else {
        p.default_model.clone()
    };
    Ok(crate::engine::probe::probe(&p, &key, &model).await)
}

/// The model ids this provider advertises.
///
/// Read from the provider's own `/models` endpoint when it has one, falling back
/// to the ids the user typed. A gateway that does not implement `/models` is
/// normal, not an error.
#[tauri::command]
pub async fn list_models(
    provider_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::root();
    let p = host
        .db
        .read(&scope, |c| Ok(crate::db::providers::get(c, &provider_id)?))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no such provider: {provider_id}"))?;
    let key = host.vault.get(&provider_id);
    let live = crate::engine::probe::list_models(&p, key.as_deref()).await;
    Ok(json!({
        "configured": p.models,
        "live": live,
    }))
}

#[tauri::command]
pub async fn list_subagents(session_id: String, host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let scope = Scope::root();
    let rows = host
        .db
        .read(&scope, |c| Ok(crate::db::accounting::list_subagents(c, &session_id)?))
        .map_err(|e| e.to_string())?;
    Ok(Value::Array(rows))
}

#[tauri::command]
pub async fn cost_rollup(
    project_id: String,
    since: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id);
    host.db
        .read(&scope, |c| {
            Ok(crate::db::accounting::cost_rollup(
                c,
                scope.project_id().unwrap_or_default(),
                since.as_deref(),
            )?)
        })
        .map_err(|e| e.to_string())
}

/// Resume / fork picker data: every transcript the engine has on disk for this
/// project, whether or not the index has a session row yet. The transcript is
/// the source of truth, so a file the index never saw is still resumable.
#[tauri::command]
pub async fn list_transcripts(project_id: String, host: State<'_, Arc<Host>>) -> Result<Value, String> {
    let scope = Scope::read(project_id);
    let project_path: Option<String> = host
        .db
        .read(&scope, |c| {
            Ok(c.query_row(
                "select path from projects where id = ?1",
                [scope.project_id().unwrap_or_default()],
                |r| r.get::<_, String>(0),
            )
            .ok())
        })
        .map_err(|e| e.to_string())?;
    let Some(path) = project_path else {
        return Ok(Value::Array(Vec::new()));
    };
    Ok(Value::Array(crate::engine::ingester::list_transcripts(std::path::Path::new(&path))))
}

/// Checkpoint rows belong to a session, and a session belongs to a project.
/// Looking them up by session id alone let one project's window list and restore
/// another project's files — the id is a filename component, not a secret.
fn assert_session_in_scope(
    conn: &rusqlite::Connection,
    scope: &Scope,
    session_id: &str,
) -> anyhow::Result<()> {
    let project = scope.project_id().unwrap_or("");
    let n: i64 = conn.query_row(
        "select count(*) from sessions where id = ?1 and project_id = ?2",
        rusqlite::params![session_id, project],
        |r| r.get(0),
    )?;
    if n == 0 {
        return Err(crate::db::ScopeError::OutOfScope(session_id.to_string()).into());
    }
    Ok(())
}

#[tauri::command]
pub async fn list_checkpoints(
    project_id: String,
    session_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id);
    host.db
        .read(&scope, |c| {
            assert_session_in_scope(c, &scope, &session_id)?;
            Ok(crate::db::checkpoints::list_checkpoints(c, &session_id)?)
        })
        .map(|rows| Value::Array(rows))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn checkpoint_diff(
    project_id: String,
    session_id: String,
    checkpoint_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id);
    host.db
        .read(&scope, |c| {
            assert_session_in_scope(c, &scope, &session_id)?;
            let row = c.query_row(
                "select c.path, c.existed_pre, b.body
                   from file_checkpoints c
                   left join file_blobs b on b.sha = c.blob_sha
                  where c.id = ?1 and c.session_id = ?2",
                rusqlite::params![checkpoint_id, session_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            ).map_err(|e| anyhow::anyhow!(e.to_string()))?;
            let (path, existed_pre, old_text) = row;
            let new_text = std::fs::read_to_string(&path).ok();
            Ok(json!({
                "path": path,
                "existedPre": existed_pre,
                "oldText": old_text,
                "newText": new_text,
            }))
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn restore_checkpoint_file(
    project_id: String,
    session_id: String,
    checkpoint_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::write_all(Scope::read(project_id));
    host.db
        .write(&scope, |tx| {
            assert_session_in_scope(tx, &scope, &session_id)?;
            let (path, existed_pre, body) = tx.query_row(
                "select c.path, c.existed_pre, b.body
                   from file_checkpoints c
                   left join file_blobs b on b.sha = c.blob_sha
                  where c.id = ?1 and c.session_id = ?2",
                rusqlite::params![checkpoint_id, session_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0, r.get::<_, Option<String>>(2)?)),
            ).map_err(|e| anyhow::anyhow!(e.to_string()))?;
            if !existed_pre {
                let _ = std::fs::remove_file(&path);
                return Ok(json!({"path": path, "deleted": true}));
            }
            let Some(body) = body else {
                return Err(anyhow::anyhow!("binary checkpoint restore is not supported"));
            };
            std::fs::write(&path, body).map_err(|e| anyhow::anyhow!(e.to_string()))?;
            Ok(json!({"path": path, "deleted": false}))
        })
        .map_err(|e| e.to_string())
}

/// Undo every checkpoint a turn recorded, newest path first. `existed_pre`
/// false means the turn created the file, so restore deletes it. This is the
/// one write the host performs on the project tree outside the engine; it is
/// offered as an explicit, named action (S08), never silently.
#[tauri::command]
pub async fn restore_checkpoint(
    project_id: String,
    session_id: String,
    turn_id: i64,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::write_all(Scope::read(project_id));
    host.db
        .write(&scope, |tx| {
            assert_session_in_scope(tx, &scope, &session_id)?;
            let rows = crate::db::checkpoints::for_turn(tx, &session_id, turn_id)?;
            let mut written: Vec<String> = Vec::new();
            let mut deleted: Vec<String> = Vec::new();
            for (path, sha, existed_pre) in rows {
                if !existed_pre {
                    let _ = std::fs::remove_file(&path);
                    deleted.push(path);
                    continue;
                }
                let Some(sha) = sha else { continue };
                if let Some(body) = crate::db::checkpoints::body_for(tx, &sha)? {
                    if let Some(dir) = std::path::Path::new(&path).parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    std::fs::write(&path, body.as_bytes()).map_err(|e| anyhow::anyhow!(e))?;
                    written.push(path);
                }
            }
            Ok(json!({"written": written, "deleted": deleted}))
        })
        .map_err(|e| e.to_string())
}

/// Write an extension definition (`mcp`, `skill`, `agent`, or `tool`) into the
/// project's `.kiri/` directory and reinitialize any live session for that project.
#[tauri::command]
pub async fn save_extension(
    project_id: String,
    kind: String,
    payload: Value,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id.clone());
    let cwd = host
        .db
        .read(&scope, |c| {
            let path: String = c.query_row(
                "select path from projects where id = ?1",
                [&project_id],
                |r| r.get(0),
            )?;
            Ok(path)
        })
        .map_err(|e| e.to_string())?;
    let kiri_dir = std::path::Path::new(&cwd).join(".kiri");
    std::fs::create_dir_all(&kiri_dir).map_err(|e| e.to_string())?;

    let created_path = match kind.as_str() {
        "skill" => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "skill name is required".to_string())?;
            let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
            if safe.is_empty() {
                return Err("skill name must contain alphanumeric characters".into());
            }
            let desc = payload.get("description").and_then(Value::as_str).unwrap_or("");
            let body = payload.get("body").and_then(Value::as_str).unwrap_or("");
            let tools = payload.get("allowedTools").and_then(Value::as_str).unwrap_or("");
            let dir = kiri_dir.join("skills").join(&safe);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let p = dir.join("SKILL.md");
            let mut md = format!("---\nname: {safe}\ndescription: {desc}\n");
            if !tools.trim().is_empty() {
                md.push_str(&format!("allowed-tools: {}\n", tools.trim()));
            }
            md.push_str(&format!("---\n{body}\n"));
            std::fs::write(&p, md).map_err(|e| e.to_string())?;
            p
        }
        "agent" => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "agent name is required".to_string())?;
            let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
            if safe.is_empty() {
                return Err("agent name must contain alphanumeric characters".into());
            }
            let desc = payload.get("description").and_then(Value::as_str).unwrap_or("");
            let prompt = payload.get("prompt").and_then(Value::as_str).unwrap_or("");
            let tools = payload.get("tools").and_then(Value::as_str).unwrap_or("");
            let model = payload.get("model").and_then(Value::as_str).unwrap_or("");
            let dir = kiri_dir.join("agents");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let p = dir.join(format!("{safe}.md"));
            let mut md = format!("---\nname: {safe}\ndescription: {desc}\n");
            if !tools.trim().is_empty() {
                md.push_str(&format!("tools: {}\n", tools.trim()));
            }
            if !model.trim().is_empty() {
                md.push_str(&format!("model: {}\n", model.trim()));
            }
            md.push_str(&format!("---\n{prompt}\n"));
            std::fs::write(&p, md).map_err(|e| e.to_string())?;
            p
        }
        "tool" => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "tool name is required".to_string())?;
            let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
            if safe.is_empty() {
                return Err("tool name must contain alphanumeric characters".into());
            }
            let desc = payload.get("description").and_then(Value::as_str).unwrap_or("");
            let command = payload
                .get("command")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "tool command is required".to_string())?;
            let p = kiri_dir.join("tools.json");
            let mut list: Vec<Value> = std::fs::read_to_string(&p)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            list.retain(|item| item.get("name").and_then(Value::as_str) != Some(safe.as_str()));
            list.push(json!({
                "name": safe,
                "description": desc,
                "command": command,
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "arg": { "type": "string", "description": "Optional argument ({{arg}})" }
                    }
                }
            }));
            std::fs::write(&p, serde_json::to_string_pretty(&list).unwrap_or_default())
                .map_err(|e| e.to_string())?;
            p
        }
        "mcp" => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "mcp server name is required".to_string())?;
            let command = payload
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "mcp command is required".to_string())?;
            let args: Vec<String> = payload
                .get("args")
                .and_then(Value::as_str)
                .unwrap_or("")
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let p = kiri_dir.join("settings.local.json");
            let mut obj: serde_json::Map<String, Value> = std::fs::read_to_string(&p)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let mut servers = obj
                .get("mcpServers")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            servers.retain(|s| s.get("name").and_then(Value::as_str) != Some(name));
            servers.push(json!({
                "name": name,
                "type": "stdio",
                "command": command,
                "args": args,
            }));
            obj.insert("mcpServers".into(), Value::Array(servers));
            std::fs::write(&p, serde_json::to_string_pretty(&obj).unwrap_or_default())
                .map_err(|e| e.to_string())?;
            p
        }
        other => return Err(format!("unsupported extension kind: {other}")),
    };

    sync_rules_to_engine(&host, &project_id).await;
    Ok(json!({"ok": true, "path": created_path.to_string_lossy()}))
}

#[tauri::command]
pub async fn rename_session(
    project_id: String,
    session_id: String,
    title: String,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let scope = Scope::write_all(Scope::read(project_id));
    host.db
        .write(&scope, |tx| {
            history::rename_session(tx, &scope, &session_id, &title)?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn store_image_blob(
    data_base64: String,
    mime_type: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    use base64::Engine as _;
    let mut inferred_mime = mime_type.unwrap_or_else(|| "image/png".to_string());
    let payload = if let Some(rest) = data_base64.strip_prefix("data:") {
        if let Some((hdr, b64)) = rest.split_once(',') {
            if let Some(mt) = hdr.strip_suffix(";base64") {
                if !mt.is_empty() {
                    inferred_mime = mt.to_string();
                }
            }
            b64
        } else {
            data_base64.as_str()
        }
    } else {
        data_base64.as_str()
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|e| format!("invalid image base64: {e}"))?;
    const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!("image exceeds {MAX_IMAGE_BYTES} byte limit"));
    }
    let len = bytes.len();
    let sha = host
        .db
        .write(&Scope::root(), |tx| {
            crate::db::checkpoints::put_image_blob(tx, &bytes)
        })
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "sha256": sha,
        "mimeType": inferred_mime,
        "bytes": len,
    }))
}

#[tauri::command]
pub async fn git_diff_scope(
    project_id: String,
    scope_kind: String,
    cwd: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let project_path: Option<String> = host
        .db
        .read(&Scope::read(project_id.clone()), |c| {
            Ok(c.query_row("select path from projects where id = ?1", [&project_id], |r| r.get(0)).ok())
        })
        .map_err(|e| e.to_string())?;
    let Some(project_root) = project_path else {
        return Err(format!("project {project_id} not found"));
    };
    let root = cwd
        .filter(|c| !c.trim().is_empty() && std::path::Path::new(c).is_dir())
        .unwrap_or(project_root);

    let check = safe_git_cmd()
        .args(["-C", &root, "rev-parse", "--is-inside-work-tree"])
        .output();
    let is_git = check
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false);
    if !is_git {
        return Ok(json!({
            "isGitRepo": false,
            "scope": scope_kind,
            "diff": "",
            "files": [],
        }));
    }

    let (diff_text, numstat_text) = match scope_kind.as_str() {
        "committed" => {
            let d = safe_git_cmd()
                .args(["-C", &root, "show", "HEAD", "--format="])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            let s = safe_git_cmd()
                .args(["-C", &root, "show", "HEAD", "--format=", "--numstat"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            (d, s)
        }
        "branch" => {
            let mut base_ref = None;
            for candidate in ["origin/main", "main", "origin/master", "master"] {
                let mb = safe_git_cmd()
                    .args(["-C", &root, "merge-base", candidate, "HEAD"])
                    .output();
                if let Ok(out) = mb {
                    if out.status.success() {
                        let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        if !sha.is_empty() {
                            base_ref = Some(sha);
                            break;
                        }
                    }
                }
            }
            if let Some(base) = base_ref {
                let range = format!("{base}..HEAD");
                let d = safe_git_cmd()
                    .args(["-C", &root, "diff", &range])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                    .unwrap_or_default();
                let s = safe_git_cmd()
                    .args(["-C", &root, "diff", "--numstat", &range])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                    .unwrap_or_default();
                (d, s)
            } else {
                (String::new(), String::new())
            }
        }
        _ => {
            // "working": capture tracked + untracked via a temporary GIT_INDEX_FILE without modifying .git/index.
            let temp_idx = TempFileGuard(
                std::env::temp_dir()
                    .join(format!("kiri-diff-idx-{}", uuid::Uuid::new_v4().simple())),
            );
            let real_idx = std::path::Path::new(&root).join(".git").join("index");
            if real_idx.exists() {
                let _ = std::fs::copy(&real_idx, &temp_idx.0);
            }
            let _ = safe_git_cmd()
                .env("GIT_INDEX_FILE", &temp_idx.0)
                .args(["-C", &root, "add", "-A"])
                .output();
            let has_head = safe_git_cmd()
                .args(["-C", &root, "rev-parse", "--verify", "HEAD"])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            let diff_args: Vec<&str> = if has_head {
                vec!["-C", &root, "diff", "--cached", "HEAD"]
            } else {
                vec!["-C", &root, "diff", "--cached"]
            };
            let stat_args: Vec<&str> = if has_head {
                vec!["-C", &root, "diff", "--cached", "--numstat", "HEAD"]
            } else {
                vec!["-C", &root, "diff", "--cached", "--numstat"]
            };
            let d = safe_git_cmd()
                .env("GIT_INDEX_FILE", &temp_idx.0)
                .args(&diff_args)
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            let s = safe_git_cmd()
                .env("GIT_INDEX_FILE", &temp_idx.0)
                .args(&stat_args)
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            (d, s)
        }
    };

    let files: Vec<Value> = numstat_text
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let add = parts.next()?.parse::<i64>().unwrap_or(0);
            let del = parts.next()?.parse::<i64>().unwrap_or(0);
            let path = parts.next()?.trim();
            if path.is_empty() {
                return None;
            }
            Some(json!({
                "path": path,
                "additions": add,
                "deletions": del,
            }))
        })
        .collect();

    Ok(json!({
        "isGitRepo": true,
        "scope": scope_kind,
        "diff": diff_text,
        "files": files,
    }))
}

#[tauri::command]
pub async fn list_cron_jobs(
    project_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id.clone());
    let rows = host
        .db
        .read(&scope, |c| crate::db::background::list_crons(c, &project_id))
        .map_err(|e| e.to_string())?;
    Ok(Value::Array(rows))
}

#[tauri::command]
pub async fn create_cron_job(
    project_id: String,
    cron: String,
    prompt: String,
    session_id: Option<String>,
    recurring: Option<bool>,
    use_worktree: Option<bool>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let cron_trimmed = cron.trim();
    if cron_trimmed.is_empty() || prompt.trim().is_empty() {
        return Err("cron schedule and prompt are required".into());
    }
    let scope = Scope::write_all(Scope::read(project_id.clone()));
    let id = host
        .db
        .write(&scope, |tx| {
            let resolved_sid = if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
                sid
            } else {
                let existing: Option<String> = tx
                    .query_row(
                        "select id from sessions where project_id = ?1 order by updated_at desc limit 1",
                        [&project_id],
                        |r| r.get(0),
                    )
                    .ok();
                if let Some(s) = existing {
                    s
                } else {
                    let sys_sid = format!("cron-seed-{}", uuid::Uuid::new_v4().simple());
                    let path: String = tx
                        .query_row("select path from projects where id = ?1", [&project_id], |r| r.get(0))
                        .unwrap_or_else(|_| ".".to_string());
                    let tp = crate::db::projects_dir()
                        .join(crate::engine::ingester::slug(std::path::Path::new(&path)))
                        .join(format!("{sys_sid}.jsonl"));
                    history::upsert_session(
                        tx,
                        &project_id,
                        None,
                        &sys_sid,
                        Some("Cron Runner"),
                        "claude-opus-5-5",
                        None,
                        "default",
                        &tp.to_string_lossy(),
                        None,
                        None,
                    )?;
                    sys_sid
                }
            };
            crate::db::background::add_cron_for_project(
                tx,
                &project_id,
                &resolved_sid,
                cron_trimmed,
                prompt.trim(),
                recurring.unwrap_or(true),
                use_worktree.unwrap_or(false),
            )
        })
        .map_err(|e| e.to_string())?;
    Ok(json!({ "id": id }))
}

#[tauri::command]
pub async fn toggle_cron_job(
    id: String,
    enabled: bool,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    host.db
        .write(&Scope::root(), |tx| {
            crate::db::background::toggle_cron(tx, &id, enabled)
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_cron_job(
    id: String,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    host.db
        .write(&Scope::root(), |tx| {
            tx.execute("delete from cron_jobs where id = ?1", [&id])?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_v2_config(
    project_id: String,
    section: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let scope = Scope::read(project_id.clone());
    let raw: Option<String> = host
        .db
        .read(&scope, |c| {
            Ok(c.query_row(
                "select json from v2_project_configs where project_id = ?1 and section = ?2",
                rusqlite::params![project_id, section],
                |r| r.get(0),
            )
            .ok())
        })
        .map_err(|e| e.to_string())?;
    Ok(raw
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({})))
}

#[tauri::command]
pub async fn save_v2_config(
    project_id: String,
    section: String,
    config: Value,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let allowed = matches!(
        section.as_str(),
        "model_routing" | "auto_approve_matrix" | "sandbox_config" | "guardrails_config"
    );
    if !allowed {
        return Err(format!("invalid v2 config section: {section}"));
    }
    let json_str = serde_json::to_string(&config).map_err(|e| e.to_string())?;
    let scope = Scope::write_all(Scope::read(project_id.clone()));
    host.db
        .write(&scope, |tx| {
            tx.execute(
                "insert into v2_project_configs (project_id, section, json, updated_at)
                 values (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ','now'))
                 on conflict (project_id, section) do update set
                   json = excluded.json,
                   updated_at = excluded.updated_at",
                rusqlite::params![project_id, section, json_str],
            )?;
            Ok(())
        })
        .map_err(|e| e.to_string())?;

    // Sync non-secret configuration into `.kiri/settings.local.json` and reinitialize live engines.
    let project_path: Option<String> = host
        .db
        .read(&Scope::read(project_id.clone()), |c| {
            Ok(c.query_row("select path from projects where id = ?1", [&project_id], |r| r.get(0)).ok())
        })
        .ok()
        .flatten();
    if let Some(path) = project_path {
        let settings_path = std::path::Path::new(&path).join(".kiri").join("settings.local.json");
        let mut root: Value = std::fs::read_to_string(&settings_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}));
        let settings_key = match section.as_str() {
            "model_routing" => "modelRouting",
            "auto_approve_matrix" => "autoApproveMatrix",
            "sandbox_config" => "sandbox",
            "guardrails_config" => "guardrails",
            other => other,
        };
        if let Some(obj) = root.as_object_mut() {
            obj.insert(settings_key.into(), config);
            if let Some(parent) = settings_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
            }
            let rendered = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
            std::fs::write(&settings_path, rendered)
                .map_err(|e| format!("failed to write {}: {e}", settings_path.display()))?;
        }
        sync_rules_to_engine(&host, &project_id).await;
    }

    Ok(())
}

fn project_root_for(host: &Arc<Host>, project_id: &str) -> Result<String, String> {
    let path: Option<String> = host
        .db
        .read(&Scope::read(project_id.to_string()), |c| {
            Ok(c.query_row("select path from projects where id = ?1", [project_id], |r| r.get(0)).ok())
        })
        .map_err(|e| e.to_string())?;
    path.ok_or_else(|| format!("project {project_id} not found"))
}

#[tauri::command]
pub async fn search_workspace_symbols(
    project_id: String,
    query: String,
    cwd: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let base = project_root_for(&host, &project_id)?;
    let dir = cwd
        .filter(|s| !s.trim().is_empty() && std::path::Path::new(s).is_dir())
        .unwrap_or(base);
    let res = crate::indexer::search_workspace(std::path::Path::new(&dir), &query, 30);
    serde_json::to_value(res).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pty_spawn(
    app: AppHandle,
    project_id: String,
    cwd: Option<String>,
    rows: Option<u16>,
    cols: Option<u16>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let base = project_root_for(&host, &project_id)?;
    let dir = cwd
        .filter(|s| !s.trim().is_empty() && std::path::Path::new(s).is_dir())
        .unwrap_or(base);
    let pty_id = host
        .pty
        .spawn(app, std::path::Path::new(&dir), rows.unwrap_or(24), cols.unwrap_or(80))
        .map_err(|e| e.to_string())?;
    Ok(json!({ "ptyId": pty_id, "cwd": dir }))
}

#[tauri::command]
pub async fn pty_write(
    pty_id: String,
    data: String,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    host.pty.write(&pty_id, &data).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pty_resize(
    pty_id: String,
    rows: u16,
    cols: u16,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    host.pty.resize(&pty_id, rows, cols).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pty_kill(
    pty_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    host.pty.kill(&pty_id).map_err(|e| e.to_string())
}

fn parse_porcelain_worktrees(raw: &str, main_root: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let main_norm = std::path::Path::new(main_root)
        .canonicalize()
        .unwrap_or_else(|_| std::path::PathBuf::from(main_root));
    let mut path = String::new();
    let mut head = String::new();
    let mut branch = String::new();
    let mut bare = false;

    let push_entry = |out: &mut Vec<Value>, p: &str, h: &str, b: &str, is_bare: bool| {
        if p.is_empty() {
            return;
        }
        let p_norm = std::path::Path::new(p)
            .canonicalize()
            .unwrap_or_else(|_| std::path::PathBuf::from(p));
        out.push(json!({
            "path": p,
            "head": h,
            "branch": b.strip_prefix("refs/heads/").unwrap_or(b),
            "bare": is_bare,
            "isMain": p_norm == main_norm,
        }));
    };

    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            push_entry(&mut out, &path, &head, &branch, bare);
            path.clear();
            head.clear();
            branch.clear();
            bare = false;
            continue;
        }
        if let Some(v) = t.strip_prefix("worktree ") {
            path = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("HEAD ") {
            head = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("branch ") {
            branch = v.trim().to_string();
        } else if t == "bare" {
            bare = true;
        }
    }
    push_entry(&mut out, &path, &head, &branch, bare);
    out
}

#[tauri::command]
pub async fn list_worktrees(
    project_id: String,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let root = project_root_for(&host, &project_id)?;
    let out = safe_git_cmd()
        .args(["-C", &root, "worktree", "list", "--porcelain"])
        .output();
    match out {
        Ok(res) if res.status.success() => {
            let raw = String::from_utf8_lossy(&res.stdout);
            Ok(json!({
                "isGitRepo": true,
                "worktrees": parse_porcelain_worktrees(&raw, &root),
            }))
        }
        _ => Ok(json!({
            "isGitRepo": false,
            "worktrees": [],
        })),
    }
}

#[tauri::command]
pub async fn create_worktree(
    project_id: String,
    branch: String,
    base_ref: Option<String>,
    host: State<'_, Arc<Host>>,
) -> Result<Value, String> {
    let root = project_root_for(&host, &project_id)?;
    let b = branch.trim();
    if b.is_empty() || b.contains("..") || b.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("invalid branch name".into());
    }
    let safe_slug: String = b
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let wt_dir = crate::db::kiri_home().join("worktrees").join(format!(
        "{}-{}-{}",
        &project_id.chars().take(8).collect::<String>(),
        safe_slug,
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    ));
    if let Some(parent) = wt_dir.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let wt_str = wt_dir.to_string_lossy().to_string();
    let mut args = vec!["-C", &root, "worktree", "add", "-b", b, &wt_str];
    let base_owned = base_ref.unwrap_or_default();
    if !base_owned.trim().is_empty() {
        args.push(base_owned.trim());
    }
    let out = safe_git_cmd()
        .args(&args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(json!({
        "path": wt_str,
        "branch": b,
    }))
}

#[tauri::command]
pub async fn remove_worktree(
    project_id: String,
    path: String,
    force: Option<bool>,
    host: State<'_, Arc<Host>>,
) -> Result<(), String> {
    let root = project_root_for(&host, &project_id)?;
    let root_canon = std::path::Path::new(&root)
        .canonicalize()
        .unwrap_or_else(|_| std::path::PathBuf::from(&root));
    let target_canon = std::path::Path::new(&path)
        .canonicalize()
        .unwrap_or_else(|_| std::path::PathBuf::from(&path));
    if target_canon == root_canon {
        return Err("cannot remove the main repository worktree".into());
    }
    let mut args = vec!["-C", &root, "worktree", "remove"];
    if force.unwrap_or(false) {
        args.push("--force");
    }
    args.push(&path);
    let out = safe_git_cmd()
        .args(&args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}
