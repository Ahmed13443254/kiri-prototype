// Auto-diagnostics after file mutations (`Write`, `Edit`, `MultiEdit`, `NotebookEdit`).
// Runs scrubbed-env (`apply_safe_env`) scoped checkers with a strict timeout
// (default 12s) and session interrupt cancellation, caps output to 25 items
// prioritizing touched files, appends a `<diagnostics>` summary to the tool
// result, and emits a `diagnostics` NDJSON event for the Problems drawer.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

use crate::runtime::Runtime;

pub const MAX_DIAGNOSTIC_ITEMS: usize = 25;
pub const DEFAULT_TIMEOUT_MS: u64 = 12_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticItem {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub severity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct DiagnosticsReport {
    pub checker: String,
    pub items: Vec<DiagnosticItem>,
    pub total_found: usize,
}

#[derive(Debug, Clone)]
pub enum CheckerKind {
    Cargo { manifest: PathBuf, workdir: PathBuf },
    TypeScript { workdir: PathBuf },
    Pyright { workdir: PathBuf },
    Custom { program: String, args: Vec<String>, workdir: PathBuf },
}

impl CheckerKind {
    pub fn label(&self) -> &str {
        match self {
            CheckerKind::Cargo { .. } => "cargo-check",
            CheckerKind::TypeScript { .. } => "tsc",
            CheckerKind::Pyright { .. } => "pyright",
            CheckerKind::Custom { program, .. } => program.as_str(),
        }
    }

    pub fn workdir(&self) -> &Path {
        match self {
            CheckerKind::Cargo { workdir, .. }
            | CheckerKind::TypeScript { workdir }
            | CheckerKind::Pyright { workdir }
            | CheckerKind::Custom { workdir, .. } => workdir.as_path(),
        }
    }
}

pub fn is_enabled(rt: &Runtime) -> bool {
    let s = rt.settings();
    s.get("autoDiagnostics")
        .and_then(|v| v.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

fn timeout_ms(rt: &Runtime) -> u64 {
    let s = rt.settings();
    s.get("autoDiagnostics")
        .and_then(|v| v.get("timeoutMs"))
        .and_then(Value::as_u64)
        .or_else(|| {
            s.get("autoDiagnostics")
                .and_then(|v| v.get("timeoutSecs"))
                .and_then(Value::as_u64)
                .map(|secs| secs.saturating_mul(1000))
        })
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(1_000, 60_000)
}

pub fn detect_checker(cwd: &Path, touched: &Path, custom_cmd: Option<&Value>) -> Option<CheckerKind> {
    if let Some(cfg) = custom_cmd {
        if let Some(prog) = cfg.get("program").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let args = cfg
                .get("args")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(|x| x.replace("{{file}}", &touched.to_string_lossy()))
                        .collect()
                })
                .unwrap_or_default();
            return Some(CheckerKind::Custom {
                program: prog.to_string(),
                args,
                workdir: cwd.to_path_buf(),
            });
        }
    }

    let ext = touched
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let mut dir = touched.parent().or(Some(cwd));
    while let Some(d) = dir {
        if matches!(ext.as_str(), "rs" | "toml") || ext.is_empty() {
            let manifest = d.join("Cargo.toml");
            if manifest.is_file() {
                return Some(CheckerKind::Cargo {
                    manifest,
                    workdir: d.to_path_buf(),
                });
            }
        }
        if matches!(ext.as_str(), "ts" | "tsx" | "js" | "jsx" | "mts" | "cts") {
            let ts = d.join("tsconfig.json");
            if ts.is_file() {
                return Some(CheckerKind::TypeScript {
                    workdir: d.to_path_buf(),
                });
            }
        }
        if ext == "py" {
            if d.join("pyrightconfig.json").is_file() || d.join("pyproject.toml").is_file() {
                return Some(CheckerKind::Pyright {
                    workdir: d.to_path_buf(),
                });
            }
        }
        if d == cwd {
            break;
        }
        dir = d.parent();
    }

    None
}

/// Run scoped diagnostics after a file-mutating tool completes. Returns `None`
/// if disabled, cancelled, or no applicable checker is found for `touched`.
pub async fn run_after_edit(rt: &Runtime, touched: &Path) -> Option<DiagnosticsReport> {
    if !is_enabled(rt) || rt.is_cancelled() {
        return None;
    }
    let cwd = rt.cwd();
    let custom_cfg = rt
        .settings()
        .get("autoDiagnostics")
        .and_then(|v| v.get("checker"))
        .cloned();
    let checker = detect_checker(&cwd, touched, custom_cfg.as_ref())?;
    let limit_ms = timeout_ms(rt);

    let mut cmd = build_command(&checker);
    crate::exec::shell::apply_safe_env(&mut cmd);
    cmd.current_dir(checker.workdir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd.spawn().ok()?;
    let output_fut = child.wait_with_output();
    let cancel_fut = async {
        loop {
            if rt.is_cancelled() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    };

    let output = tokio::select! {
        res = tokio::time::timeout(Duration::from_millis(limit_ms), output_fut) => {
            match res {
                Ok(Ok(out)) => out,
                _ => return None,
            }
        }
        _ = cancel_fut => {
            return None;
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut items = match &checker {
        CheckerKind::Cargo { .. } => parse_cargo_json(&stdout),
        CheckerKind::TypeScript { .. } => {
            let combined = format!("{stdout}\n{stderr}");
            parse_tsc_output(&combined)
        }
        CheckerKind::Pyright { .. } => parse_pyright_output(&stdout),
        CheckerKind::Custom { .. } => {
            let combined = format!("{stdout}\n{stderr}");
            parse_generic_diagnostics(&combined, touched)
        }
    };

    if items.is_empty() && !output.status.success() && !stderr.trim().is_empty() {
        items.push(DiagnosticItem {
            file: touched.to_string_lossy().to_string(),
            line: 1,
            column: 1,
            severity: "error".into(),
            code: None,
            message: stderr.lines().take(3).collect::<Vec<_>>().join(" "),
        });
    }

    let total_found = items.len();
    prioritize_and_cap(&mut items, touched, MAX_DIAGNOSTIC_ITEMS);

    Some(DiagnosticsReport {
        checker: checker.label().to_string(),
        items,
        total_found,
    })
}

fn build_command(checker: &CheckerKind) -> Command {
    match checker {
        CheckerKind::Cargo { manifest, .. } => {
            let mut c = Command::new("cargo");
            c.args(["check", "--message-format=json", "--quiet", "--manifest-path"]);
            c.arg(manifest);
            c
        }
        CheckerKind::TypeScript { workdir } => {
            let local_tsc = if cfg!(windows) {
                workdir.join("node_modules").join(".bin").join("tsc.cmd")
            } else {
                workdir.join("node_modules").join(".bin").join("tsc")
            };
            if local_tsc.is_file() {
                let mut c = Command::new(local_tsc);
                c.args(["--noEmit", "--pretty", "false"]);
                c
            } else {
                let prog = if cfg!(windows) { "npx.cmd" } else { "npx" };
                let mut c = Command::new(prog);
                c.args(["--no-install", "tsc", "--noEmit", "--pretty", "false"]);
                c
            }
        }
        CheckerKind::Pyright { .. } => {
            let mut c = Command::new(if cfg!(windows) { "pyright.cmd" } else { "pyright" });
            c.arg("--outputjson");
            c
        }
        CheckerKind::Custom { program, args, .. } => {
            let mut c = Command::new(program);
            c.args(args);
            c
        }
    }
}

pub fn prioritize_and_cap(items: &mut Vec<DiagnosticItem>, touched: &Path, cap: usize) {
    let touched_name = touched
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let touched_full = touched.to_string_lossy().replace('\\', "/").to_ascii_lowercase();

    items.sort_by_key(|item| {
        let f = item.file.replace('\\', "/").to_ascii_lowercase();
        let is_touched = f == touched_full || (!touched_name.is_empty() && f.ends_with(&touched_name));
        let sev_rank = match item.severity.as_str() {
            "error" => 0u8,
            "warning" => 1u8,
            _ => 2u8,
        };
        (!is_touched, sev_rank, item.line, item.column)
    });
    if items.len() > cap {
        items.truncate(cap);
    }
}

pub fn parse_cargo_json(stdout: &str) -> Vec<DiagnosticItem> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let Some(msg) = v.get("message") else { continue };
        let level = msg.get("level").and_then(Value::as_str).unwrap_or("error");
        if level != "error" && level != "warning" {
            continue;
        }
        let text = msg
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if text.is_empty() {
            continue;
        }
        let code = msg
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let span = msg
            .get("spans")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|s| s.get("is_primary").and_then(Value::as_bool) == Some(true))
                    .or_else(|| arr.first())
            });
        let (file, line_no, col) = if let Some(s) = span {
            (
                s.get("file_name").and_then(Value::as_str).unwrap_or("").to_string(),
                s.get("line_start").and_then(Value::as_u64).unwrap_or(1) as u32,
                s.get("column_start").and_then(Value::as_u64).unwrap_or(1) as u32,
            )
        } else {
            (String::new(), 1, 1)
        };
        out.push(DiagnosticItem {
            file,
            line: line_no,
            column: col,
            severity: level.to_string(),
            code,
            message: text.to_string(),
        });
    }
    out
}

pub fn parse_tsc_output(raw: &str) -> Vec<DiagnosticItem> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(paren_open) = trimmed.find('(') else { continue };
        let Some(paren_close_rel) = trimmed[paren_open..].find("):") else { continue };
        let paren_close = paren_open + paren_close_rel;
        let file = trimmed[..paren_open].trim();
        let coords = &trimmed[paren_open + 1..paren_close];
        let mut parts = coords.split(',');
        let (Some(ls), Some(cs)) = (parts.next(), parts.next()) else { continue };
        let (Ok(lno), Ok(cno)) = (ls.trim().parse::<u32>(), cs.trim().parse::<u32>()) else {
            continue;
        };
        let rest = trimmed[paren_close + 2..].trim();
        let (severity, body) = if let Some(r) = rest.strip_prefix("error ") {
            ("error", r)
        } else if let Some(r) = rest.strip_prefix("warning ") {
            ("warning", r)
        } else {
            continue;
        };
        let (code, msg) = if let Some((c, m)) = body.split_once(':') {
            (Some(c.trim().to_string()), m.trim().to_string())
        } else {
            (None, body.to_string())
        };
        out.push(DiagnosticItem {
            file: file.to_string(),
            line: lno,
            column: cno,
            severity: severity.to_string(),
            code,
            message: msg,
        });
    }
    out
}

pub fn parse_pyright_output(raw: &str) -> Vec<DiagnosticItem> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = v.get("generalDiagnostics").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for d in arr {
        let severity = d
            .get("severity")
            .and_then(Value::as_str)
            .unwrap_or("error")
            .to_string();
        let file = d.get("file").and_then(Value::as_str).unwrap_or("").to_string();
        let start = d.get("range").and_then(|r| r.get("start"));
        let line = start
            .and_then(|s| s.get("line"))
            .and_then(Value::as_u64)
            .map(|x| x as u32 + 1)
            .unwrap_or(1);
        let col = start
            .and_then(|s| s.get("character"))
            .and_then(Value::as_u64)
            .map(|x| x as u32 + 1)
            .unwrap_or(1);
        let code = d.get("rule").and_then(Value::as_str).map(str::to_string);
        let message = d
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !message.is_empty() {
            out.push(DiagnosticItem {
                file,
                line,
                column: col,
                severity,
                code,
                message,
            });
        }
    }
    out
}

pub fn parse_generic_diagnostics(raw: &str, fallback_file: &Path) -> Vec<DiagnosticItem> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        // Check `file:line:col: message`
        let parts: Vec<&str> = t.splitn(4, ':').collect();
        if parts.len() == 4 {
            if let (Ok(lno), Ok(cno)) = (parts[1].trim().parse::<u32>(), parts[2].trim().parse::<u32>()) {
                out.push(DiagnosticItem {
                    file: parts[0].trim().to_string(),
                    line: lno,
                    column: cno,
                    severity: "error".into(),
                    code: None,
                    message: parts[3].trim().to_string(),
                });
                continue;
            }
        }
        if t.to_ascii_lowercase().contains("error") {
            out.push(DiagnosticItem {
                file: fallback_file.to_string_lossy().to_string(),
                line: 1,
                column: 1,
                severity: "error".into(),
                code: None,
                message: t.to_string(),
            });
        }
    }
    out
}

pub fn format_for_tool_result(report: &DiagnosticsReport) -> Option<String> {
    if report.items.is_empty() {
        return None;
    }
    let mut lines = vec![format!(
        "<diagnostics checker=\"{}\" shown=\"{}\" total=\"{}\">",
        report.checker,
        report.items.len(),
        report.total_found
    )];
    for item in &report.items {
        let code_str = item
            .code
            .as_deref()
            .map(|c| format!(" [{c}]"))
            .unwrap_or_default();
        lines.push(format!(
            "- {}:{}:{}: {}{}: {}",
            item.file, item.line, item.column, item.severity, code_str, item.message
        ));
    }
    lines.push("</diagnostics>".into());
    Some(lines.join("\n"))
}

pub fn to_event_json(session_id: &str, touched: &Path, report: &DiagnosticsReport) -> Value {
    json!({
        "type": "diagnostics",
        "session_id": session_id,
        "checker": report.checker,
        "file": touched.to_string_lossy(),
        "total": report.total_found,
        "items": report.items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_state::Settings;

    #[test]
    fn parses_tsc_and_cargo_and_prioritizes_touched_file() {
        let tsc = "src/other.ts(10,3): error TS2322: Type 'number' is not assignable to type 'string'.\nsrc/app.ts(4,12): error TS1005: ';' expected.\n";
        let mut items = parse_tsc_output(tsc);
        assert_eq!(items.len(), 2);
        prioritize_and_cap(&mut items, Path::new("src/app.ts"), 25);
        assert_eq!(items[0].file, "src/app.ts");
        assert_eq!(items[0].code.as_deref(), Some("TS1005"));

        let cargo_line = json!({
            "reason": "compiler-message",
            "message": {
                "level": "error",
                "message": "expected `;`, found `}`",
                "code": {"code": "E0308"},
                "spans": [{"file_name": "src/main.rs", "line_start": 12, "column_start": 5, "is_primary": true}]
            }
        })
        .to_string();
        let cargo_items = parse_cargo_json(&cargo_line);
        assert_eq!(cargo_items.len(), 1);
        assert_eq!(cargo_items[0].file, "src/main.rs");
        assert_eq!(cargo_items[0].line, 12);
    }

    #[tokio::test]
    async fn run_after_edit_catches_intentional_syntax_error() {
        let dir = std::env::temp_dir().join(format!("kiri-diag-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let broken = dir.join("broken.rs");
        std::fs::write(&broken, "fn main() {\n    let x = ;\n}\n").unwrap();

        // Point autoDiagnostics custom checker at `rustc --error-format=json` or `node`/`python` syntax check?
        // Actually use Cargo check in a tiny crate OR rustc --crate-type lib! Wait: `rustc` is installed on every Rust test machine!
        let mut settings = Settings::default();
        settings.merged.insert(
            "autoDiagnostics".into(),
            json!({
                "enabled": true,
                "timeoutMs": 10000,
                "checker": {
                    "program": "rustc",
                    "args": ["--crate-type", "lib", "--out-dir", dir.to_string_lossy(), "{{file}}"]
                }
            }),
        );

        let mut cfg = crate::runtime::tests::test_config();
        cfg.cwd = dir.clone();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = Runtime::new(
            cfg,
            settings,
            tx,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            crate::permissions::Mode::Default,
        );

        let report = run_after_edit(&rt, &broken)
            .await
            .expect("diagnostics must run and detect syntax error");
        assert!(
            !report.items.is_empty(),
            "rustc diagnostics must catch syntax error in broken.rs"
        );
        let summary = format_for_tool_result(&report).unwrap();
        assert!(summary.contains("<diagnostics"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
