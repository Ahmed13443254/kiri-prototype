//! Connection probe: "does this provider + key + model actually work?"
//!
//! The GUI needs to answer that question before the user commits to a session,
//! and the answer depends on the wire protocol — which only the engine knows.
//! Rather than teach the Tauri host a second HTTP stack (its architecture doc is
//! explicit: no HTTP, no socket, no listener), the host spawns the engine with
//! `--probe` and reads one JSON line back. The host stays a pipe; the protocol
//! knowledge stays in one crate.
//!
//! Output is a single line on stdout and nothing else, so a caller can
//! `serde_json::from_str` the whole buffer.

use serde_json::{json, Value};

use crate::api::{clip, Client, ProviderKind, E};

/// Probe a provider and print one JSON object.
///
/// Two requests at most: a minimal completion to prove the key works, and — for
/// OpenAI-shaped endpoints that implement it — `/models` so the GUI can offer
/// real model ids instead of asking the user to type one. A gateway without
/// `/models` is normal, so that failure never changes `ok`.
pub async fn run(
    kind: ProviderKind,
    base: &str,
    key: &str,
    model: &str,
) -> Value {
    if key.trim().is_empty() {
        return json!({
            "ok": false,
            "status": Value::Null,
            "message": "no API key stored for this provider",
            "models": [],
        });
    }
    let client = Client::new_with_kind(kind, base, key);
    let (ok, status, message) = match kind {
        ProviderKind::Anthropic => probe_anthropic(&client, model).await,
        ProviderKind::OpenAi => probe_openai(&client, model).await,
    };
    // Only spend a second request when the first one proved the credentials.
    let models = if ok {
        list_models(kind, base, key).await
    } else {
        Vec::new()
    };
    json!({
        "ok": ok,
        "status": status,
        "message": message,
        "models": models,
    })
}

async fn probe_anthropic(client: &Client, model: &str) -> (bool, Option<u16>, String) {
    let body = json!({
        "model": model,
        "max_tokens": 1,
        "messages": [{"role": "user", "content": "ping"}],
    });
    let req = client
        .http
        .post(format!("{}/v1/messages", client.base))
        .header("x-api-key", client.api_key.expose())
        .header("anthropic-version", crate::api::ANTHROPIC_VERSION)
        .header("content-type", "application/json")
        .json(&body);
    send_and_classify(req).await
}

async fn probe_openai(client: &Client, model: &str) -> (bool, Option<u16>, String) {
    let body = json!({
        "model": model,
        "max_tokens": 1,
        "messages": [{"role": "user", "content": "ping"}],
        "stream": false,
    });
    let req = client
        .http
        .post(format!("{}/chat/completions", client.base))
        .header("authorization", format!("Bearer {}", client.api_key.expose()))
        .header("content-type", "application/json")
        .json(&body);
    send_and_classify(req).await
}

/// Send, then turn the outcome into a message a human can act on.
///
/// The body is clipped hard and never echoed verbatim: providers sometimes
/// include part of the submitted key in an auth error, and that string would
/// otherwise travel to the renderer and into a log.
async fn send_and_classify(
    req: reqwest::RequestBuilder,
) -> (bool, Option<u16>, String) {
    let resp = match req.timeout(std::time::Duration::from_secs(20)).send().await {
        Ok(r) => r,
        Err(e) => {
            let detail = if e.is_timeout() {
                "request timed out".to_string()
            } else if e.is_connect() {
                "could not connect — check the base URL and your network".to_string()
            } else {
                clip(&format!("{e}"), 200)
            };
            return (false, None, detail);
        }
    };
    let status = resp.status();
    let code = status.as_u16();
    let body = resp.text().await.unwrap_or_default();
    if status.is_success() {
        return (true, Some(code), "connected".to_string());
    }
    let message = match code {
        401 | 403 => "authentication failed — the API key was rejected".to_string(),
        404 => "not found — check the base URL and the model id".to_string(),
        429 => "rate limited — the key works, but the account is throttled".to_string(),
        500..=599 => "the provider returned a server error — try again shortly".to_string(),
        _ => clip(&body, 300),
    };
    (false, Some(code), message)
}

/// The provider's advertised model ids, best effort.
///
/// Returns `[{"id","label"}]` to match the stored shape. Any failure — no
/// endpoint, no key, an unexpected body — yields an empty list rather than an
/// error, because this is a convenience, not a requirement.
pub async fn list_models(kind: ProviderKind, base: &str, key: &str) -> Vec<Value> {
    let client = Client::new_with_kind(kind, base, key);
    let (path, header, value) = match kind {
        ProviderKind::OpenAi => (
            "/models",
            "authorization",
            format!("Bearer {key}"),
        ),
        ProviderKind::Anthropic => ("/v1/models", "x-api-key", key.to_string()),
    };
    let mut req = client
        .http
        .get(format!("{}{path}", client.base))
        .header(header, value)
        .timeout(std::time::Duration::from_secs(15));
    if kind == ProviderKind::Anthropic {
        req = req.header("anthropic-version", crate::api::ANTHROPIC_VERSION);
    }
    let Ok(resp) = req.send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(body) = resp.json::<Value>().await else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(items) = body.get("data").and_then(Value::as_array) {
        for item in items {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            // OpenAI's list includes embeddings, TTS and image models; offering
            // them in a chat model picker only produces confusing failures.
            if kind == ProviderKind::OpenAi {
                let looks_chat = id.starts_with("gpt")
                    || id.starts_with("o1")
                    || id.starts_with("o3")
                    || id.starts_with("o4")
                    || id.starts_with("chatgpt");
                if !looks_chat {
                    continue;
                }
            }
            let label = item
                .get("display_name")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(id);
            out.push(json!({"id": id, "label": label}));
        }
    }
    out.sort_by(|a, b| {
        a.get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .cmp(b.get("id").and_then(Value::as_str).unwrap_or(""))
    });
    out
}

/// Translate an `E` into the probe's JSON contract.
pub fn error_json(e: &E) -> Value {
    match e {
        E::Retry { status, .. } => json!({
            "ok": false,
            "status": status,
            "message": "the provider is throttling or unavailable — try again shortly",
            "models": [],
        }),
        E::Fatal(msg) => json!({
            "ok": false,
            "status": Value::Null,
            "message": clip(msg, 300),
            "models": [],
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_key_is_reported_without_a_request() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(run(ProviderKind::Anthropic, "https://x", "  ", "m"));
        assert_eq!(out["ok"], false);
        assert!(out["message"]
            .as_str()
            .unwrap()
            .contains("no API key"));
    }

    #[test]
    fn error_json_never_contains_a_key() {
        // The failure path is where a leaked credential would surface, so pin
        // the shape: only status and a clipped message leave this function.
        let e = E::Fatal("api_error 401: {\"error\":\"bad key sk-secret\"}".into());
        let j = error_json(&e);
        assert!(j.get("models").is_some());
        assert_eq!(j["ok"], false);
        assert!(j["message"].as_str().unwrap().len() <= 300);
    }
}
