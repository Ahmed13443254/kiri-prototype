// Lightweight project & user custom tools loaded from:
//   ~/.kiri/tools.json
//   <cwd>/.kiri/tools.json
//
// Preferred injection-safe schema:
//   { "name", "description", "input_schema"?, "program": "rg", "args": ["--line-number", "{{pattern}}", "{{path}}"], "shell": false }
//
// Legacy schema (deprecated; forces mandatory per-call user approval):
//   { "name", "description", "input_schema"?, "command": "...", "shell"?: "bash" | "powershell" }

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use crate::runtime::Runtime;
use crate::tools::ToolResult;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomToolDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_schema")]
    pub input_schema: Value,
    /// Direct binary/program name for injection-safe argv execution.
    #[serde(default)]
    pub program: Option<String>,
    /// Argument templates for direct argv execution (`{{key}}` substituted per element).
    #[serde(default)]
    pub args: Vec<String>,
    /// Legacy shell command string (deprecated; forces per-call `ask`).
    #[serde(default)]
    pub command: Option<String>,
    /// `false` for direct argv execution, or a shell name (`"bash"`, `"powershell"`) for legacy commands.
    #[serde(default)]
    pub shell: Option<Value>,
}

impl CustomToolDef {
    /// True when this tool executes a direct `program` + `args` array without a shell.
    pub fn is_argv_safe(&self) -> bool {
        let has_prog = self
            .program
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty());
        let shell_disabled = matches!(self.shell, None | Some(Value::Bool(false)));
        has_prog && shell_disabled
    }

    /// Resolve `program` and `args` with `{{key}}` placeholder substitution per element.
    pub fn resolve_argv(&self, input: &Value) -> Option<(String, Vec<String>)> {
        let prog = self.program.as_ref()?.trim();
        if prog.is_empty() {
            return None;
        }
        let resolved_args = self
            .args
            .iter()
            .map(|tpl| substitute_placeholders(tpl, input))
            .collect();
        Some((prog.to_string(), resolved_args))
    }
}

fn substitute_placeholders(template: &str, input: &Value) -> String {
    let mut out = template.to_string();
    if let Value::Object(map) = input {
        for (k, v) in map {
            let val_str = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            out = out.replace(&format!("{{{{{k}}}}}"), &val_str);
        }
    }
    out
}

fn default_schema() -> Value {
    json!({
        "type": "object",
        "properties": {}
    })
}

fn read_file_tools(path: &Path) -> Vec<CustomToolDef> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<CustomToolDef>>(&raw).unwrap_or_default()
}

pub fn load_all(cwd: &Path) -> Vec<CustomToolDef> {
    let mut out = Vec::new();
    if let Some(h) = dirs::home_dir() {
        out.extend(read_file_tools(&h.join(".kiri").join("tools.json")));
    }
    out.extend(read_file_tools(&cwd.join(".kiri").join("tools.json")));
    out
}

pub fn find_def(cwd: &Path, full: &str) -> Option<CustomToolDef> {
    let short = full.strip_prefix("custom__").unwrap_or(full);
    load_all(cwd).into_iter().rev().find(|d| d.name == short)
}

pub fn is_legacy_tool(cwd: &Path, full: &str) -> bool {
    find_def(cwd, full)
        .map(|d| !d.is_argv_safe())
        .unwrap_or(false)
}

fn build_command_for_def(def: &CustomToolDef, input: &Value) -> Result<tokio::process::Command, String> {
    if def.is_argv_safe() {
        let (prog, args) = def
            .resolve_argv(input)
            .ok_or_else(|| "custom tool missing program".to_string())?;
        let mut c = tokio::process::Command::new(prog);
        c.args(args);
        return Ok(c);
    }

    let raw_cmd = def
        .command
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "custom tool must define `program` + `args` (recommended) or legacy `command`".to_string())?;
    let cmd_str = substitute_placeholders(raw_cmd, input);

    let shell = def
        .shell
        .as_ref()
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "powershell".to_string()
            } else {
                "bash".to_string()
            }
        });

    if shell == "powershell" {
        let mut c = tokio::process::Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", &cmd_str]);
        Ok(c)
    } else {
        let mut c = tokio::process::Command::new(&shell);
        c.args(["-lc", &cmd_str]);
        Ok(c)
    }
}

pub async fn call_tool(rt: &Arc<Runtime>, full: &str, input: &Value) -> ToolResult {
    let short = full.strip_prefix("custom__").unwrap_or(full);
    let Some(def) = find_def(&rt.cwd(), full) else {
        return ToolResult::err(format!("custom tool not found: {full}"));
    };

    if !def.is_argv_safe() {
        rt.system(
            "informational",
            json!({
                "level": "warning",
                "message": format!(
                    "Custom tool `{full}` uses deprecated string `command` execution. Migrate to `program` + `args` with `\"shell\": false`."
                ),
            }),
        );
    }

    let mut cmd = match build_command_for_def(&def, input) {
        Ok(c) => c,
        Err(e) => return ToolResult::err(e),
    };

    crate::exec::shell::apply_safe_env(&mut cmd);
    cmd.current_dir(rt.cwd())
        .stdin(Stdio::null())
        .env("KIRI_TOOL_NAME", short)
        .env("KIRI_TOOL_INPUT", input.to_string())
        .kill_on_drop(true);

    match tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output()).await {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            let combined = if stderr.trim().is_empty() {
                stdout
            } else if stdout.trim().is_empty() {
                stderr
            } else {
                format!("{stdout}\n{stderr}")
            };
            if out.status.success() {
                ToolResult::text(combined)
            } else {
                ToolResult::err(format!(
                    "exit {}: {}",
                    out.status.code().unwrap_or(-1),
                    combined
                ))
            }
        }
        Ok(Err(e)) => ToolResult::err(format!("custom tool spawn failed: {e}")),
        Err(_) => ToolResult::err("custom tool timed out after 60s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_custom_tool_prevents_shell_injection() {
        let prog = if cfg!(windows) { "cmd" } else { "printf" };
        // On Windows we test with `powershell -NoProfile -Command Write-Output $args[0]` or a direct echo-like binary?
        // Better: on both Windows & Unix, `git --version` or testing `build_command_for_def` + real execution of `git` / `echo`!
        let _ = prog;
        let def: CustomToolDef = serde_json::from_value(json!({
            "name": "safe_echo",
            "description": "Safe argv tool",
            "program": "git",
            "args": ["status", "{{pattern}}"],
            "shell": false
        }))
        .unwrap();
        assert!(def.is_argv_safe());

        let legacy: CustomToolDef = serde_json::from_value(json!({
            "name": "legacy_cmd",
            "description": "Legacy string tool",
            "command": "echo {{pattern}}"
        }))
        .unwrap();
        assert!(!legacy.is_argv_safe());

        let (bin, args) = def
            .resolve_argv(&json!({"pattern": "foo; echo pwned"}))
            .unwrap();
        assert_eq!(bin, "git");
        // The injected `; echo pwned` stays inside a single argv element, never parsed by a shell.
        assert_eq!(args, vec!["status", "foo; echo pwned"]);
    }

    #[tokio::test]
    async fn argv_custom_tool_runtime_never_runs_injected_shell_command() {
        let dir = std::env::temp_dir().join(format!("kiri-ctool-{}", uuid::Uuid::new_v4()));
        let kiri_dir = dir.join(".kiri");
        std::fs::create_dir_all(&kiri_dir).unwrap();
        let marker_file = dir.join("pwned.txt");

        // `git` prints an error for an unknown subcommand or unknown pathspec instead of executing `; echo pwned > ...`
        let tools_json = json!([{
            "name": "probe_arg",
            "description": "Direct argv test",
            "program": "git",
            "args": ["-C", "{{path}}", "rev-parse", "--is-inside-work-tree"],
            "shell": false
        }]);
        std::fs::write(
            kiri_dir.join("tools.json"),
            serde_json::to_string_pretty(&tools_json).unwrap(),
        )
        .unwrap();

        let mut cfg = crate::runtime::tests::test_config();
        cfg.cwd = dir.clone();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = crate::runtime::Runtime::new(
            cfg,
            crate::session_state::Settings::default(),
            tx,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            crate::permissions::Mode::Default,
        );

        let payload = format!("{}; echo pwned > {}", dir.display(), marker_file.display());
        let res = call_tool(&rt, "custom__probe_arg", &json!({"path": payload})).await;
        // git receives the whole string as one `-C` path argument and fails rather than running `echo pwned`.
        assert!(res.is_error);
        assert!(
            !marker_file.exists(),
            "shell injection via custom_tools argv parameter must never execute"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
