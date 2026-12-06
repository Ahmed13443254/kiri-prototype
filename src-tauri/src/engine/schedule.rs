// The host's in-process jobs (architecture.md: no queue service, no cron daemon).
//
//   transcript.watch  fs events, 1 s debounce -- tail .jsonl into the index
//   session.reap      every 30 s  -- pid gone -> interrupted (or done)
//   checkpoint.gc     hourly      -- unused blobs older than 7 days, bounded
//   usage.rollup      hourly      -- cached per-hour totals
//   db.vacuum         weekly, idle only
//
// Each claim is a single-row write, not a table scan.
//
// There is deliberately no wakeup or cron timer here. The tables exist and the
// claim helpers exist, but nothing in the product can create a row: there is no
// command, no setting and no engine message that calls `add_wakeup` or
// `add_cron`. Two timers that woke every 15 and 30 seconds to scan tables that
// could never be non-empty were pure battery cost, so they were removed. Wiring
// a scheduler is a feature, not a timer: when it ships it re-adds the tick.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::Value;
use tokio::time::{interval, MissedTickBehavior};

use crate::db::{Scope, Db};
use crate::host::Host;

pub fn spawn_all(host: Arc<Host>) {
    spawn(host.clone(), "session.reap", Duration::from_secs(30), |h| session_reap(h));
    spawn(host.clone(), "idle.hibernate", Duration::from_secs(60), |h| idle_hibernate(h));
    spawn(host.clone(), "automation.tick", Duration::from_secs(30), |h| automation_tick(h));
    spawn(host.clone(), "checkpoint.gc", Duration::from_secs(3600), |h| checkpoint_gc(h));
    spawn(host.clone(), "usage.rollup", Duration::from_secs(3600), |h| usage_rollup(h));
    spawn(host, "db.vacuum", Duration::from_secs(7 * 24 * 3600), |h| db_vacuum(h));
}

fn spawn<F, Fut>(host: Arc<Host>, name: &'static str, every: Duration, job: F)
where
    F: Fn(Arc<Host>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<()>> + Send,
{
    let _ = name;
    tauri::async_runtime::spawn(async move {
        let mut ticker = interval(every);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        ticker.tick().await; // the first tick fires immediately; skip it
        loop {
            ticker.tick().await;
            let _ = job(host.clone()).await;
        }
    });
}

/// 30 s: a session whose pid is gone becomes `interrupted`, or `done` if a
/// result already arrived. Rows are never deleted.
async fn session_reap(host: Arc<Host>) -> Result<()> {
    let scope = Scope::root();

    // Read the live-pid set first, then drop the DB lock before mutating the
    // child table: a scheduler must never await while holding a transaction.
    let live: Vec<(String, i64)> = host.db.read(&scope, |conn| {
        let mut st = conn.prepare(
            "select id, pid from sessions where ended_at is null and pid is not null",
        )?;
        let rows: Vec<(String, i64)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    })?;

    let mut dead = Vec::new();
    for (id, pid) in live {
        if !process_alive(pid) {
            host.db.write(&scope, |tx| {
                tx.execute(
                    "update sessions set status = case
                        when exists (select 1 from turns t where t.session_id = sessions.id
                                     and t.status = 'done') then 'done'
                        else 'interrupted' end,
                       ended_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
                     where id = ?1 and ended_at is null",
                    [&id],
                )?;
                Ok(())
            })?;
            dead.push(id);
        }
    }

    if !dead.is_empty() {
        let mut children = host.children.lock().await;
        for id in dead {
            children.remove(&id);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn process_alive(pid: i64) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn process_alive(pid: i64) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// Hourly: drop unreferenced blobs older than 7 days, at most 2% of the DB
/// size per run so it cannot stall the app.
async fn checkpoint_gc(host: Arc<Host>) -> Result<()> {
    let scope = Scope::root();
    host.db.write(&scope , |tx| {
        let page: i64 = tx.query_row("pragma page_size", [], |r| r.get(0))?;
        let pages: i64 = tx.query_row("pragma page_count", [], |r| r.get(0))?;
        let bytes = page.saturating_mul(pages);
        // 2% of the DB, expressed in rows: a conservative row is 512 bytes.
        let cap = ((bytes / 512) as f64 * 0.02).max(1.0) as i64;
        crate::db::checkpoints::gc_blobs(tx, 7, cap)?;
        Ok(())
    })
}

/// Hourly: rewrite the cached per-hour totals the cost panel reads.
async fn usage_rollup(host: Arc<Host>) -> Result<()> {
    let scope = Scope::root();
    host.db.write(&scope, |tx| {
        tx.execute(
            "insert into usage_hourly (hour, micros, requests)
             select substr(created_at, 1, 13) || ':00:00Z' as hour,
                    coalesce(sum(cost_micros), 0),
                    count(*)
               from usage
              group by hour
             on conflict (hour) do update set
               micros = excluded.micros,
               requests = excluded.requests",
            [],
        )?;
        Ok(())
    })
}

/// Weekly, and only when nothing else is writing.
async fn db_vacuum(host: Arc<Host>) -> Result<()> {
    let children = host.children.lock().await;
    if !children.is_empty() {
        return Ok(());
    }
    drop(children);
    host.db.vacuum()?;
    Ok(())
}

pub fn _typecheck(_h: &Arc<Host>, _d: &Arc<Db>, _v: &Value, _r: Result<()>) {}

/// 60 s: gracefully hibernate live engine children that have been idle longer
/// than `host_settings["idle_hibernate_secs"]` (default 15 minutes / 900 s)
/// while no turn is actively running. Subsequent prompts transparently wake
/// the session via `ensure_live_child --resume`.
async fn idle_hibernate(host: Arc<Host>) -> Result<()> {
    let threshold_secs: u64 = host
        .db
        .read(&Scope::root(), |c| {
            Ok(c.query_row(
                "select value from host_settings where key = 'idle_hibernate_secs'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(900))
        })
        .unwrap_or(900)
        .max(30);

    let candidates: Vec<(String, Arc<crate::engine::child::EngineChild>)> = {
        let guard = host.children.lock().await;
        guard
            .iter()
            .filter(|(_, child)| child.idle_secs() >= threshold_secs)
            .map(|(id, child)| (id.clone(), child.clone()))
            .collect()
    };

    for (id, child) in candidates {
        let busy = host
            .db
            .read(&Scope::root(), |c| {
                Ok(c.query_row(
                    "select exists(select 1 from turns where session_id = ?1 and status = 'running')",
                    [&id],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0)
                    != 0)
            })
            .unwrap_or(false);
        if busy {
            continue;
        }
        let _ = child.shutdown().await;
        host.remove_child(&id).await;
        let _ = host.db.write(&Scope::root(), |tx| {
            tx.execute(
                "update sessions set status = 'idle', pid = null
                  where id = ?1 and ended_at is null",
                [&id],
            )?;
            Ok(())
        });
    }
    Ok(())
}

/// 30 s: local-only scheduler for `wakeups` and `cron_jobs` tables.
async fn automation_tick(host: Arc<Host>) -> Result<()> {
    // 1. Due wakeups target existing sessions.
    let wakeups = host
        .db
        .write(&Scope::root(), |tx| crate::db::background::claim_due_wakeups(tx, 5))
        .unwrap_or_default();
    for (_wid, sid, prompt) in wakeups {
        if prompt.trim().is_empty() {
            continue;
        }
        if let Ok(child) = crate::commands::ensure_live_child(&host, &sid, None).await {
            if child.send_user_prompt(&prompt).await.is_ok() {
                if let Ok(live) = host.live.lock() {
                    if let Some(l) = live.get(&sid) {
                        l.prompt_sent(&prompt, "default", "", "");
                    }
                }
            }
        }
    }

    // 2. Due cron jobs spawn headless local runs in the project (or isolated git worktree).
    let crons = host
        .db
        .read(&Scope::root(), |c| crate::db::background::claim_due_crons(c, 5))
        .unwrap_or_default();

    for job in crons {
        let id = job.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
        let seed_sid = job.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_string();
        let cron_expr = job.get("cron").and_then(Value::as_str).unwrap_or_default().to_string();
        let prompt = job.get("prompt").and_then(Value::as_str).unwrap_or_default().to_string();
        let recurring = job.get("recurring").and_then(Value::as_bool).unwrap_or(false);
        let use_worktree = job.get("useWorktree").and_then(Value::as_bool).unwrap_or(false);
        let project_id_opt = job.get("projectId").and_then(Value::as_str).map(str::to_string);

        if id.is_empty() || prompt.trim().is_empty() {
            continue;
        }

        let _ = host.db.write(&Scope::root(), |tx| {
            crate::db::background::advance_cron(tx, &id, &cron_expr, recurring)
        });

        let project_info: Option<(String, String)> = host
            .db
            .read(&Scope::root(), |c| {
                if let Some(pid) = &project_id_opt {
                    Ok(c.query_row(
                        "select id, path from projects where id = ?1",
                        [pid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .ok())
                } else {
                    Ok(c.query_row(
                        "select p.id, p.path from sessions s join projects p on p.id = s.project_id where s.id = ?1",
                        [&seed_sid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .ok())
                }
            })
            .ok()
            .flatten();

        let Some((project_id, project_path)) = project_info else {
            continue;
        };

        let mut workdir = project_path.clone();
        if use_worktree {
            let wt_dir = crate::db::kiri_home()
                .join("worktrees")
                .join(format!("{}-{}", id, uuid::Uuid::new_v4().simple()));
            let _ = std::fs::create_dir_all(wt_dir.parent().unwrap_or(std::path::Path::new(".")));
            let mut cmd = std::process::Command::new("git");
            for k in [
                "PATH", "HOME", "USERPROFILE", "TEMP", "TMP", "SYSTEMROOT", "COMSPEC", "PATHEXT",
            ] {
                if let Ok(v) = std::env::var(k) {
                    cmd.env(k, v);
                }
            }
            if let Ok(out) = cmd
                .args([
                    "-C",
                    &project_path,
                    "worktree",
                    "add",
                    "--detach",
                    &wt_dir.to_string_lossy(),
                ])
                .output()
            {
                if out.status.success() {
                    workdir = wt_dir.to_string_lossy().to_string();
                }
            }
        }

        let run_sid = format!("cron-run-{}", uuid::Uuid::new_v4().simple());
        let transcript = crate::db::projects_dir()
            .join(crate::engine::ingester::slug(std::path::Path::new(&workdir)))
            .join(format!("{run_sid}.jsonl"));
        let extra = vec![
            "--session-id".to_string(),
            run_sid.clone(),
            "--permission-mode".to_string(),
            "dontAsk".to_string(),
        ];

        if let Ok(child) = crate::commands::spawn_child_wired(
            &host,
            &run_sid,
            &project_id,
            &workdir,
            &transcript,
            &extra,
            None,
            None,
            "dontAsk",
        )
        .await
        {
            let pid = child.pid.map(|p| p as i64).unwrap_or(0);
            let _ = host.db.write(&Scope::root(), |tx| {
                crate::db::history::upsert_session(
                    tx,
                    &project_id,
                    None,
                    &run_sid,
                    Some(&format!("Cron: {}", cron_expr)),
                    "claude-opus-5-5",
                    None,
                    "dontAsk",
                    &transcript.to_string_lossy(),
                    Some(pid),
                    None,
                )
            });
            if child.send_user_prompt(&prompt).await.is_ok() {
                if let Ok(live) = host.live.lock() {
                    if let Some(l) = live.get(&run_sid) {
                        l.prompt_sent(&prompt, "dontAsk", "", "claude-opus-5-5");
                    }
                }
            }
        }
    }

    Ok(())
}
