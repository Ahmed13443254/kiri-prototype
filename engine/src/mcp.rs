// MCP: the engine is an MCP client supporting stdio, Streamable HTTP, and SSE transports.
//
// Servers are configured in settings under `mcpServers`; each entry is one
// connection. Tools are exposed under `mcp__<server>__<tool>` with optional
// lazy loading (`lazyMcp` / server `lazy: true`) and per-tool `enabled` /
// `always_allow` policies.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::time::{timeout, Duration};

use crate::runtime::Runtime;
use crate::tools::ToolResult;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

impl McpTool {
    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ToolPolicy {
    pub enabled: bool,
    pub always_allow: bool,
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            always_allow: false,
        }
    }
}

pub fn tool_policy(rt: &Arc<Runtime>, server: &str, tool: &str) -> ToolPolicy {
    let mut pol = ToolPolicy::default();
    if let Some(cfg) = server_config(rt, server) {
        if let Some(p) = cfg
            .get("toolPolicies")
            .or_else(|| cfg.get("tool_policies"))
            .and_then(|m| m.get(tool))
        {
            if let Some(en) = p.get("enabled").and_then(Value::as_bool) {
                pol.enabled = en;
            }
            if let Some(aa) = p
                .get("always_allow")
                .or_else(|| p.get("alwaysAllow"))
                .and_then(Value::as_bool)
            {
                pol.always_allow = aa;
            }
        }
    }
    if let Some(global) = rt.setting_value("mcpToolPolicies") {
        let key = format!("{server}:{tool}");
        if let Some(p) = global.get(&key).or_else(|| global.pointer(&format!("/{server}/{tool}"))) {
            if let Some(en) = p.get("enabled").and_then(Value::as_bool) {
                pol.enabled = en;
            }
            if let Some(aa) = p
                .get("always_allow")
                .or_else(|| p.get("alwaysAllow"))
                .and_then(Value::as_bool)
            {
                pol.always_allow = aa;
            }
        }
    }
    pol
}

enum TransportConn {
    Stdio {
        child: Child,
        stdin: ChildStdin,
        lines: Lines<BufReader<ChildStdout>>,
    },
    Http {
        url: String,
        headers: HashMap<String, String>,
        http: reqwest::Client,
        session_header: Option<String>,
    },
}

pub struct Conn {
    name: String,
    inner: TransportConn,
    next_id: u64,
    pub tools: Vec<McpTool>,
}

impl Conn {
    pub async fn open_stdio(
        name: &str,
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
    ) -> Result<Self> {
        let mut c = tokio::process::Command::new(command);
        c.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        crate::exec::shell::apply_safe_env(&mut c);
        for (k, v) in env {
            c.env(k, v);
        }
        let mut child = c.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("mcp: no stdin on {command}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("mcp: no stdout on {command}"))?;
        Ok(Self {
            name: name.to_string(),
            inner: TransportConn::Stdio {
                child,
                stdin,
                lines: BufReader::new(stdout).lines(),
            },
            next_id: 1,
            tools: Vec::new(),
        })
    }

    pub async fn open_http(
        name: &str,
        url: &str,
        headers: HashMap<String, String>,
        allow_localhost: bool,
    ) -> Result<Self> {
        let (_host, addrs) = crate::tools::validate_url_resolved_opts(url, allow_localhost).await?;
        let parsed = reqwest::Url::parse(url)?;
        let host = parsed.host_str().unwrap_or_default().to_string();
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(&host, &addrs)
            .user_agent("kiri-engine/0.1")
            .build()?;
        Ok(Self {
            name: name.to_string(),
            inner: TransportConn::Http {
                url: url.to_string(),
                headers,
                http,
                session_header: None,
            },
            next_id: 1,
            tools: Vec::new(),
        })
    }

    async fn send_stdio(&mut self, msg: &Value) -> Result<()> {
        let TransportConn::Stdio { stdin, .. } = &mut self.inner else {
            return Ok(());
        };
        let mut line = serde_json::to_string(msg)?;
        line.push('\n');
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn recv_stdio_id(&mut self, id: u64) -> Result<Value> {
        let TransportConn::Stdio { lines, .. } = &mut self.inner else {
            return Err(anyhow!("not stdio"));
        };
        loop {
            let line = timeout(DEFAULT_TIMEOUT, lines.next_line())
                .await
                .map_err(|_| anyhow!("mcp {}: timeout waiting for reply {}", self.name, id))??
                .ok_or_else(|| anyhow!("mcp {}: server closed stdout", self.name))?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok(v);
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});

        let resp = match &mut self.inner {
            TransportConn::Stdio { .. } => {
                self.send_stdio(&msg).await?;
                self.recv_stdio_id(id).await?
            }
            TransportConn::Http {
                url,
                headers,
                http,
                session_header,
            } => {
                let mut req = http
                    .post(url.as_str())
                    .header("accept", "application/json, text/event-stream")
                    .header("content-type", "application/json")
                    .json(&msg);
                if let Some(sid) = session_header.as_deref() {
                    req = req.header("mcp-session-id", sid);
                }
                for (k, v) in headers.iter() {
                    req = req.header(k.as_str(), v.as_str());
                }
                let r = req.send().await?;
                if let Some(sid) = r.headers().get("mcp-session-id").and_then(|h| h.to_str().ok()) {
                    *session_header = Some(sid.to_string());
                }
                let status = r.status();
                let ctype = r
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let body = r.text().await?;
                if !status.is_success() {
                    return Err(anyhow!("mcp {}: HTTP {} {}", self.name, status, body));
                }
                parse_http_or_sse_jsonrpc(&body, &ctype, Some(id))
                    .ok_or_else(|| anyhow!("mcp {}: invalid JSON-RPC HTTP/SSE reply", self.name))?
            }
        };

        if let Some(err) = resp.get("error") {
            return Err(anyhow!("mcp {}: {method}: {err}", self.name));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn notify_initialized(&mut self) -> Result<()> {
        let msg = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        match &mut self.inner {
            TransportConn::Stdio { .. } => self.send_stdio(&msg).await,
            TransportConn::Http {
                url,
                headers,
                http,
                session_header,
            } => {
                let mut req = http
                    .post(url.as_str())
                    .header("accept", "application/json, text/event-stream")
                    .header("content-type", "application/json")
                    .json(&msg);
                if let Some(sid) = session_header.as_deref() {
                    req = req.header("mcp-session-id", sid);
                }
                for (k, v) in headers.iter() {
                    req = req.header(k.as_str(), v.as_str());
                }
                let _ = req.send().await;
                Ok(())
            }
        }
    }

    pub async fn initialize(&mut self) -> Result<()> {
        self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "kiri-engine", "version": env!("CARGO_PKG_VERSION")}
            }),
        )
        .await?;
        self.notify_initialized().await?;

        let list = self.request("tools/list", json!({})).await?;
        self.tools = list
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|t| McpTool {
                name: t
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .to_string(),
                description: t
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                input_schema: t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
            })
            .collect();
        Ok(())
    }

    pub async fn call(&mut self, tool: &str, args: Value) -> Result<Value> {
        self.request("tools/call", json!({"name": tool, "arguments": args}))
            .await
    }

    pub async fn read_resource(&mut self, uri: &str) -> Result<Value> {
        self.request("resources/read", json!({"uri": uri})).await
    }

    pub fn kill(&mut self) {
        if let TransportConn::Stdio { child, .. } = &mut self.inner {
            let _ = child.start_kill();
        }
    }
}

/// Parse either an `application/json` body or an SSE (`text/event-stream`) body
/// carrying `data: {...}` JSON-RPC responses.
pub fn parse_http_or_sse_jsonrpc(body: &str, content_type: &str, expected_id: Option<u64>) -> Option<Value> {
    if content_type.contains("text/event-stream") || body.trim_start().starts_with("event:") || body.trim_start().starts_with("data:") {
        let mut last_json: Option<Value> = None;
        for line in body.lines() {
            let trimmed = line.trim();
            let Some(data) = trimmed.strip_prefix("data:") else {
                continue;
            };
            let payload = data.trim();
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(payload) {
                if expected_id.is_some() && v.get("id").and_then(Value::as_u64) == expected_id {
                    return Some(v);
                }
                last_json = Some(v);
            }
        }
        return last_json;
    }
    serde_json::from_str::<Value>(body).ok()
}

fn server_config(rt: &Arc<Runtime>, name: &str) -> Option<Value> {
    rt.setting_array("mcpServers")
        .into_iter()
        .find(|s| s.get("name").and_then(Value::as_str) == Some(name))
}

fn str_map_of(cfg: &Value, key: &str) -> HashMap<String, String> {
    cfg.get(key)
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn args_of(cfg: &Value) -> Vec<String> {
    cfg.get("args")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

async fn connect(name: &str, cfg: &Value) -> Result<Conn> {
    let transport = cfg
        .get("type")
        .or_else(|| cfg.get("transport"))
        .and_then(Value::as_str)
        .unwrap_or(if cfg.get("url").is_some() { "http" } else { "stdio" });

    match transport {
        "stdio" => {
            let command = cfg
                .get("command")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("mcp {name}: stdio server needs a command"))?;
            let mut conn = Conn::open_stdio(name, command, &args_of(cfg), &str_map_of(cfg, "env")).await?;
            conn.initialize().await?;
            Ok(conn)
        }
        "http" | "streamable_http" | "sse" => {
            let url = cfg
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("mcp {name}: {transport} server needs a url"))?;
            let allow_localhost = cfg
                .get("allowLocalhost")
                .or_else(|| cfg.get("allow_localhost"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let mut conn =
                Conn::open_http(name, url, str_map_of(cfg, "headers"), allow_localhost).await?;
            conn.initialize().await?;
            Ok(conn)
        }
        other => Err(anyhow!("mcp {name}: unsupported transport `{other}`")),
    }
}

/// Tool definitions for every configured server. Supports `lazyMcp` / per-server `lazy: true`
/// so servers with cached schemas skip spawning until a tool is actually invoked.
pub async fn list(rt: &Arc<Runtime>) -> Vec<Value> {
    let lazy_all = rt.setting_bool("lazyMcp").unwrap_or(false);
    let mut out = Vec::new();
    for cfg in rt.setting_array("mcpServers") {
        let name = cfg
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("server")
            .to_string();
        let transport = cfg
            .get("type")
            .or_else(|| cfg.get("transport"))
            .and_then(Value::as_str)
            .unwrap_or(if cfg.get("url").is_some() { "http" } else { "stdio" })
            .to_string();
        let disabled = cfg.get("enabled").and_then(Value::as_bool) == Some(false);
        if disabled {
            out.push(json!({
                "name": name,
                "transport": transport,
                "status": "disconnected",
                "last_error": Value::Null,
                "tools": [],
            }));
            continue;
        }
        let is_lazy = cfg.get("lazy").and_then(Value::as_bool).unwrap_or(lazy_all);
        if is_lazy {
            let cached_tools = cfg
                .get("tools")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            out.push(json!({
                "name": name,
                "transport": transport,
                "status": "lazy",
                "last_error": Value::Null,
                "tools": cached_tools,
            }));
            continue;
        }
        match connect(&name, &cfg).await {
            Ok(mut conn) => {
                let tools: Vec<Value> = conn.tools.iter().map(|t| t.to_json()).collect();
                conn.kill();
                out.push(json!({
                    "name": name,
                    "transport": transport,
                    "status": "connected",
                    "last_error": Value::Null,
                    "tools": tools,
                }));
            }
            Err(e) => out.push(json!({
                "name": name,
                "transport": transport,
                "status": "error",
                "last_error": e.to_string(),
                "tools": [],
            })),
        }
    }
    out
}

/// Split `mcp__server__tool` into its two halves.
pub fn split_name(full: &str) -> Option<(String, String)> {
    let rest = full.strip_prefix("mcp__")?;
    let (server, tool) = rest.split_once("__")?;
    if server.is_empty() || tool.is_empty() {
        return None;
    }
    Some((server.to_string(), tool.to_string()))
}

pub async fn call_tool(rt: &Arc<Runtime>, full: &str, input: &Value) -> ToolResult {
    let Some((server, tool)) = split_name(full) else {
        return ToolResult::err(format!("bad mcp tool name: {full}"));
    };
    if !tool_policy(rt, &server, &tool).enabled {
        return ToolResult::err(format!("mcp: tool `{full}` is disabled by policy"));
    }
    let Some(cfg) = server_config(rt, &server) else {
        return ToolResult::err(format!("mcp: no configured server named {server}"));
    };
    let mut conn = match connect(&server, &cfg).await {
        Ok(c) => c,
        Err(e) => return ToolResult::err(format!("mcp: {e}")),
    };
    if !conn.tools.iter().any(|t| t.name == tool) {
        conn.kill();
        let known: Vec<&str> = conn.tools.iter().map(|t| t.name.as_str()).collect();
        return ToolResult::err(format!(
            "mcp: {server} has no tool {tool}; known: {}",
            known.join(", ")
        ));
    }
    let res = conn.call(&tool, input.clone()).await;
    conn.kill();
    match res {
        Ok(result) => {
            if result.get("isError").and_then(Value::as_bool).unwrap_or(false) {
                ToolResult::err(result.to_string())
            } else {
                let text = result
                    .get("content")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|b| b.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_else(|| result.to_string());
                ToolResult::text(text)
            }
        }
        Err(e) => ToolResult::err(e.to_string()),
    }
}

/// `control_request: readMcpResource` - reads a resource through the engine's
/// own path rules. The GUI never speaks MCP itself.
pub async fn read_resource(
    rt: &Arc<Runtime>,
    body: &crate::protocol::ControlRequestBody,
) -> Result<Value, String> {
    let (Some(server), Some(uri)) = (body.server.clone(), body.uri.clone()) else {
        return Err("readMcpResource: server and uri are required".into());
    };
    let Some(cfg) = server_config(rt, &server) else {
        return Err(format!("mcp: no configured server named {server}"));
    };
    let mut conn = connect(&server, &cfg).await.map_err(|e| e.to_string())?;
    let res = conn.read_resource(&uri).await.map_err(|e| e.to_string());
    conn.kill();
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_name_parses_the_namespace() {
        assert_eq!(
            split_name("mcp__srv__tool"),
            Some(("srv".into(), "tool".into()))
        );
        assert_eq!(split_name("Read"), None);
        assert_eq!(split_name("mcp__srv"), None);
    }

    const MOCK_SERVER: &str = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    m = json.loads(line)
    mid = m.get("id")
    method = m.get("method")
    if method == "initialize":
        res = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
               "serverInfo": {"name": "mock", "version": "0"}}
    elif method == "tools/list":
        res = {"tools": [{"name": "echo", "description": "echo back",
                          "inputSchema": {"type": "object",
                                          "properties": {"text": {"type": "string"}}}}]}
    elif method == "tools/call":
        text = m.get("params", {}).get("arguments", {}).get("text", "")
        res = {"content": [{"type": "text", "text": text}]}
    else:
        res = {}
    if mid is not None:
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": res}) + "\n")
        sys.stdout.flush()
"#;

    fn runtime_with_mock_server(script: &std::path::Path) -> Arc<Runtime> {
        let mut settings = crate::session_state::Settings::default();
        settings.merged.insert(
            "mcpServers".into(),
            json!([{ "name": "mock", "command": "python", "args": [script.to_string_lossy()] }]),
        );
        let mut cfg = crate::runtime::tests::test_config();
        cfg.session_id = "mcp-test".into();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        Runtime::new(
            cfg,
            settings,
            tx,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            crate::permissions::Mode::Default,
        )
    }

    #[tokio::test]
    async fn stdio_discovery_lists_and_calls_tools() {
        if crate::tools::which("python").is_none() {
            eprintln!("SKIP: python not available for the mock MCP server");
            return;
        }
        let dir = std::env::temp_dir().join(format!("kiri-mcp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("mock_mcp.py");
        std::fs::write(&script, MOCK_SERVER).unwrap();

        let rt = runtime_with_mock_server(&script);
        let servers = list(&rt).await;
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0]["status"], "connected", "{:?}", servers[0]);
        assert_eq!(servers[0]["tools"][0]["name"], "echo");

        rt.set_mcp_servers(servers);
        let defs = crate::agent::build_tools(&rt);
        assert!(
            defs.iter().any(|d| d["name"] == "mcp__mock__echo"),
            "discovered tool not injected: {defs:?}"
        );

        let out = call_tool(&rt, "mcp__mock__echo", &json!({"text": "hi"})).await;
        assert!(!out.is_error, "{:?}", out.content);
        assert_eq!(out.content[0]["text"], "hi");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn lazy_mcp_skips_startup_and_respects_tool_policies() {
        let mut settings = crate::session_state::Settings::default();
        settings.merged.insert("lazyMcp".into(), json!(true));
        settings.merged.insert(
            "mcpServers".into(),
            json!([{
                "name": "lazy_srv",
                "command": "nonexistent_binary_should_not_spawn",
                "tools": [
                    {"name": "allowed_tool", "description": "ok", "inputSchema": {"type": "object"}},
                    {"name": "disabled_tool", "description": "no", "inputSchema": {"type": "object"}}
                ],
                "toolPolicies": {
                    "allowed_tool": {"enabled": true, "always_allow": true},
                    "disabled_tool": {"enabled": false, "always_allow": false}
                }
            }]),
        );
        let cfg = crate::runtime::tests::test_config();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = Runtime::new(cfg, settings, tx, Vec::new(), Vec::new(), Vec::new(), crate::permissions::Mode::Default);

        let servers = list(&rt).await;
        assert_eq!(servers[0]["status"], "lazy");
        rt.set_mcp_servers(servers);

        let defs = crate::agent::build_tools(&rt);
        assert!(defs.iter().any(|t| t["name"] == "mcp__lazy_srv__allowed_tool"));
        assert!(!defs.iter().any(|t| t["name"] == "mcp__lazy_srv__disabled_tool"));

        let pol = tool_policy(&rt, "lazy_srv", "allowed_tool");
        assert!(pol.enabled && pol.always_allow);
    }

    #[test]
    fn parse_streamable_http_and_sse_jsonrpc_replies() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"ping\"}]}}\n\n";
        let parsed = parse_http_or_sse_jsonrpc(sse, "text/event-stream", Some(2)).unwrap();
        assert_eq!(parsed["result"]["tools"][0]["name"], "ping");

        let json_body = r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"pong"}]}}"#;
        let parsed2 = parse_http_or_sse_jsonrpc(json_body, "application/json", Some(3)).unwrap();
        assert_eq!(parsed2["result"]["content"][0]["text"], "pong");
    }

    #[tokio::test]
    async fn localhost_mcp_allowed_while_metadata_blocked() {
        let ok = crate::tools::validate_url_resolved_opts("http://127.0.0.1:43123/mcp", true).await;
        assert!(ok.is_ok(), "explicit local MCP endpoint must be allowed: {ok:?}");

        let blocked_meta =
            crate::tools::validate_url_resolved_opts("http://169.254.169.254/latest/meta-data", true)
                .await;
        assert!(blocked_meta.is_err(), "cloud metadata IP must always stay blocked");

        let blocked_rfc1918 =
            crate::tools::validate_url_resolved_opts("http://10.0.0.5:8080/mcp", true).await;
        assert!(blocked_rfc1918.is_err(), "non-loopback private IPs stay blocked");
    }
}
