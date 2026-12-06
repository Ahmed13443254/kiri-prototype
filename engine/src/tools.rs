// The tool surface: definitions (schema drives the GUI renderer) and executors.
//
// Contract (recon + features.csv):
//   - a tool the GUI has no renderer for still renders, schema-driven
//   - read-only tools in one turn may run concurrently
//   - every result is { content: [...blocks], is_error: bool }

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::permissions::Risk;

pub const MAX_READ_BYTES: u64 = 10 * 1024 * 1024;
pub const DEFAULT_READ_LIMIT: u64 = 2000;
pub const MAX_SEARCH_RESULTS: usize = 250;
pub const GREP_CONTENT_CAP: usize = 400;

/// Tool metadata, before any per-session MCP tools are added.
pub fn definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "Read",
            "description": "Read a text file, image, notebook, or PDF from disk. Returns numbered lines for text. Defaults to the first 2000 lines; use offset/limit to page through larger files. Paths may be absolute or relative to the working directory.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "file_path": {"type": "string", "description": "Absolute path, or a path relative to the working directory."},
                    "offset": {"type": "integer", "description": "1-based line number to start reading from."},
                    "limit": {"type": "integer", "description": "Number of lines to read (default 2000)."}
                },
                "required": ["file_path"]
            },
            "family": "read"
        }),
        json!({
            "name": "Write",
            "description": "Write a file, overwriting it entirely. Content is exact: no trailing newline is added unless you include one. Use Edit for a change to part of an existing file.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "file_path": {"type": "string"},
                    "content": {"type": "string", "description": "The complete file body."}
                },
                "required": ["file_path", "content"]
            },
            "family": "write"
        }),
        json!({
            "name": "Edit",
            "description": "Replace one exact string in a file. old_string must appear exactly once unless replace_all is true. Use MultiEdit to batch multiple edits to the same file.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "file_path": {"type": "string"},
                    "old_string": {"type": "string"},
                    "new_string": {"type": "string"},
                    "replace_all": {"type": "boolean", "default": false}
                },
                "required": ["file_path", "old_string", "new_string"]
            },
            "family": "edit"
        }),
        json!({
            "name": "MultiEdit",
            "description": "Apply multiple exact edits to a single file atomically in one turn. All edits are validated against the file before writing; each old_string must match once unless replace_all is true.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "file_path": {"type": "string"},
                    "edits": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "old_string": {"type": "string"},
                                "new_string": {"type": "string"},
                                "replace_all": {"type": "boolean", "default": false}
                            },
                            "required": ["old_string", "new_string"]
                        }
                    }
                },
                "required": ["file_path", "edits"]
            },
            "family": "edit"
        }),
        json!({
            "name": "Glob",
            "description": "List files by glob pattern, e.g. `src/**/*.ts`. Returns paths newest first, capped at 250.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string", "description": "Directory to search in. Defaults to the working directory."}
                },
                "required": ["pattern"]
            },
            "family": "read"
        }),
        json!({
            "name": "Grep",
            "description": "Search file contents by regular expression. Mode files_with_matches (default) or content (up to 250 lines). Glob and type filter the search set.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string"},
                    "glob": {"type": "string"},
                    "output_mode": {"type": "string", "enum": ["content", "files_with_matches", "count"]},
                    "-i": {"type": "boolean"},
                    "-n": {"type": "boolean"},
                    "-A": {"type": "integer"},
                    "-B": {"type": "integer"}
                },
                "required": ["pattern"]
            },
            "family": "read"
        }),
        json!({
            "name": "Bash",
            "description": "Run a shell command in the working directory. A timeout is enforced. background=true starts it as a task and returns its id; kill it with TaskStop.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "command": {"type": "string"},
                    "description": {"type": "string"},
                    "timeout": {"type": "integer", "description": "Milliseconds, default 120000, max 600000."},
                    "background": {"type": "boolean"},
                    "shell": {"type": "string", "enum": ["bash", "powershell"]}
                },
                "required": ["command"]
            },
            "family": "bash"
        }),
        json!({
            "name": "BashOutput",
            "description": "Read buffered output from a background shell, optionally filtered by a regular expression. Returns only new output since the last call.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "shell_id": {"type": "string"},
                    "pattern": {"type": "string"}
                },
                "required": ["shell_id"]
            },
            "family": "bash"
        }),
        json!({
            "name": "TaskStop",
            "description": "Stop a running background task: a background shell, a background agent, or a monitor. Takes the task id returned by the tool that started it.",
            "input_schema": {
                "type": "object",
                "properties": {"task_id": {"type": "string"}},
                "required": ["task_id"]
            },
            "family": "bash"
        }),
        json!({
            "name": "NotebookEdit",
            "description": "Edit one cell of a Jupyter notebook by cell id or cell number. replace changes source; insert adds a cell after the target; delete removes it.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "notebook_path": {"type": "string"},
                    "cell_id": {"type": "string"},
                    "cell_number": {"type": "integer"},
                    "new_source": {"type": "string"},
                    "cell_type": {"type": "string", "enum": ["code", "markdown"]},
                    "edit_mode": {"type": "string", "enum": ["replace", "insert", "delete"]}
                },
                "required": ["notebook_path", "edit_mode"]
            },
            "family": "edit"
        }),
        json!({
            "name": "WebFetch",
            "description": "Fetch a URL over HTTP(S), convert the body to markdown, and answer a prompt from it. GET only. The safety preflight refuses localhost, link-local and metadata endpoints.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "url": {"type": "string"},
                    "prompt": {"type": "string"}
                },
                "required": ["url", "prompt"]
            },
            "family": "web"
        }),
        json!({
            "name": "WebSearch",
            "description": "Search the web. Returns a list of results with title, url, and snippet. Optional domain filters restrict the result set.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "allowed_domains": {"type": "array", "items": {"type": "string"}},
                    "blocked_domains": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["query"]
            },
            "family": "web"
        }),
        json!({
            "name": "AskUserQuestion",
            "description": "Ask the user 1-4 structured questions of 2-4 options each. Also returns the user's free-form response. Blocks the loop until answered or timed out.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "questions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 4,
                        "items": {
                            "type": "object",
                            "properties": {
                                "question": {"type": "string"},
                                "header": {"type": "string"},
                                "multiSelect": {"type": "boolean", "default": false},
                                "options": {"type": "array", "minItems": 2, "maxItems": 4}
                            },
                            "required": ["question", "header", "options"]
                        }
                    }
                },
                "required": ["questions"]
            },
            "family": "question"
        }),
        json!({
            "name": "TodoWrite",
            "description": "Replace the session todo list. Send the whole list every time, with each item's status. At most one item is in_progress.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "todos": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "content": {"type": "string"},
                                "activeForm": {"type": "string"},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]}
                            },
                            "required": ["content", "status"]
                        }
                    }
                },
                "required": ["todos"]
            },
            "family": "todo"
        }),
        json!({
            "name": "TaskCreate",
            "description": "Create a task in the durable task registry. Returns the task id.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "subject": {"type": "string"},
                    "description": {"type": "string"},
                    "activeForm": {"type": "string"}
                },
                "required": ["subject"]
            },
            "family": "task"
        }),
        json!({
            "name": "TaskUpdate",
            "description": "Update a task in the registry: status, owner, description, or its blocked_by/ blocks edges.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "status": {"type": "string", "enum": ["pending", "in_progress", "completed", "deleted", "failed", "stopped"]},
                    "subject": {"type": "string"},
                    "description": {"type": "string"},
                    "owner": {"type": "string"},
                    "addBlocks": {"type": "array", "items": {"type": "string"}},
                    "addBlockedBy": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["task_id"]
            },
            "family": "task"
        }),
        json!({
            "name": "TaskList",
            "description": "List the tasks in the task registry with id, status, subject, owner, and edges.",
            "input_schema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "TaskGet",
            "description": "Read one task in full by id.",
            "input_schema": {
                "type": "object",
                "properties": {"task_id": {"type": "string"}},
                "required": ["task_id"]
            },
            "family": "task"
        }),
        json!({
            "name": "Agent",
            "description": "Delegate a self-contained job to a subagent with its own context window. It returns one report. Use it for search-heavy or isolated work; keep the decision in this conversation. isolation=worktree gives the agent a clean git worktree.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "description": {"type": "string"},
                    "prompt": {"type": "string"},
                    "subagent_type": {"type": "string"},
                    "isolation": {"type": "string", "enum": ["worktree", "remote"]},
                    "run_in_background": {"type": "boolean"},
                    "tools": {"type": "array", "items": {"type": "string"}},
                    "model": {"type": "string"}
                },
                "required": ["description", "prompt", "subagent_type"]
            },
            "family": "agent"
        }),
        json!({
            "name": "Skill",
            "description": "Load a skill by name. Its body is inserted into the conversation as instructions for the rest of this turn chain.",
            "input_schema": {
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"]
            },
            "family": "read"
        }),
        json!({
            "name": "ToolSearch",
            "description": "Find tools when the tool list is large: a keyword query, or `select:Name,Name` for exact names. Deferred tools must be found before they can be called.",
            "input_schema": {
                "type": "object",
                "properties": {"query": {"type": "string"}},
                "required": ["query"]
            },
            "family": "read"
        }),
        json!({
            "name": "EnterWorktree",
            "description": "Create a git worktree and move this session's file operations into it for isolated change.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "confirm": {"type": "boolean"}
                },
                "required": ["name", "confirm"]
            },
            "family": "write"
        }),
        json!({
            "name": "ExitWorktree",
            "description": "Leave the current worktree. `action: keep` leaves it on disk; `action: remove` deletes it (requires confirm).",
            "input_schema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["keep", "remove"]},
                    "confirm": {"type": "boolean"}
                },
                "required": ["action", "confirm"]
            },
            "family": "write"
        }),
        json!({
            "name": "EnterPlanMode",
            "description": "Switch this session to plan mode: read-only investigation until the user exits.",
            "input_schema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "ExitPlanMode",
            "description": "Leave plan mode and return to the previous permission mode.",
            "input_schema": {"type": "object", "properties": {}}
        }),
    ]
}

pub fn family(name: &str) -> &'static str {
    match name {
        "Read" | "Glob" | "Grep" | "Skill" | "ToolSearch" => "read",
        "Write" => "write",
        "Edit" | "MultiEdit" | "NotebookEdit" => "edit",
        "Bash" | "BashOutput" | "TaskStop" => "bash",
        "WebFetch" | "WebSearch" => "web",
        "Agent" => "agent",
        "AskUserQuestion" => "question",
        "TodoWrite" => "todo",
        "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet" => "task",
        "EnterWorktree" | "ExitWorktree" | "EnterPlanMode" | "ExitPlanMode" => "worktree",
        _ if name.starts_with("mcp__") => "mcp",
        _ if name.starts_with("custom__") => "custom",
        _ => "unknown",
    }
}

pub fn risk(name: &str) -> Risk {
    match family(name) {
        "read" | "todo" | "task" => Risk::Read,
        "write" | "edit" | "worktree" => Risk::Write,
        "bash" | "custom" => Risk::Bash,
        "web" => Risk::Web,
        "agent" => Risk::Agent,
        "mcp" => Risk::Mcp,
        _ => Risk::Read,
    }
}

#[derive(Debug, Clone)]
pub struct ToolResult {
    pub content: Vec<Value>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(s: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": s.into()})],
            is_error: false,
        }
    }
    pub fn err(s: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": s.into()})],
            is_error: true,
        }
    }
    pub fn blocks(b: Vec<Value>) -> Self {
        Self {
            content: b,
            is_error: false,
        }
    }
}

/// Resolve a tool path against the session's live working directory (which a
/// worktree move may have changed) and add_dirs. Relative paths join onto
/// `cwd`; absolute paths are kept as given.
pub fn resolve_path(cwd: &Path, p: &str) -> Result<PathBuf> {
    let raw = PathBuf::from(p);
    let joined = if raw.is_absolute() {
        raw
    } else {
        cwd.join(raw)
    };
    Ok(joined)
}

/// True when `path` is inside cwd or one of the add_dirs (lexical check after
/// normalising `.` and `..` because the file may not exist yet). This is the
/// boundary the read auto-allow is gated on.
pub fn in_workspace(cwd: &Path, add_dirs: &[PathBuf], path: &Path) -> bool {
    let mut roots = vec![cwd.to_path_buf()];
    roots.extend(add_dirs.iter().cloned());
    let comps = normalise(path);
    roots.iter().any(|r| {
        let root = normalise(r);
        comps.starts_with(root.components().as_path())
    })
}

fn normalise(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn clip_lines(s: &str, max_lines: usize) -> String {
    let mut out: Vec<&str> = s.lines().take(max_lines).collect();
    let clipped = s.lines().count() > max_lines;
    if clipped {
        out.push("... (output truncated)");
    }
    out.join("\n")
}

pub fn spill_dir_for_session(session_id: &str) -> PathBuf {
    std::env::temp_dir()
        .join("kiri-spill")
        .join(sanitize_segment(session_id))
}

/// Spill large tool outputs to `<temp>/kiri-spill/<session_id>/<tool_call_id>.txt`
/// whenever `raw.len() > cap_bytes`, returning the first 60 lines + last 40 lines,
/// line/byte summary, and the spill path so `Read` can inspect specific ranges.
pub fn spill_output(
    session_id: &str,
    tool_call_id: &str,
    raw: &str,
    cap_bytes: usize,
) -> String {
    if cap_bytes == 0 || raw.len() <= cap_bytes {
        return raw.to_string();
    }
    let dir = spill_dir_for_session(session_id);
    let _ = std::fs::create_dir_all(&dir);
    let spill_path = dir.join(format!("{}.txt", sanitize_segment(tool_call_id)));
    let written = std::fs::write(&spill_path, raw).is_ok();

    let lines: Vec<&str> = raw.lines().collect();
    let total_lines = lines.len();
    let total_bytes = raw.len();

    let preview = if total_lines <= 100 {
        let half = (cap_bytes / 2).max(256);
        let head: String = raw.chars().take(half).collect();
        let tail: String = raw
            .chars()
            .rev()
            .take(half)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        format!("{head}\n\n... [output spilled] ...\n\n{tail}")
    } else {
        let head = lines[..60].join("\n");
        let tail = lines[total_lines - 40..].join("\n");
        let omitted = total_lines - 100;
        format!("{head}\n\n... [{omitted} middle lines omitted] ...\n\n{tail}")
    };

    if written {
        format!(
            "{preview}\n\n[Output truncated: {total_lines} lines, {total_bytes} bytes exceeded {cap_bytes} byte cap. Full output written to: {} — use `Read` with offset/limit to inspect specific line ranges.]",
            spill_path.display()
        )
    } else {
        format!(
            "{preview}\n\n[Output truncated: {total_lines} lines, {total_bytes} bytes exceeded {cap_bytes} byte cap.]"
        )
    }
}

fn sanitize_segment(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

pub fn which(cmd: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let p = dir.join(cmd);
        if p.is_file() {
            return Some(p);
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat", "ps1"] {
                let q = dir.join(format!("{cmd}.{ext}"));
                if q.is_file() {
                    return Some(q);
                }
            }
        }
    }
    None
}

/// Check that a fetched URL is not a local/metadata address (preflight; it
/// does not replace DNS pinning, but it stops the obvious SSRF).
/// Reject a URL that would let the model reach the local machine or a private
/// network through `WebFetch`.
///
/// The original list matched a handful of literal strings, so `172.16.0.1`,
/// `169.254.1.1`, `[::ffff:127.0.0.1]`, decimal (`2130706433`) and octal
/// (`0177.0.0.1`) forms all walked through. This parses the host instead of
/// comparing text.
///
/// What it does not do: resolve DNS. A name that resolves to a private address
/// at connect time still gets through, so rebinding remains an open risk — see
/// the plan's Tier 3 sandbox item. Catching it here would mean a resolver call
/// in a preflight that the actual connection does not share.
pub fn parse_url_host_port(url: &str) -> Result<(String, u16)> {
    let lower = url.to_lowercase();
    let default_port = if lower.starts_with("https://") {
        443
    } else if lower.starts_with("http://") {
        80
    } else {
        bail!("unsupported_url_scheme");
    };
    let after = lower.split("://").nth(1).unwrap_or("");
    // Strip userinfo (`user:pass@host`) before reading the host.
    let authority = after
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");

    // IPv6 literals are bracketed and contain colons, so they must be split
    // before the port.
    let (host, port_str) = if let Some(rest) = authority.strip_prefix('[') {
        let mut parts = rest.splitn(2, ']');
        let h = parts.next().unwrap_or("").to_string();
        let p = parts.next().and_then(|s| s.strip_prefix(':'));
        (h, p)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h.to_string(), Some(p))
    } else {
        (authority.to_string(), None)
    };
    if host.is_empty() {
        bail!("blocked_url_host: empty");
    }
    let port = match port_str {
        Some(ps) if !ps.is_empty() => ps.parse::<u16>().unwrap_or(default_port),
        _ => default_port,
    };
    Ok((host, port))
}

pub fn url_preflight(url: &str) -> Result<()> {
    url_preflight_opts(url, false)
}

pub fn url_preflight_opts(url: &str, allow_localhost: bool) -> Result<()> {
    let (host, _) = parse_url_host_port(url)?;

    if host == "metadata.google.internal" {
        bail!("blocked_url_host: {host}");
    }
    if !allow_localhost && (host == "localhost" || host.ends_with(".localhost")) {
        bail!("blocked_url_host: {host}");
    }

    if let Some(ip) = parse_ip_literal(&host) {
        if !(allow_localhost && ip.is_loopback()) && ip_is_internal(&ip) {
            bail!("blocked_url_host: {host}");
        }
    }
    Ok(())
}

/// Resolve the target hostname via DNS prior to connecting and reject if ANY
/// returned address belongs to loopback, RFC1918 private, link-local / cloud
/// metadata, CGNAT, or IPv6 ULA/reserved space. Returns the verified socket
/// addresses so the HTTP client can pin them without DNS rebinding.
pub async fn validate_url_resolved(url: &str) -> Result<(String, Vec<std::net::SocketAddr>)> {
    validate_url_resolved_opts(url, false).await
}

/// Variant of `validate_url_resolved` for user-configured local MCP servers where
/// explicit loopback endpoints (`localhost` / `127.0.0.1` / `::1`) may be permitted
/// while cloud metadata IPs (`169.254.169.254`) and other internal ranges stay blocked.
pub async fn validate_url_resolved_opts(
    url: &str,
    allow_localhost: bool,
) -> Result<(String, Vec<std::net::SocketAddr>)> {
    url_preflight_opts(url, allow_localhost)?;
    let (host, port) = parse_url_host_port(url)?;
    if let Some(ip) = parse_ip_literal(&host) {
        if !(allow_localhost && ip.is_loopback()) && ip_is_internal(&ip) {
            bail!("blocked_url_host: {host}");
        }
        return Ok((host, vec![std::net::SocketAddr::new(ip, port)]));
    }
    let resolved: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| anyhow::anyhow!("dns_lookup_failed: {host}: {e}"))?
        .collect();
    if resolved.is_empty() {
        bail!("blocked_url_host: dns_empty: {host}");
    }
    for addr in &resolved {
        let ip = addr.ip();
        if allow_localhost && ip.is_loopback() {
            continue;
        }
        if ip_is_internal(&ip) {
            bail!("blocked_url_host: resolved_internal_ip: {host} -> {ip}");
        }
    }
    Ok((host, resolved))
}

/// Parse the host as an IP literal, including the decimal/octal/hex forms some
/// resolvers accept for IPv4.
fn parse_ip_literal(host: &str) -> Option<std::net::IpAddr> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Some(ip);
    }
    // A bare integer is a valid IPv4 address to many stacks: 2130706433 is
    // 127.0.0.1. So is a 1-4 part dotted form with octal or hex octets.
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut octets: Vec<u32> = Vec::new();
    for part in &parts {
        if part.is_empty() {
            return None;
        }
        let value = if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16).ok()?
        } else if part.len() > 1 && part.starts_with('0') {
            u32::from_str_radix(&part[1..], 8).ok()?
        } else {
            part.parse::<u32>().ok()?
        };
        octets.push(value);
    }
    // A single integer is the whole address; fewer than four parts fill the
    // remaining octets from the last value (the classic inet_aton behaviour).
    let addr = match octets.len() {
        1 => octets[0],
        2 => (octets[0] << 24) | octets[1],
        3 => (octets[0] << 24) | (octets[1] << 16) | octets[2],
        4 => {
            if octets.iter().any(|o| *o > 255) {
                return None;
            }
            (octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3]
        }
        _ => return None,
    };
    let bytes = addr.to_be_bytes();
    Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
        bytes[0], bytes[1], bytes[2], bytes[3],
    )))
}

/// Loopback, private, link-local, CGNAT, ULA, unspecified, and IPv4-mapped
/// forms of all of those.
fn ip_is_internal(ip: &std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()          // 127.0.0.0/8
                || v4.is_private()    // 10/8, 172.16/12, 192.168/16
                || v4.is_link_local() // 169.254/16 — cloud metadata lives here
                || v4.is_unspecified() // 0.0.0.0
                || v4.is_broadcast()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1])) // 100.64/10 CGNAT
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)     // 192.0.0/24
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // benchmarking
                || o[0] >= 240                                  // reserved + multicast
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() || v6.is_unspecified() {
                return true;
            }
            let seg = v6.segments();
            // fc00::/7 unique-local, fe80::/10 link-local, ff00::/8 multicast.
            if (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
                || (seg[0] & 0xff00) == 0xff00
            {
                return true;
            }
            // An IPv4-mapped address (`::ffff:127.0.0.1`) is only as safe as the
            // IPv4 address inside it.
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_internal(&IpAddr::V4(v4));
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_path_follows_the_live_cwd() {
        let cwd = Path::new("/work/project");
        assert_eq!(
            resolve_path(cwd, "src/a.rs").unwrap(),
            PathBuf::from("/work/project/src/a.rs")
        );
        assert_eq!(
            resolve_path(cwd, "/elsewhere/a.rs").unwrap(),
            PathBuf::from("/elsewhere/a.rs")
        );
    }

    #[test]
    fn in_workspace_bounds_reads_to_cwd_and_add_dirs() {
        let cwd = PathBuf::from("/work/project");
        let add = vec![PathBuf::from("/work/shared")];
        assert!(in_workspace(&cwd, &add, Path::new("/work/project/src/a.rs")));
        assert!(in_workspace(&cwd, &add, Path::new("/work/shared/b.rs")));
        assert!(in_workspace(&cwd, &add, Path::new("/work/project/./src/../a.rs")));
        // Escapes must not auto-allow.
        assert!(!in_workspace(&cwd, &add, Path::new("/work/project/../secrets")));
        assert!(!in_workspace(&cwd, &add, Path::new("/etc/passwd")));
        assert!(!in_workspace(&cwd, &[], Path::new("/work/shared/b.rs")));
    }

    /// `WebFetch` must not reach the machine it runs on, or the private network
    /// behind it. The original string-matching preflight let most of these
    /// through.
    #[test]
    fn url_preflight_blocks_internal_hosts() {
        for url in [
            "http://localhost/",
            "http://localhost:8080/admin",
            "http://foo.localhost/",
            "http://127.0.0.1/",
            "http://127.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://169.254.169.254/latest/meta-data/",
            "http://169.254.1.1/",
            "http://metadata.google.internal/computeMetadata/v1/",
            // RFC 1918, including the range the old list missed entirely.
            "http://10.0.0.1/",
            "http://172.16.0.1/",
            "http://172.31.255.255/",
            "http://192.168.1.1/",
            // CGNAT and reserved.
            "http://100.64.0.1/",
            "http://192.0.0.1/",
            "http://198.18.0.1/",
            "http://240.0.0.1/",
            // Encoded forms of 127.0.0.1 that some resolvers accept.
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            // IPv4-mapped IPv6 loopback.
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:169.254.169.254]/",
            // IPv6 unique-local and link-local.
            "http://[fc00::1]/",
            "http://[fd12:3456::1]/",
            "http://[fe80::1]/",
        ] {
            assert!(
                url_preflight(url).is_err(),
                "{url} should have been blocked"
            );
        }
    }

    #[test]
    fn url_preflight_allows_public_hosts() {
        for url in [
            "https://example.com/",
            "https://api.github.com/repos/x/y",
            "http://93.184.216.34/",
            "https://8.8.8.8/",
            "https://[2606:4700:4700::1111]/",
            "https://user:pass@example.com/path",
            "https://example.com:8443/x?q=1#frag",
        ] {
            assert!(url_preflight(url).is_ok(), "{url} should have been allowed");
        }
    }

    #[test]
    fn url_preflight_rejects_other_schemes() {
        for url in ["file:///etc/passwd", "ftp://example.com/", "javascript:alert(1)"] {
            assert!(url_preflight(url).is_err(), "{url} should have been blocked");
        }
    }

    #[tokio::test]
    async fn validate_url_resolved_blocks_localhost_dns_names() {
        let res = validate_url_resolved("http://localhost/").await;
        assert!(res.is_err(), "localhost must be rejected");
    }

    #[test]
    fn spill_output_writes_file_and_returns_head_and_tail() {
        let sid = format!("test-spill-{}", uuid::Uuid::new_v4());
        let big: String = (1..=250)
            .map(|i| format!("line-{i:04}: {}", "x".repeat(450)))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(big.len() > 100 * 1024);

        let out = spill_output(&sid, "call-1", &big, 12 * 1024);
        assert!(out.contains("line-0001:"));
        assert!(out.contains("line-0060:"));
        assert!(!out.contains("line-0120:"));
        assert!(out.contains("line-0211:"));
        assert!(out.contains("line-0250:"));
        assert!(out.contains("250 lines"));

        let spill_path = std::env::temp_dir()
            .join("kiri-spill")
            .join(&sid)
            .join("call-1.txt");
        assert!(spill_path.exists());
        assert_eq!(std::fs::read_to_string(&spill_path).unwrap().len(), big.len());
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join("kiri-spill").join(&sid));
    }
}
