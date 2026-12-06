//! OpenAI-compatible transport.
//!
//! kiri's engine speaks one internal dialect: the request body and the `Delta`
//! stream are Anthropic-shaped, and every other module depends on that. This
//! module is the only place that knows a second wire format exists, so adding a
//! provider never touches the agent loop.
//!
//! The translation is deliberately lossy in one direction and honest about it:
//!
//! * Requests go out as `/chat/completions` with `stream: true` and
//!   `stream_options.include_usage`.
//! * Tool definitions become `{"type":"function","function":{...}}` and
//!   `tool_use` history blocks become `tool_calls`; `tool_result` blocks become
//!   `role: "tool"` messages.
//! * Responses are re-assembled into Anthropic `content` blocks (`text`,
//!   `thinking`, `tool_use`) so the reducer, the transcript and the cost
//!   accounting never learn which vendor answered.
//!
//! Anything the target does not support (`output_config.effort`, cache token
//! counts, `thinking` blocks) is dropped rather than guessed at. A gateway that
//! ignores unknown fields is the normal case; one that rejects them gets a
//! clean 4xx, not a corrupted stream.

use serde_json::{json, Value};
use futures_util::StreamExt;

use crate::api::{clip, Client, Completed, Delta, ProviderKind, Usage, E};

/// Translate an Anthropic-shaped request into an OpenAI chat-completions body.
///
/// Pure and total: every input produces a body, so this is unit-testable
/// without a socket.
pub(crate) fn to_openai_request(req: &Value) -> Value {
    let model = req
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let mut messages: Vec<Value> = Vec::new();

    // Anthropic carries the system prompt out of band; OpenAI wants it as the
    // first message. Arrays of text blocks are flattened to one string.
    if let Some(system) = req.get("system") {
        if let Some(text) = system_text(system) {
            if !text.is_empty() {
                messages.push(json!({"role": "system", "content": text}));
            }
        }
    }

    if let Some(history) = req.get("messages").and_then(Value::as_array) {
        for msg in history {
            translate_message(msg, &mut messages);
        }
    }

    let mut body = json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "stream_options": {"include_usage": true},
    });

    // max_tokens is optional on OpenAI but honoured by most gateways.
    if let Some(max) = req.get("max_tokens").and_then(Value::as_u64) {
        body["max_tokens"] = json!(max);
    }

    if let Some(tools) = req.get("tools").and_then(Value::as_array) {
        let translated: Vec<Value> = tools
            .iter()
            .filter_map(|t| {
                let name = t.get("name").and_then(Value::as_str)?;
                let description = t.get("description").and_then(Value::as_str).unwrap_or("");
                let input = t.get("input_schema").cloned().unwrap_or_else(|| json!({}));
                Some(json!({
                    "type": "function",
                    "function": {
                        "name": name,
                        "description": description,
                        "parameters": input,
                    }
                }))
            })
            .collect();
        if !translated.is_empty() {
            body["tools"] = Value::Array(translated);
        }
    }

    if let Some(choice) = req.get("tool_choice") {
        if let Some(name) = choice.pointer("/name").and_then(Value::as_str) {
            body["tool_choice"] = json!({"type": "function", "function": {"name": name}});
        }
    }

    body
}

/// Flatten Anthropic's `system` (string or array of text blocks) into a string.
fn system_text(system: &Value) -> Option<String> {
    if let Some(s) = system.as_str() {
        return Some(s.to_string());
    }
    let blocks = system.as_array()?;
    let mut out = String::new();
    for block in blocks {
        if let Some(text) = block.get("text").and_then(Value::as_str) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text);
        }
    }
    Some(out)
}

/// Translate one Anthropic message into zero or more OpenAI messages.
///
/// One Anthropic turn can hold several `tool_result` blocks, and OpenAI models
/// require each result to be its own `role: "tool"` message — hence the fan-out.
fn translate_message(msg: &Value, out: &mut Vec<Value>) {
    let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
    let content = msg.get("content").cloned().unwrap_or(Value::Null);

    match &content {
        Value::String(text) => {
            out.push(json!({"role": role, "content": text}));
        }
        Value::Array(blocks) => {
            let mut text_parts: Vec<String> = Vec::new();
            let mut image_parts: Vec<Value> = Vec::new();
            let mut tool_calls: Vec<Value> = Vec::new();
            let mut tool_results: Vec<Value> = Vec::new();
            let mut reasoning = String::new();

            for block in blocks {
                match block.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text" => {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            text_parts.push(text.to_string());
                        }
                    }
                    "image_blob" => {
                        let sha = block.get("sha256").and_then(Value::as_str).unwrap_or("");
                        let mime = block
                            .get("mime_type")
                            .and_then(Value::as_str)
                            .unwrap_or("image/png");
                        if let Some(bytes) = crate::api::resolve_image_blob_bytes(sha) {
                            use base64::Engine as _;
                            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                            image_parts.push(json!({
                                "type": "image_url",
                                "image_url": {"url": format!("data:{mime};base64,{b64}")},
                            }));
                        }
                    }
                    "image" => {
                        if let (Some(mime), Some(data)) = (
                            block.pointer("/source/media_type").and_then(Value::as_str),
                            block.pointer("/source/data").and_then(Value::as_str),
                        ) {
                            image_parts.push(json!({
                                "type": "image_url",
                                "image_url": {"url": format!("data:{mime};base64,{data}")},
                            }));
                        }
                    }
                    "thinking" => {
                        if let Some(text) = block.get("thinking").and_then(Value::as_str) {
                            reasoning.push_str(text);
                        }
                    }
                    "tool_use" => {
                        let id = block.get("id").and_then(Value::as_str).unwrap_or("");
                        let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                        let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                        tool_calls.push(json!({
                            "id": id,
                            "type": "function",
                            "function": {
                                "name": name,
                                "arguments": input.to_string(),
                            }
                        }));
                    }
                    "tool_result" => {
                        let id = block
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let text = flatten_result(block.get("content"));
                        tool_results.push(json!({
                            "role": "tool",
                            "tool_call_id": id,
                            "content": text,
                        }));
                    }
                    _ => {}
                }
            }

            // An assistant turn that called tools must carry `tool_calls`; the
            // text it produced alongside them is optional.
            if !tool_calls.is_empty() {
                let mut message = json!({"role": "assistant", "tool_calls": tool_calls});
                let text = text_parts.join("\n");
                if !text.is_empty() {
                    message["content"] = json!(text);
                }
                if !reasoning.is_empty() {
                    message["reasoning_content"] = json!(reasoning);
                }
                out.push(message);
            } else if !image_parts.is_empty() {
                let mut parts: Vec<Value> = Vec::new();
                let text = text_parts.join("\n");
                if !text.is_empty() {
                    parts.push(json!({"type": "text", "text": text}));
                }
                parts.extend(image_parts);
                out.push(json!({"role": role, "content": parts}));
            } else if !text_parts.is_empty() || !reasoning.is_empty() {
                let mut message = json!({"role": role, "content": text_parts.join("\n")});
                if !reasoning.is_empty() {
                    message["reasoning_content"] = json!(reasoning);
                }
                out.push(message);
            }

            // Results always follow the assistant turn that asked for them.
            out.extend(tool_results);
        }
        Value::Null => {}
        other => {
            out.push(json!({"role": role, "content": other.to_string()}));
        }
    }
}

/// A tool_result's content is either a string or an array of blocks.
fn flatten_result(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    let Some(blocks) = content.as_array() else {
        return content.to_string();
    };
    let mut out = String::new();
    for block in blocks {
        if let Some(text) = block.get("text").and_then(Value::as_str) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text);
        }
    }
    out
}

/// Accumulates one streamed OpenAI response into Anthropic-shaped state.
///
/// Extracted from the transport loop so the mapping is testable by feeding it
/// parsed chunks directly — no HTTP, no async.
#[derive(Default)]
pub(crate) struct Assembler {
    pub id: Option<String>,
    pub model: String,
    pub usage: Usage,
    pub stop_reason: Option<String>,
    text: String,
    reasoning: String,
    /// tool_call index -> (id, name, arguments-so-far)
    tool_calls: Vec<(String, String, String)>,
    /// tool_call indices that already emitted a BlockStart
    started_tools: std::collections::HashSet<usize>,
    /// Anthropic block index -> what this block is
    blocks: Vec<Value>,
}

impl Assembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one `data:` payload. Returns the deltas the caller should emit.
    ///
    /// Unknown fields and unknown chunk shapes are ignored: gateways vary, and
    /// a chunk we do not model must not abort a working stream.
    pub fn push(&mut self, chunk: &Value) -> Vec<Delta> {
        let mut deltas = Vec::new();

        if self.id.is_none() {
            self.id = chunk.get("id").and_then(Value::as_str).map(str::to_string);
        }
        if self.model.is_empty() {
            if let Some(model) = chunk.get("model").and_then(Value::as_str) {
                self.model = model.to_string();
            }
        }

        if let Some(usage) = chunk.get("usage").filter(|u| !u.is_null()) {
            self.usage = openai_usage(usage);
            deltas.push(Delta::MessageDelta {
                stop_reason: None,
                usage: self.usage.clone(),
            });
        }

        let Some(choice) = chunk.get("choices").and_then(|c| c.get(0)) else {
            return deltas;
        };

        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.stop_reason = Some(match reason {
                "tool_calls" => "tool_use".to_string(),
                "length" => "max_tokens".to_string(),
                other => other.to_string(),
            });
        }

        let delta = choice.get("delta").cloned().unwrap_or(Value::Null);

        // Reasoning models emit a separate channel; keep it as a thinking block
        // so the transcript can render it the same way for every provider.
        if let Some(text) = delta
            .get("reasoning_content")
            .or_else(|| delta.get("reasoning"))
            .and_then(Value::as_str)
        {
            if self.reasoning.is_empty() {
                let index = self.blocks.len() as u64;
                self.blocks.push(json!({"type": "thinking", "thinking": ""}));
                deltas.push(Delta::BlockStart {
                    index,
                    block: json!({"type": "thinking", "thinking": ""}),
                });
            }
            self.reasoning.push_str(text);
            let index = (self.blocks.len() - 1) as u64;
            deltas.push(Delta::BlockDelta {
                index,
                delta: json!({"type": "thinking_delta", "thinking": text}),
            });
        }

        if let Some(text) = delta.get("content").and_then(Value::as_str) {
            if !text.is_empty() {
                if self.text.is_empty() {
                    let index = self.blocks.len() as u64;
                    self.blocks.push(json!({"type": "text", "text": ""}));
                    deltas.push(Delta::BlockStart {
                        index,
                        block: json!({"type": "text", "text": ""}),
                    });
                }
                self.text.push_str(text);
                let index = (self.blocks.len() - 1) as u64;
                deltas.push(Delta::BlockDelta {
                    index,
                    delta: json!({"type": "text_delta", "text": text}),
                });
            }
        }

        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                while self.tool_calls.len() <= index {
                    self.tool_calls.push((String::new(), String::new(), String::new()));
                }
                let slot = &mut self.tool_calls[index];
                if let Some(id) = call.get("id").and_then(Value::as_str) {
                    slot.0 = id.to_string();
                }
                if let Some(name) = call.pointer("/function/name").and_then(Value::as_str) {
                    slot.1.push_str(name);
                }
                if let Some(args) = call.pointer("/function/arguments").and_then(Value::as_str) {
                    slot.2.push_str(args);
                }

                // Emit a BlockStart the first time this tool call appears so the
                // UI can show the tool name before its arguments finish.
                let block_index = (self.blocks.len() + index) as u64;
                if self.started_tools.insert(index) {
                    deltas.push(Delta::BlockStart {
                        index: block_index,
                        block: json!({
                            "type": "tool_use",
                            "id": slot.0,
                            "name": slot.1,
                            "input": {},
                        }),
                    });
                }
                deltas.push(Delta::BlockDelta {
                    index: block_index,
                    delta: json!({
                        "type": "input_json_delta",
                        "partial_json": call
                            .pointer("/function/arguments")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    }),
                });
            }
        }

        deltas
    }

    /// Close the turn: materialise content blocks and stop deltas.
    pub fn finish(mut self) -> (Vec<Delta>, Completed) {
        let mut deltas = Vec::new();
        let mut content: Vec<Value> = Vec::new();

        for block in std::mem::take(&mut self.blocks) {
            content.push(block);
        }

        // Rebuild the finished blocks with their accumulated bodies.
        for block in content.iter_mut() {
            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => block["text"] = json!(self.text),
                "thinking" => block["thinking"] = json!(self.reasoning),
                _ => {}
            }
        }

        for (id, name, raw) in std::mem::take(&mut self.tool_calls) {
            let input: Value = if raw.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&raw).unwrap_or_else(|_| json!({"_raw": clip(&raw, 2000)}))
            };
            content.push(json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": input,
            }));
        }

        for index in 0..content.len() as u64 {
            deltas.push(Delta::BlockStop { index });
        }

        let stop_reason = self.stop_reason.clone().or_else(|| {
            if content
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
            {
                Some("tool_use".to_string())
            } else {
                Some("end_turn".to_string())
            }
        });

        deltas.push(Delta::MessageDelta {
            stop_reason: stop_reason.clone(),
            usage: self.usage.clone(),
        });

        let completed = Completed {
            id: self.id.clone(),
            model: self.model.clone(),
            content,
            stop_reason,
            usage: self.usage.clone(),
            text: self.text.clone(),
        };
        (deltas, completed)
    }
}

/// OpenAI reports `prompt_tokens` / `completion_tokens`, and compatible
/// gateways may additionally report cache hits. Map onto Anthropic's shape so
/// the cost model keeps working unchanged.
fn openai_usage(usage: &Value) -> Usage {
    let cached = usage
        .pointer("/prompt_tokens_details/cached_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let prompt = usage
        .get("prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Usage {
        // Anthropic counts cache reads outside input_tokens; OpenAI includes
        // them. Subtracting keeps `total()` comparable across providers.
        input_tokens: prompt.saturating_sub(cached),
        cache_read_input_tokens: cached,
        cache_creation_input_tokens: 0,
        output_tokens: usage
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

/// One non-streaming usage probe, used by the host's "test connection" button.
///
/// Returns the HTTP status and a clipped message; never the key.
pub(crate) async fn probe(
    client: &Client,
    model: &str,
) -> (bool, Option<u16>, String) {
    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": "ping"}],
        "max_tokens": 1,
        "stream": false,
    });
    let (path, auth_header, auth_value) = match client.kind() {
        ProviderKind::OpenAi => (
            "/chat/completions",
            "authorization",
            format!("Bearer {}", client.api_key.expose()),
        ),
        ProviderKind::Anthropic => (
            "/v1/messages",
            "x-api-key",
            client.api_key.expose().to_string(),
        ),
    };
    let mut req = client
        .http
        .post(format!("{}{}", client.base, path))
        .header(auth_header, auth_value)
        .header("content-type", "application/json");
    if client.kind() == ProviderKind::Anthropic {
        req = req.header("anthropic-version", crate::api::ANTHROPIC_VERSION);
    }
    match req.json(&body).send().await {
        Ok(resp) => {
            let status = resp.status();
            let ok = status.is_success();
            let text = resp.text().await.unwrap_or_default();
            (ok, Some(status.as_u16()), clip(&text, 300))
        }
        Err(e) => (false, None, clip(&format!("{e}"), 300)),
    }
}

/// The streaming transport. Called from `Client::try_stream`.
pub(crate) async fn try_stream_openai(
    client: &Client,
    req: &Value,
    on_event: &mut (dyn FnMut(Delta) -> anyhow::Result<()> + Send),
) -> std::result::Result<Completed, E> {
    let body = to_openai_request(req);

    let resp = client
        .http
        .post(format!("{}/chat/completions", client.base))
        .header("authorization", format!("Bearer {}", client.api_key.expose()))
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| E::Fatal(format!("api_network_error: {e}")))?;

    let resp = client.classify_response(resp).await?;

    let mut assembler = Assembler::new();
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();

    while let Some(chunk) = stream.next().await {
        if client
            .cancelled
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(E::Fatal("interrupted: stream cancelled by the GUI".into()));
        }
        let chunk = chunk.map_err(|e| E::Fatal(format!("api_stream_error: {e}")))?;
        buf.extend_from_slice(&chunk);

        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let raw_line: Vec<u8> = buf.drain(..=pos).collect();
            let line_str = String::from_utf8_lossy(&raw_line[..raw_line.len() - 1]);
            let line = line_str.trim_end_matches('\r').to_string();
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            if data == "[DONE]" {
                continue;
            }
            let Ok(chunk) = serde_json::from_str::<Value>(data) else {
                // A malformed keep-alive or vendor extension must not kill a
                // stream that is otherwise delivering tokens.
                continue;
            };
            if let Some(err) = chunk.get("error") {
                return Err(E::Fatal(format!(
                    "api_stream_error: {}",
                    clip(&err.to_string(), 1000)
                )));
            }
            for delta in assembler.push(&chunk) {
                on_event(delta)?;
            }
        }
    }

    let (deltas, completed) = assembler.finish();
    for delta in deltas {
        on_event(delta)?;
    }
    Ok(completed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anthropic_request() -> Value {
        json!({
            "model": "gpt-5.1",
            "max_tokens": 100,
            "system": "you are kiri",
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": [
                    {"type": "text", "text": "reading"},
                    {"type": "tool_use", "id": "t1", "name": "Read", "input": {"path": "a.txt"}},
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": "file body"},
                ]},
            ],
            "tools": [{
                "name": "Read",
                "description": "read a file",
                "input_schema": {"type": "object", "properties": {"path": {"type": "string"}}},
            }],
        })
    }

    #[test]
    fn request_puts_system_first_and_flattens_tools() {
        let body = to_openai_request(&anthropic_request());
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "you are kiri");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "hi");
        assert_eq!(body["stream"], true);
        assert_eq!(body["max_tokens"], 100);
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "Read");
        // `effort` is Anthropic-only and must not leak into the body.
        assert!(body.get("output_config").is_none());
    }

    #[test]
    fn assistant_tool_use_becomes_tool_calls_and_result_becomes_tool_role() {
        let body = to_openai_request(&anthropic_request());
        let messages = body["messages"].as_array().unwrap();
        let assistant = messages
            .iter()
            .find(|m| m["role"] == "assistant")
            .expect("assistant turn");
        assert_eq!(assistant["tool_calls"][0]["id"], "t1");
        assert_eq!(assistant["tool_calls"][0]["function"]["name"], "Read");
        assert_eq!(
            assistant["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"a.txt\"}"
        );
        let tool = messages
            .iter()
            .find(|m| m["role"] == "tool")
            .expect("tool result");
        assert_eq!(tool["tool_call_id"], "t1");
        assert_eq!(tool["content"], "file body");
    }

    #[test]
    fn text_deltas_assemble_into_one_block() {
        let mut a = Assembler::new();
        a.push(&json!({
            "id": "c1",
            "model": "gpt-5.1",
            "choices": [{"delta": {"content": "Hel"}}],
        }));
        a.push(&json!({
            "choices": [{"delta": {"content": "lo"}, "finish_reason": "stop"}],
        }));
        let (deltas, completed) = a.finish();
        assert!(deltas.iter().any(|d| matches!(d, Delta::BlockStop { .. })));
        assert_eq!(completed.text, "Hello");
        assert_eq!(completed.content.len(), 1);
        assert_eq!(completed.content[0]["type"], "text");
        assert_eq!(completed.content[0]["text"], "Hello");
        assert_eq!(completed.stop_reason.as_deref(), Some("stop"));
    }

    #[test]
    fn tool_call_arguments_assemble_into_one_tool_use_block() {
        let mut a = Assembler::new();
        a.push(&json!({
            "choices": [{"delta": {"tool_calls": [{
                "index": 0,
                "id": "call_1",
                "function": {"name": "Read", "arguments": "{\"pa"},
            }]}}],
        }));
        a.push(&json!({
            "choices": [{"delta": {"tool_calls": [{
                "index": 0,
                "function": {"arguments": "th\":\"a.txt\"}"},
            }]}, "finish_reason": "tool_calls"}],
        }));
        let (_, completed) = a.finish();
        let tool = completed
            .content
            .iter()
            .find(|b| b["type"] == "tool_use")
            .expect("tool_use block");
        assert_eq!(tool["id"], "call_1");
        assert_eq!(tool["name"], "Read");
        assert_eq!(tool["input"]["path"], "a.txt");
        // `tool_calls` must map onto Anthropic's `tool_use` stop reason.
        assert_eq!(completed.stop_reason.as_deref(), Some("tool_use"));
    }

    #[test]
    fn usage_maps_cache_tokens_without_double_counting() {
        let mut a = Assembler::new();
        a.push(&json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 7,
                "prompt_tokens_details": {"cached_tokens": 40},
            },
            "choices": [],
        }));
        let (_, completed) = a.finish();
        assert_eq!(completed.usage.input_tokens, 60);
        assert_eq!(completed.usage.cache_read_input_tokens, 40);
        assert_eq!(completed.usage.output_tokens, 7);
        assert_eq!(completed.usage.total(), 107);
    }

    #[test]
    fn malformed_tool_arguments_do_not_lose_the_turn() {
        let mut a = Assembler::new();
        a.push(&json!({
            "choices": [{"delta": {"tool_calls": [{
                "index": 0,
                "id": "c",
                "function": {"name": "Read", "arguments": "{not json"},
            }]}}],
        }));
        let (_, completed) = a.finish();
        let tool = completed
            .content
            .iter()
            .find(|b| b["type"] == "tool_use")
            .expect("tool_use block");
        // The call survives with its raw payload so the user sees the failure
        // instead of an empty tool call.
        assert_eq!(tool["input"]["_raw"], "{not json");
    }

    #[test]
    fn to_openai_request_strips_all_cache_control_metadata() {
        let rt = crate::runtime::tests::test_runtime();
        let req = json!({
            "model": "gpt-4o",
            "system": crate::agent::build_system_blocks(&rt),
            "tools": crate::agent::build_tools_cached(&rt),
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi", "cache_control": {"type": "ephemeral"}}]}],
        });
        let translated = to_openai_request(&req);
        let serialized = serde_json::to_string(&translated).unwrap();
        assert!(
            !serialized.contains("cache_control"),
            "OpenAI payload must strip all cache_control metadata: {serialized}"
        );
    }
}
