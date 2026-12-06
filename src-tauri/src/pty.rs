// Embedded local PTY manager communicating strictly over Tauri IPC
// (`pty_spawn`, `pty_write`, `pty_resize`, `pty_kill` + `pty://output` / `pty://exit`).
// Zero HTTP, zero WebSockets, zero listening ports; child shells receive only
// a scrubbed environment (no API keys).

use anyhow::{anyhow, Result};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};

struct PtySession {
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

#[derive(Default)]
pub struct PtyManager {
    sessions: Mutex<HashMap<String, PtySession>>,
}

fn default_shell() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".to_string())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
    }
}

fn build_scrubbed_shell_cmd(shell: &str, cwd: &Path) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(shell);
    let lower = shell.to_ascii_lowercase();
    if lower.ends_with("powershell.exe") || lower.ends_with("pwsh.exe") || lower == "powershell" || lower == "pwsh" {
        cmd.args(["-NoLogo", "-NoProfile"]);
    }
    cmd.env_clear();
    for k in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "TEMP",
        "TMP",
        "LANG",
        "SYSTEMROOT",
        "COMSPEC",
        "PATHEXT",
        "WINDIR",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        if let Ok(v) = std::env::var(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("TERM", "xterm-256color");
    cmd.cwd(cwd);
    cmd
}

impl PtyManager {
    pub fn spawn_with_sink<F>(
        self: &Arc<Self>,
        cwd: &Path,
        rows: u16,
        cols: u16,
        shell_override: Option<&str>,
        mut on_output: F,
    ) -> Result<String>
    where
        F: FnMut(&str, Option<String>) + Send + 'static,
    {
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows: rows.max(4),
            cols: cols.max(20),
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let shell = shell_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                #[cfg(windows)]
                {
                    let _ = default_shell();
                    "powershell.exe".to_string()
                }
                #[cfg(not(windows))]
                {
                    default_shell()
                }
            });

        let cmd = build_scrubbed_shell_cmd(&shell, cwd);
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let writer = Arc::new(Mutex::new(pair.master.take_writer()?));

        let id = format!("pty-{}", uuid::Uuid::new_v4().simple());
        self.sessions.lock().unwrap().insert(
            id.clone(),
            PtySession {
                master: pair.master,
                writer: writer.clone(),
                child,
            },
        );

        let reader_id = id.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        on_output(&reader_id, None);
                        break;
                    }
                    Ok(n) => {
                        let text = String::from_utf8_lossy(&buf[..n]).to_string();
                        if text.contains("\x1b[6n") {
                            if let Ok(mut w) = writer.lock() {
                                let _ = w.write_all(b"\x1b[1;1R");
                                let _ = w.flush();
                            }
                        }
                        on_output(&reader_id, Some(text));
                    }
                }
            }
        });

        Ok(id)
    }

    pub fn spawn(
        self: &Arc<Self>,
        app: AppHandle,
        cwd: &Path,
        rows: u16,
        cols: u16,
    ) -> Result<String> {
        self.spawn_with_sink(cwd, rows, cols, None, move |pty_id, chunk| match chunk {
            Some(data) => {
                let _ = app.emit("pty://output", json!({ "ptyId": pty_id, "data": data }));
            }
            None => {
                let _ = app.emit("pty://exit", json!({ "ptyId": pty_id }));
            }
        })
    }

    pub fn write(&self, id: &str, data: &str) -> Result<()> {
        let writer = {
            let guard = self.sessions.lock().unwrap();
            let sess = guard
                .get(id)
                .ok_or_else(|| anyhow!("unknown pty session {id}"))?;
            sess.writer.clone()
        };
        let mut w = writer.lock().unwrap();
        w.write_all(data.as_bytes())?;
        w.flush()?;
        Ok(())
    }

    pub fn resize(&self, id: &str, rows: u16, cols: u16) -> Result<()> {
        let guard = self.sessions.lock().unwrap();
        let sess = guard
            .get(id)
            .ok_or_else(|| anyhow!("unknown pty session {id}"))?;
        sess.master.resize(PtySize {
            rows: rows.max(4),
            cols: cols.max(20),
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(())
    }

    pub fn kill(&self, id: &str) -> Result<()> {
        let removed = self.sessions.lock().unwrap().remove(id);
        if let Some(mut sess) = removed {
            let _ = sess.child.kill();
            let _ = sess.child.wait();
        }
        Ok(())
    }

    pub fn kill_all(&self) {
        let all: Vec<PtySession> = self
            .sessions
            .lock()
            .unwrap()
            .drain()
            .map(|(_, s)| s)
            .collect();
        for mut sess in all {
            let _ = sess.child.kill();
            let _ = sess.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn pty_spawn_write_scrubs_env_and_kills_cleanly() {
        std::env::set_var("KIRI_PROVIDER_KEY", "sk-secret-never-in-pty");
        let mgr = Arc::new(PtyManager::default());
        let (tx, rx) = mpsc::channel::<String>();

        let cwd = std::env::temp_dir();
        let pty_id = mgr
            .spawn_with_sink(&cwd, 24, 80, None, move |_id, chunk| {
                if let Some(text) = chunk {
                    let _ = tx.send(text);
                }
            })
            .expect("pty spawn");

        let probe_cmd = if cfg!(windows) {
            "Write-Output \"PTY_OK:$($env:KIRI_PROVIDER_KEY)\"\r\n"
        } else {
            "echo PTY_OK:$KIRI_PROVIDER_KEY\n"
        };
        mgr.write(&pty_id, probe_cmd).expect("pty write");
        mgr.resize(&pty_id, 30, 100).expect("pty resize");

        let mut collected = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        while std::time::Instant::now() < deadline {
            if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(250)) {
                collected.push_str(&chunk);
                if collected.contains("PTY_OK:") {
                    break;
                }
            }
        }
        assert!(
            collected.contains("PTY_OK:"),
            "expected PTY output echo, got: {collected:?}"
        );
        assert!(
            !collected.contains("sk-secret-never-in-pty"),
            "PTY child shell leaked KIRI_PROVIDER_KEY!"
        );

        mgr.kill(&pty_id).expect("pty kill");
        assert!(mgr.sessions.lock().unwrap().is_empty());
        std::env::remove_var("KIRI_PROVIDER_KEY");
    }
}
