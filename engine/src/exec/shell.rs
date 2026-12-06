// Shell tools: Grep, Bash, BashOutput, TaskStop.
//
// Bash runs one process and buffers its output (a turn tool call is
// request/response, so it may not return until the process is done). With
// background=true it registers a task whose output is streamed into the GUI's
// task panel and which TaskStop can kill. Either way the task table is the only
// registry of running work; nothing here keeps an unreadable child alive.

use crate::exec::{arg_bool, arg_str, arg_u64, skip_dir};
use crate::runtime::{BgTask, Runtime};
use crate::tools::{clip_lines, ToolResult, MAX_SEARCH_RESULTS};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;

pub async fn grep(rt: &Arc<Runtime>, input: &Value) -> ToolResult {
    let Some(pattern) = arg_str(input, "pattern") else {
        return ToolResult::err("Grep: pattern is required");
    };
    let base = input
        .get("path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| rt.cwd());
    let mode = input
        .get("output_mode")
        .and_then(Value::as_str)
        .unwrap_or("files_with_matches");
    let case_insensitive = arg_bool(input, "-i").unwrap_or(false);
    let line_numbers = arg_bool(input, "-n").unwrap_or(false);
    let after = arg_u64(input, "-A").unwrap_or(0) as usize;
    let before = arg_u64(input, "-B").unwrap_or(0) as usize;

    let re = match regex::RegexBuilder::new(&pattern)
        .case_insensitive(case_insensitive)
        .build()
    {
        Ok(r) => r,
        Err(e) => return ToolResult::err(format!("Grep: bad regex: {e}")),
    };

    let mut matcher: Option<globset::GlobMatcher> = None;
    if let Some(g) = input.get("glob").and_then(Value::as_str) {
        let joined = if Path::new(g).is_absolute() {
            g.to_string()
        } else {
            base.join(g).to_string_lossy().to_string()
        };
        match globset::GlobBuilder::new(&joined)
            .literal_separator(false)
            .build()
        {
            Ok(gb) => matcher = Some(gb.compile_matcher()),
            Err(e) => return ToolResult::err(format!("Grep: bad glob: {e}")),
        }
    }

    let mut files_hit: Vec<String> = Vec::new();
    let mut content_lines: Vec<String> = Vec::new();
    let mut count_total = 0usize;

    'outer: for entry in walkdir::WalkDir::new(&base)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            !(e.file_type().is_dir() && skip_dir(&n))
        })
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let p = entry.path();
        if let Some(m) = &matcher {
            if !m.is_match(p) {
                continue;
            }
        }
        let Ok(text) = std::fs::read_to_string(p) else {
            continue;
        };
        if text.len() > 2 * 1024 * 1024 || text.contains('\u{0}') {
            continue;
        }
        let mut file_hit = false;
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !re.is_match(line) {
                continue;
            }
            file_hit = true;
            count_total += 1;
            if mode == "content" && content_lines.len() < MAX_SEARCH_RESULTS {
                let start = i.saturating_sub(before);
                let end = (i + after + 1).min(lines.len());
                for (j, l) in lines[start..end].iter().enumerate() {
                    let n = start + j + 1;
                    if line_numbers {
                        content_lines.push(format!("{}:{}:{}", p.display(), n, l));
                    } else {
                        content_lines.push(format!("{}:{}", p.display(), l));
                    }
                }
            }
        }
        if file_hit && mode != "count" {
            files_hit.push(p.to_string_lossy().to_string());
        }
        if content_lines.len() >= MAX_SEARCH_RESULTS || files_hit.len() >= MAX_SEARCH_RESULTS {
            break 'outer;
        }
    }

    match mode {
        "content" => {
            if content_lines.is_empty() {
                ToolResult::text("No matches.")
            } else {
                ToolResult::text(content_lines.join("\n"))
            }
        }
        "count" => ToolResult::text(format!("{count_total}")),
        _ => {
            if files_hit.is_empty() {
                ToolResult::text("No files found.")
            } else {
                ToolResult::text(files_hit.join("\n"))
            }
        }
    }
}

pub(crate) fn shell_command(shell: &str, command: &str) -> tokio::process::Command {
    if shell == "bash" {
        let mut c = tokio::process::Command::new("bash");
        c.arg("-lc").arg(command);
        c
    } else {
        let mut c = tokio::process::Command::new("powershell");
        c.arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-Command")
            .arg(command);
        c
    }
}

/// Is this variable name one a child process must never see?
///
/// The engine injects the provider key as `KIRI_PROVIDER_KEY` and the host also
/// sets `ANTHROPIC_API_KEY`. A Bash tool call runs with the user's full
/// privileges, so anything credential-shaped in its environment is one
/// `printenv` or `env` away from the transcript — and the transcript is what
/// gets sent back to the model on the next turn.
fn is_secret_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    const NEEDLES: &[&str] = &[
        "KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL", "APIKEY", "AUTH",
        "PRIVATE", "SESSION_COOKIE", "BEARER",
    ];
    if NEEDLES.iter().any(|needle| upper.contains(needle)) {
        return true;
    }
    // Vendor and product markers, independent of the variable's shape.
    upper.starts_with("ANTHROPIC")
        || upper.starts_with("OPENAI")
        || upper.starts_with("KIRI_PROVIDER")
        || upper.starts_with("KIRI_MODEL")
}

/// Variables a shell genuinely needs to work: paths, locale, terminal, Windows
/// system roots, and the few toolchain switches that are not secrets.
fn is_allowed_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    const EXACT: &[&str] = &[
        "PATH", "HOME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH", "SHELL", "TERM",
        "LANG", "LC_ALL", "TZ", "TMPDIR", "TEMP", "TMP", "PWD", "OLDPWD", "USER",
        "USERNAME", "LOGNAME", "SHLVL", "COLORTERM", "NO_COLOR", "CI",
        "SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "PROGRAMFILES",
        "PROGRAMFILES(X86)", "PROGRAMDATA", "PROGRAMW6432", "APPDATA",
        "LOCALAPPDATA", "COMMONPROGRAMFILES", "SYSTEMDRIVE", "ALLUSERSPROFILE",
        "PUBLIC", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE",
        "OS", "COMPUTERNAME", "PROCESSOR_IDENTIFIER",
        // Toolchain roots: needed to find a compiler, and not secrets.
        "CARGO_HOME", "RUSTUP_HOME", "JAVA_HOME", "GOROOT", "GOPATH",
        "NODE_PATH", "NVM_BIN", "NVM_DIR", "PNPM_HOME",
    ];
    if EXACT.contains(&upper.as_str()) {
        return true;
    }
    // Windows and POSIX path-like prefixes that carry no credential.
    upper.starts_with("LC_")
        || upper.starts_with("XDG_")
        || upper.starts_with("TERM")
}

/// Compute the child environment as an explicit allowlist.
///
/// Pure over its input so the policy is testable without mutating the test
/// process's own environment (which would race other tests).
///
/// `env_clear` at the call site is the part that matters. Filtering an
/// inherited environment leaves the door open every time a new credential
/// variable is invented; an allowlist fails closed.
fn safe_env_from_with_extra<I>(vars: I, extra_allowlist: &[String]) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    let mut out: Vec<(String, String)> = vars
        .into_iter()
        .filter(|(name, _)| {
            !is_secret_env(name)
                && (is_allowed_env(name)
                    || extra_allowlist
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(name)))
        })
        .collect();
    // Mark the child as running under kiri so a hook or script can branch on it.
    out.push(("KIRI".to_string(), "1".to_string()));
    out
}

fn safe_env_from<I>(vars: I) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    safe_env_from_with_extra(vars, &[])
}

/// Apply the allowlist to a command, clearing whatever it inherited first.
///
/// Public so hooks (which are user shell scripts too) reuse the same policy
/// rather than each spawning site re-deciding what a credential looks like.
pub(crate) fn apply_safe_env(cmd: &mut tokio::process::Command) {
    apply_safe_env_with_extra(cmd, &[]);
}

pub(crate) fn apply_safe_env_with_extra(
    cmd: &mut tokio::process::Command,
    extra_allowlist: &[String],
) {
    cmd.env_clear();
    for (name, value) in safe_env_from_with_extra(std::env::vars(), extra_allowlist) {
        cmd.env(name, value);
    }
}

pub(crate) fn apply_safe_env_std(cmd: &mut std::process::Command) {
    cmd.env_clear();
    for (name, value) in safe_env_from(std::env::vars()) {
        cmd.env(name, value);
    }
}

/// Resolve when the session (or this subagent's task) is cancelled, so a
/// foreground command can be killed promptly instead of running to timeout.
async fn wait_for_cancel(rt: &Arc<Runtime>) {
    loop {
        if rt.is_cancelled() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub async fn bash(rt: &Arc<Runtime>, input: &Value) -> ToolResult {
    let Some(command) = arg_str(input, "command") else {
        return ToolResult::err("Bash: command is required");
    };
    let timeout_ms = arg_u64(input, "timeout").unwrap_or(120_000).min(600_000);
    let background = arg_bool(input, "background").unwrap_or(false);
    let want_shell = input
        .get("shell")
        .and_then(Value::as_str)
        .unwrap_or(if cfg!(windows) { "powershell" } else { "bash" })
        .to_string();
    let cwd = rt.cwd();
    let sandbox_cfg = {
        let s = rt.settings();
        crate::exec::sandbox::SandboxConfig::from_settings(&s, &cwd)
    };
    let extra_env_allow: Vec<String> = rt
        .settings()
        .get("envAllowlist")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let use_sandbox = if sandbox_cfg.enabled {
        if let Some(hit) =
            crate::exec::sandbox::check_denied_paths(&command, &sandbox_cfg.denied_paths)
        {
            if !sandbox_cfg.is_excluded(&command) {
                return ToolResult::err(format!(
                    "Bash: sandbox blocked access to denied path `{hit}`"
                ));
            }
        }
        !sandbox_cfg.is_excluded(&command)
    } else {
        false
    };

    if background {
        return background_start(rt, &command, &cwd, &want_shell).await;
    }

    let backend = crate::exec::sandbox::detect_backend();
    if use_sandbox && !backend.is_available() {
        let msg = match &backend {
            crate::exec::sandbox::SandboxBackend::Unavailable(reason) => reason.clone(),
            _ => "sandbox unavailable".to_string(),
        };
        rt.system(
            "informational",
            json!({
                "level": if sandbox_cfg.fail_if_unavailable { "error" } else { "warning" },
                "message": format!("Bash sandbox unavailable: {msg}"),
            }),
        );
        if sandbox_cfg.fail_if_unavailable || !sandbox_cfg.allow_unsandboxed_fallback {
            return ToolResult::err(format!("Bash: sandbox unavailable: {msg}"));
        }
    } else if use_sandbox && !backend.has_full_fs_isolation() {
        rt.system(
            "informational",
            json!({
                "level": "info",
                "message": format!("Bash running with partial/advisory isolation ({}): kernel FS isolation unavailable on this OS", backend.name()),
            }),
        );
    }

    let mut cmd = if use_sandbox && backend.is_available() {
        crate::exec::sandbox::wrap_shell_command(&backend, &sandbox_cfg, &want_shell, &command)
    } else {
        shell_command(&want_shell, &command)
    };
    cmd.current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_safe_env_with_extra(&mut cmd, &extra_env_allow);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ToolResult::err(format!("Bash: spawn failed: {e}")),
    };
    let _job_guard = if use_sandbox {
        crate::exec::sandbox::attach_process_sandbox(&child)
    } else {
        None
    };

    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let out_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout.take() {
            let _ = s.read_to_end(&mut buf).await;
        }
        buf
    });
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr.take() {
            let _ = s.read_to_end(&mut buf).await;
        }
        buf
    });

    let status = tokio::select! {
        st = child.wait() => match st {
            Ok(s) => s,
            Err(e) => return ToolResult::err(format!("Bash: {e}")),
        },
        _ = tokio::time::sleep(Duration::from_millis(timeout_ms)) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return ToolResult::err(format!(
                "Bash: command exceeded {} ms and was killed. Raise timeout, or use background=true.",
                timeout_ms
            ));
        }
        // The GUI's interrupt must stop the child, not wait out its timeout.
        _ = wait_for_cancel(rt) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return ToolResult::err("Bash: interrupted");
        }
    };

    let out = out_task.await.unwrap_or_default();
    let err = err_task.await.unwrap_or_default();
    let so = String::from_utf8_lossy(&out);
    let se = String::from_utf8_lossy(&err);

    let mut body = String::new();
    if !so.trim().is_empty() {
        body.push_str(&so);
    }
    if !se.trim().is_empty() {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&se);
    }
    if body.trim().is_empty() {
        body.push_str("(no output)");
    }
    let code = status.code().unwrap_or(-1);
    if code != 0 {
        return ToolResult {
            content: vec![json!({
                "type": "text",
                "text": format!("{}\n\n[exit code {}]", clip_lines(&body, 2000), code)
            })],
            is_error: true,
        };
    }
    ToolResult::text(clip_lines(&body, 2000))
}

async fn background_start(
    rt: &Arc<Runtime>,
    command: &str,
    cwd: &Path,
    shell: &str,
) -> ToolResult {
    let id = format!("bash-{}", uuid::Uuid::new_v4().simple());
    let mut cmd = shell_command(shell, command);
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_safe_env(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ToolResult::err(format!("Bash: spawn failed: {e}")),
    };

    let status_cell = Arc::new(Mutex::new("running".to_string()));
    let output_cell = Arc::new(Mutex::new(String::new()));
    let stop_cell = Arc::new(AtomicBool::new(false));

    rt.add_task(BgTask {
        id: id.clone(),
        kind: "bash".into(),
        subject: command.lines().next().unwrap_or(command).to_string(),
        status: status_cell.clone(),
        output: output_cell.clone(),
        stop: stop_cell.clone(),
        started_at: chrono::Utc::now(),
    });

    let rt2 = rt.clone();
    let id2 = id.clone();
    let status2 = status_cell.clone();
    let stop2 = stop_cell.clone();

    tokio::spawn(async move {
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        let mut out_done = stdout.is_none();
        let mut err_done = stderr.is_none();
        let mut exited: Option<std::process::ExitStatus> = None;
        let mut exit_at: Option<std::time::Instant> = None;

        loop {
            if stop2.load(Ordering::SeqCst) && exited.is_none() {
                let _ = child.start_kill();
            }
            let mut progressed = false;
            // Chunked `read` is cancellation-safe: a timeout cannot lose a
            // partial line the way a cancelled `read_line` did. The task
            // table owns the output cell; this is the single append.
            if !out_done {
                if let Some(r) = stdout.as_mut() {
                    let mut buf = [0u8; 4096];
                    match tokio::time::timeout(Duration::from_millis(50), r.read(&mut buf)).await {
                        Ok(Ok(0)) => out_done = true,
                        Ok(Ok(n)) => {
                            progressed = true;
                            rt2.append_task_output(&id2, &String::from_utf8_lossy(&buf[..n]));
                        }
                        Ok(Err(_)) => out_done = true,
                        Err(_) => {}
                    }
                }
            }
            if !err_done {
                if let Some(r) = stderr.as_mut() {
                    let mut buf = [0u8; 4096];
                    match tokio::time::timeout(Duration::from_millis(50), r.read(&mut buf)).await {
                        Ok(Ok(0)) => err_done = true,
                        Ok(Ok(n)) => {
                            progressed = true;
                            rt2.append_task_output(&id2, &String::from_utf8_lossy(&buf[..n]));
                        }
                        Ok(Err(_)) => err_done = true,
                        Err(_) => {}
                    }
                }
            }
            if exited.is_none() {
                match child.try_wait() {
                    Ok(Some(st)) => {
                        exited = Some(st);
                        exit_at = Some(std::time::Instant::now());
                    }
                    Ok(None) => {}
                    Err(_) => {
                        if let Ok(mut g) = status2.lock() {
                            *g = "failed".to_string();
                        }
                        break;
                    }
                }
            }
            if stop2.load(Ordering::SeqCst) && exited.is_some() {
                if let Ok(mut g) = status2.lock() {
                    *g = "stopped".to_string();
                }
                break;
            }
            if let Some(st) = exited {
                // The child is gone; drain what it left in the pipes before
                // closing the task (bounded, so a grandchild holding the pipe
                // cannot pin this loop forever).
                let drained = out_done && err_done;
                let grace_over = exit_at
                    .map(|t| t.elapsed() > Duration::from_secs(2))
                    .unwrap_or(true);
                if drained || grace_over {
                    let s = if st.success() { "completed" } else { "failed" };
                    if let Ok(mut g) = status2.lock() {
                        *g = s.to_string();
                    }
                    break;
                }
            }
            if !progressed {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    });

    ToolResult::blocks(vec![
        json!({"type": "text", "text": "started_in_background"}),
        json!({"type": "text", "text": id}),
    ])
}

pub async fn bash_output(rt: &Arc<Runtime>, input: &Value) -> ToolResult {
    let Some(id) = arg_str(input, "shell_id") else {
        return ToolResult::err("BashOutput: shell_id is required (Bash returned it)");
    };
    let filter = input.get("pattern").and_then(Value::as_str);
    let (text, status) = {
        let Ok(m) = rt.tasks.lock() else {
            return ToolResult::err("BashOutput: task table unavailable");
        };
        let Some(t) = m.get(id.as_str()) else {
            return ToolResult::err(format!("BashOutput: no such task: {id}"));
        };
        (
            t.output.lock().map(|g| g.clone()).unwrap_or_default(),
            t.status(),
        )
    };
    let mut out = text;
    if let Some(pat) = filter {
        match regex::Regex::new(pat) {
            Ok(re) => {
                out = out
                    .lines()
                    .filter(|l| re.is_match(l))
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            Err(e) => return ToolResult::err(format!("BashOutput: bad pattern: {e}")),
        }
    }
    ToolResult::text(format!("status: {status}\n\n{out}"))
}

pub async fn task_stop(rt: &Arc<Runtime>, input: &Value) -> ToolResult {
    let Some(id) = arg_str(input, "task_id") else {
        return ToolResult::err("TaskStop: task_id is required");
    };
    if rt.stop_task(&id) {
        ToolResult::text(format!("stopping {id}"))
    } else {
        ToolResult::err(format!("TaskStop: no such task: {id}"))
    }
}

pub async fn run(rt: &Arc<Runtime>, name: &str, input: &Value) -> ToolResult {
    match name {
        "Grep" => grep(rt, input).await,
        "Bash" => bash(rt, input).await,
        "BashOutput" => bash_output(rt, input).await,
        "TaskStop" => task_stop(rt, input).await,
        other => ToolResult::err(format!("unknown_tool: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleep_command(secs: u32) -> String {
        if cfg!(windows) {
            format!("Start-Sleep -Seconds {secs}")
        } else {
            format!("sleep {secs}")
        }
    }

    fn echo_command(marker: &str) -> String {
        if cfg!(windows) {
            format!("Write-Output {marker}")
        } else {
            format!("echo {marker}")
        }
    }

    /// The engine's own credential must not be reachable from a Bash child.
    ///
    /// The highest-severity finding in the audit was that `Bash` children
    /// inherited `ANTHROPIC_API_KEY`, so an allowed `printenv` could paste the
    /// provider key into the transcript — and from there into the next model
    /// request. This pins the allowlist policy directly.
    #[test]
    fn bash_child_environment_excludes_credentials() {
        const MARKER: &str = "KIRI_TEST_SECRET_MARKER_9f3a";
        let vars = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("HOME".to_string(), "/home/u".to_string()),
            ("ANTHROPIC_API_KEY".to_string(), MARKER.to_string()),
            ("KIRI_PROVIDER_KEY".to_string(), MARKER.to_string()),
            ("OPENAI_API_KEY".to_string(), MARKER.to_string()),
            ("SOME_RANDOM_TOKEN".to_string(), MARKER.to_string()),
            ("DB_PASSWORD".to_string(), MARKER.to_string()),
            ("GITHUB_SECRET".to_string(), MARKER.to_string()),
            ("AWS_CREDENTIALS".to_string(), MARKER.to_string()),
        ];
        let env = safe_env_from(vars);

        for (name, value) in &env {
            assert!(
                value != MARKER,
                "{name} leaked the credential marker into a Bash child"
            );
        }
        let names: Vec<&str> = env.iter().map(|(n, _)| n.as_str()).collect();
        for forbidden in [
            "ANTHROPIC_API_KEY",
            "KIRI_PROVIDER_KEY",
            "OPENAI_API_KEY",
            "SOME_RANDOM_TOKEN",
            "DB_PASSWORD",
            "GITHUB_SECRET",
            "AWS_CREDENTIALS",
        ] {
            assert!(
                !names.contains(&forbidden),
                "{forbidden} must not be set on a Bash child"
            );
        }
        // The allowlist must not be so aggressive that the shell loses PATH.
        assert!(names.contains(&"PATH"), "PATH must survive the allowlist");
        assert!(names.contains(&"HOME"), "HOME must survive the allowlist");
        assert!(names.contains(&"KIRI"), "the KIRI marker must be set");
    }

    /// A plain non-secret variable is still filtered: the child gets a known
    /// set, not the parent's whole world.
    #[test]
    fn bash_child_environment_is_an_allowlist() {
        let vars = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("TOTALLY_BENIGN_VAR".to_string(), "x".to_string()),
            ("CARGO_HOME".to_string(), "/cargo".to_string()),
        ];
        let names: Vec<String> = safe_env_from(vars).into_iter().map(|(n, _)| n).collect();
        assert!(
            !names.iter().any(|n| n == "TOTALLY_BENIGN_VAR"),
            "unknown variables must not be inherited by default"
        );
        assert!(
            names.iter().any(|n| n == "CARGO_HOME"),
            "toolchain roots must pass so the shell can find compilers"
        );
    }

    /// The GUI's interrupt must kill the foreground child promptly instead of
    /// letting it run to its timeout.
    #[tokio::test]
    async fn foreground_bash_stops_on_interrupt() {
        let rt = crate::runtime::tests::test_runtime();
        let input = json!({"command": sleep_command(30), "timeout": 60000});
        let rt2 = rt.clone();
        let handle = tokio::spawn(async move { bash(&rt2, &input).await });
        tokio::time::sleep(Duration::from_millis(400)).await;
        rt.cancel();
        let out = tokio::time::timeout(Duration::from_secs(8), handle)
            .await
            .expect("interrupted Bash must return promptly, not run to timeout")
            .unwrap();
        assert!(out.is_error);
        let text = out.content[0]["text"].as_str().unwrap_or("");
        assert!(text.contains("interrupted"), "unexpected result: {text}");
    }

    /// Each output line is appended once (the task table owns the cell).
    #[tokio::test]
    async fn background_output_is_not_duplicated() {
        let rt = crate::runtime::tests::test_runtime();
        let res = bash(
            &rt,
            &json!({"command": echo_command("marker-xyz"), "background": true}),
        )
        .await;
        assert!(!res.is_error, "{:?}", res.content);
        let id = res.content[1]["text"].as_str().unwrap().to_string();

        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let st = rt.task_status(&id).unwrap_or_default();
            if st == "completed" || st == "failed" || std::time::Instant::now() > deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let out = rt
            .tasks
            .lock()
            .unwrap()
            .get(&id)
            .unwrap()
            .output
            .lock()
            .unwrap()
            .clone();
        assert_eq!(
            out.matches("marker-xyz").count(),
            1,
            "background output was duplicated: {out:?}"
        );
    }

    /// TaskStop's flag must actually kill a background shell.
    #[tokio::test]
    async fn task_stop_kills_background_shell() {
        let rt = crate::runtime::tests::test_runtime();
        let res = bash(
            &rt,
            &json!({"command": sleep_command(30), "background": true}),
        )
        .await;
        assert!(!res.is_error);
        let id = res.content[1]["text"].as_str().unwrap().to_string();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(rt.stop_task(&id));

        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut status = String::new();
        while std::time::Instant::now() < deadline {
            status = rt.task_status(&id).unwrap_or_default();
            if status == "stopped" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(status, "stopped", "TaskStop did not stop the background shell");
    }

    /// Executing a real shell env dump via `Bash` must never expose secret provider keys.
    #[tokio::test]
    async fn bash_env_dump_never_leaks_provider_keys() {
        const MARKER: &str = "KIRI_LIVE_BASH_SECRET_LEAK_GUARD_8812";
        std::env::set_var("KIRI_PROVIDER_KEY", MARKER);
        std::env::set_var("ANTHROPIC_API_KEY", MARKER);

        let rt = crate::runtime::tests::test_runtime();
        let dump_cmd = if cfg!(windows) {
            "Get-ChildItem Env: | ForEach-Object { \"$($_.Name)=$($_.Value)\" }"
        } else {
            "env"
        };
        let res = bash(&rt, &json!({"command": dump_cmd})).await;
        crate::secret::scrub_env_secrets();

        let text = res.content[0]["text"].as_str().unwrap_or("");
        assert!(!res.is_error, "env dump failed: {text}");
        assert!(
            !text.contains(MARKER),
            "Bash child leaked secret env var into output!"
        );
        assert!(std::env::var("KIRI_PROVIDER_KEY").is_err());
        assert!(std::env::var("ANTHROPIC_API_KEY").is_err());
    }
}
