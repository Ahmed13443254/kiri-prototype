// Context compaction (recon F04).
//
// Near the window limit the engine summarises older turns into a structured
// `<working_state>` + `<compacted_context>` boundary message, emits
// `system:compact_boundary`, and keeps the most recent turns verbatim.

use anyhow::Result;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::api::Delta;
use crate::guardrails::ModelRole;
use crate::runtime::Runtime;

/// Reserve this much of the window for the next answer.
pub const RESERVE_TOKENS: u64 = 16_000;
/// Trigger auto-compaction at this fraction of the usable window.
pub const AUTO_AT: f64 = 0.80;
/// Keep the most recent turns verbatim.
pub const KEEP_RECENT: usize = 6;

pub fn estimate_history(rt: &Arc<Runtime>) -> u64 {
    rt.history
        .lock()
        .map(|h| {
            h.iter()
                .map(|m| crate::api::estimate_tokens(&m.to_string()))
                .sum()
        })
        .unwrap_or(0)
}

pub fn window(rt: &Arc<Runtime>) -> u64 {
    rt.setting_value("modelOverrides")
        .and_then(|m| {
            m.get(&rt.effective_model())
                .and_then(|v| v.get("contextWindow"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(200_000)
}

pub fn should_auto(rt: &Arc<Runtime>) -> bool {
    if rt.setting_bool("autoCompact").unwrap_or(true) == false {
        return false;
    }
    let estimated = estimate_history(rt);
    let measured = rt.last_input_tokens.load(std::sync::atomic::Ordering::Relaxed) as u64;
    let used = estimated.max(measured);
    let limit = window(rt).saturating_sub(RESERVE_TOKENS);
    used as f64 >= limit as f64 * AUTO_AT
}

/// Deterministically extract pinned `<working_state>` from todos and message history:
///   (a) Active plan & progress
///   (b) Explicit user constraints / decisions
///   (c) Modified files & unresolved errors
pub fn build_working_state(rt: &Arc<Runtime>, messages: &[Value]) -> String {
    let mut modified_files: BTreeSet<String> = BTreeSet::new();
    let mut unresolved_errors: Vec<String> = Vec::new();
    let mut user_constraints: Vec<String> = Vec::new();

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        let Some(blocks) = msg.get("content").and_then(Value::as_array) else {
            continue;
        };
        for block in blocks {
            let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
            if role == "user" && btype == "text" {
                if let Some(txt) = block.get("text").and_then(Value::as_str) {
                    let clean = txt.trim();
                    if !clean.is_empty() && !clean.starts_with("<compacted_context>") && !clean.starts_with("<working_state>") {
                        user_constraints.push(clean.chars().take(180).collect());
                    }
                }
            } else if role == "assistant" && btype == "tool_use" {
                let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                if matches!(name, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") {
                    if let Some(p) = block
                        .get("input")
                        .and_then(|i| i.get("file_path").or_else(|| i.get("notebook_path")))
                        .and_then(Value::as_str)
                    {
                        modified_files.insert(p.to_string());
                    }
                }
            } else if role == "user" && btype == "tool_result" {
                if block.get("is_error").and_then(Value::as_bool) == Some(true) {
                    let txt = block
                        .get("content")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(|x| x.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("tool error");
                    let snippet: String = txt.lines().next().unwrap_or(txt).chars().take(160).collect();
                    if !snippet.is_empty() {
                        unresolved_errors.push(snippet);
                    }
                }
            }
        }
    }

    let todos = rt.todos.lock().map(|g| g.clone()).unwrap_or_default();
    let plan_lines: Vec<String> = if todos.is_empty() {
        vec!["- (no active plan items)".to_string()]
    } else {
        todos
            .iter()
            .map(|t| {
                let st = t.get("status").and_then(Value::as_str).unwrap_or("pending");
                let c = t.get("content").and_then(Value::as_str).unwrap_or("");
                format!("- [{st}] {c}")
            })
            .collect()
    };

    let constraint_lines: Vec<String> = if user_constraints.is_empty() {
        vec!["- (none)".to_string()]
    } else {
        user_constraints
            .into_iter()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|c| format!("- {c}"))
            .collect()
    };

    let file_lines: Vec<String> = if modified_files.is_empty() {
        vec!["- (none)".to_string()]
    } else {
        modified_files.into_iter().map(|f| format!("- {f}")).collect()
    };

    let error_lines: Vec<String> = if unresolved_errors.is_empty() {
        vec!["- (none)".to_string()]
    } else {
        unresolved_errors
            .into_iter()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|e| format!("- {e}"))
            .collect()
    };

    format!(
        "<working_state>\n[Active Plan & Progress]\n{}\n\n[User Constraints & Requests]\n{}\n\n[Modified Files]\n{}\n\n[Recent Errors]\n{}\n</working_state>",
        plan_lines.join("\n"),
        constraint_lines.join("\n"),
        file_lines.join("\n"),
        error_lines.join("\n")
    )
}

pub fn format_compacted_boundary(working_state: &str, summary: &str) -> String {
    format!("{working_state}\n\n<compacted_context>\n{summary}\n</compacted_context>")
}

/// Summarise the oldest messages using the `fast_model` role when configured.
async fn summarise(rt: &Arc<Runtime>, old: &[Value]) -> Result<String> {
    let transcript = old
        .iter()
        .map(|m| {
            let role = m.get("role").and_then(Value::as_str).unwrap_or("?");
            let body = m.get("content").map(|c| c.to_string()).unwrap_or_default();
            format!("[{role}] {body}")
        })
        .collect::<Vec<_>>()
        .join("\n");

    let prompt = format!(
        "Summarise the conversation below for continued work. Keep: decisions made, files touched, \
         commands run and their outcomes, open questions, and anything the user asked to remember. \
         Drop: pleasantries and restated tool output. Be dense; no headings.\n\n---\n{transcript}\n---"
    );

    let request = json!({
        "model": rt.route_model(ModelRole::Fast),
        "max_tokens": 4000,
        "system": "You compress an agent conversation into a working brief.",
        "messages": [{"role": "user", "content": [{"type": "text", "text": prompt}]}],
    });

    let mut sink = |_: Delta| -> Result<()> { Ok(()) };
    let completed = rt.api_client().stream(&request, &mut sink).await?;
    Ok(completed.text)
}

/// Compact when needed. `force` is the GUI's manual compact control.
/// Returns true when a boundary was written.
pub async fn compact_if_needed(rt: &Arc<Runtime>, force: bool) -> Result<bool> {
    if !force && !should_auto(rt) {
        return Ok(false);
    }

    let history = rt.history.lock().map(|h| h.clone()).unwrap_or_default();
    if history.len() <= KEEP_RECENT {
        return Ok(false);
    }
    let split = history.len() - KEEP_RECENT;
    let old = &history[..split];
    let recent = &history[split..];
    let pre = estimate_history(rt);

    let trigger = if force { "manual" } else { "auto" };
    let pre_payload = json!({
        "event": "PreCompact",
        "session_id": rt.session_id(),
        "trigger": trigger,
        "messages_to_compact": split,
    });
    let _ = crate::hooks::run(&rt.hooks(), "PreCompact", &rt.cwd(), None, &pre_payload).await;

    let working_state = build_working_state(rt, &history);
    let summary = summarise(rt, old).await?;
    let combined = format_compacted_boundary(&working_state, &summary);

    let boundary = json!({
        "role": "user",
        "content": [{"type": "text", "text": combined}],
    });

    if let Ok(mut h) = rt.history.lock() {
        let mut next = vec![boundary];
        next.extend_from_slice(recent);
        *h = next;
    }

    let post = estimate_history(rt);
    rt.last_input_tokens
        .store(post as usize, std::sync::atomic::Ordering::Relaxed);
    rt.record(json!({
        "type": "compact-boundary",
        "summary": combined,
        "sessionId": rt.session_id(),
        "uuid": uuid::Uuid::new_v4().to_string(),
        "trigger": trigger,
        "preTokens": pre,
        "postTokens": post,
    }))?;

    rt.system("compact_boundary", json!({
        "trigger": trigger,
        "pre_tokens": pre,
        "post_tokens": post,
        "dropped_messages": split,
    }));

    let post_payload = json!({
        "event": "PostCompact",
        "session_id": rt.session_id(),
        "trigger": trigger,
        "pre_tokens": pre,
        "post_tokens": post,
        "dropped_messages": split,
    });
    let _ = crate::hooks::run(&rt.hooks(), "PostCompact", &rt.cwd(), None, &post_payload).await;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_trigger_does_not_double_count_history_and_last_input() {
        let rt = crate::runtime::tests::test_runtime();
        let big = "x".repeat(16_000);
        rt.history.lock().unwrap().push(json!({"role": "user", "content": big}));
        let estimated = estimate_history(&rt);
        assert!(estimated >= 4000);
        rt.last_input_tokens
            .store(estimated as usize, std::sync::atomic::Ordering::Relaxed);

        assert!(!should_auto(&rt));

        let limit = (window(&rt).saturating_sub(RESERVE_TOKENS)) as f64 * AUTO_AT;
        rt.last_input_tokens
            .store(limit as usize + 1, std::sync::atomic::Ordering::Relaxed);
        assert!(should_auto(&rt));

        rt.history.lock().unwrap().clear();
        rt.history.lock().unwrap().push(json!({"role": "user", "content": "small"}));
        rt.last_input_tokens
            .store((limit * 0.75) as usize, std::sync::atomic::Ordering::Relaxed);
        assert!(
            !should_auto(&rt),
            "history + last_input must not be added together"
        );
    }

    #[test]
    fn working_state_preserves_plan_constraints_files_and_errors() {
        let rt = crate::runtime::tests::test_runtime();
        *rt.todos.lock().unwrap() = vec![
            json!({"content": "Implement Phase 2", "status": "in_progress"}),
            json!({"content": "Run tests", "status": "pending"}),
        ];
        let history = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "Never use raw SQL interpolation"}]}),
            json!({"role": "assistant", "content": [{"type": "tool_use", "id": "t1", "name": "Edit", "input": {"file_path": "src/main.rs"}}]}),
            json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": [{"type": "text", "text": "compile failed: missing semicolon"}]}]}),
        ];

        let state = build_working_state(&rt, &history);
        let boundary = format_compacted_boundary(&state, "Earlier chat compressed.");
        assert!(boundary.contains("<working_state>"));
        assert!(boundary.contains("[in_progress] Implement Phase 2"));
        assert!(boundary.contains("Never use raw SQL interpolation"));
        assert!(boundary.contains("src/main.rs"));
        assert!(boundary.contains("compile failed: missing semicolon"));
        assert!(boundary.contains("<compacted_context>"));
    }
}
