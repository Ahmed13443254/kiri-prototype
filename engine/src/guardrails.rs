//! Agentic loop guardrails, doom-loop detection, role-based model routing, and custom pricing.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

use crate::api::Usage;
use crate::session_state::Settings;

pub const DEFAULT_SPILL_CAP_BYTES: usize = 12 * 1024;
pub const DEFAULT_MAX_STEPS_PER_TURN: u32 = 40;
pub const DEFAULT_MAX_SUBAGENT_DEPTH: u32 = 2;
pub const DEFAULT_DOOM_LOOP_THRESHOLD: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetAction {
    Warn,
    PauseForApproval,
}

impl Default for BudgetAction {
    fn default() -> Self {
        BudgetAction::Warn
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardrailsConfig {
    #[serde(default = "default_max_steps")]
    pub max_steps_per_turn: u32,
    #[serde(default = "default_max_depth")]
    pub max_subagent_depth: u32,
    #[serde(default = "default_doom_threshold")]
    pub doom_loop_threshold: u32,
    #[serde(default = "default_spill_cap")]
    pub spill_cap_bytes: usize,
    #[serde(default)]
    pub session_budget_usd: Option<f64>,
    #[serde(default)]
    pub daily_budget_usd: Option<f64>,
    #[serde(default)]
    pub budget_action: BudgetAction,
}

fn default_max_steps() -> u32 {
    DEFAULT_MAX_STEPS_PER_TURN
}
fn default_max_depth() -> u32 {
    DEFAULT_MAX_SUBAGENT_DEPTH
}
fn default_doom_threshold() -> u32 {
    DEFAULT_DOOM_LOOP_THRESHOLD
}
fn default_spill_cap() -> usize {
    DEFAULT_SPILL_CAP_BYTES
}

impl Default for GuardrailsConfig {
    fn default() -> Self {
        Self {
            max_steps_per_turn: DEFAULT_MAX_STEPS_PER_TURN,
            max_subagent_depth: DEFAULT_MAX_SUBAGENT_DEPTH,
            doom_loop_threshold: DEFAULT_DOOM_LOOP_THRESHOLD,
            spill_cap_bytes: DEFAULT_SPILL_CAP_BYTES,
            session_budget_usd: None,
            daily_budget_usd: None,
            budget_action: BudgetAction::Warn,
        }
    }
}

impl GuardrailsConfig {
    pub fn from_settings(settings: &Settings) -> Self {
        let mut cfg = settings
            .get("guardrails")
            .and_then(|v| serde_json::from_value::<GuardrailsConfig>(v.clone()).ok())
            .unwrap_or_default();
        if let Some(obj) = settings.get("guardrails").and_then(Value::as_object) {
            if let Some(n) = obj.get("max_steps_per_turn").and_then(Value::as_u64) {
                cfg.max_steps_per_turn = n as u32;
            }
            if let Some(n) = obj.get("max_subagent_depth").and_then(Value::as_u64) {
                cfg.max_subagent_depth = n as u32;
            }
            if let Some(n) = obj.get("doom_loop_threshold").and_then(Value::as_u64) {
                cfg.doom_loop_threshold = n as u32;
            }
            if let Some(n) = obj.get("spill_cap_bytes").and_then(Value::as_u64) {
                cfg.spill_cap_bytes = n as usize;
            }
            if let Some(n) = obj.get("session_budget_usd").and_then(Value::as_f64) {
                cfg.session_budget_usd = Some(n);
            }
            if let Some(n) = obj.get("daily_budget_usd").and_then(Value::as_f64) {
                cfg.daily_budget_usd = Some(n);
            }
            if let Some(act) = obj.get("budget_action").and_then(Value::as_str) {
                cfg.budget_action = match act {
                    "pause_for_approval" | "pauseForApproval" => BudgetAction::PauseForApproval,
                    _ => BudgetAction::Warn,
                };
            }
        }
        cfg
    }
}

/// Tracks repeated identical failing tool invocations `(tool_name, args_hash, error_signature)`
/// within a turn so the agent breaks out of unproductive retry loops.
#[derive(Debug, Default)]
pub struct DoomLoopTracker {
    threshold: u32,
    counts: HashMap<(String, String, String), u32>,
}

impl DoomLoopTracker {
    pub fn new(threshold: u32) -> Self {
        Self {
            threshold: threshold.max(1),
            counts: HashMap::new(),
        }
    }

    pub fn record_outcome(
        &mut self,
        tool_name: &str,
        args: &Value,
        is_error: bool,
        result_text: &str,
    ) -> Option<u32> {
        if !is_error {
            return None;
        }
        let args_hash = hash_hex(&canonical_json(args));
        let err_sig = normalize_error_sig(result_text);
        let key = (tool_name.to_string(), args_hash, err_sig);
        let entry = self.counts.entry(key).or_insert(0);
        *entry += 1;
        if *entry >= self.threshold {
            Some(*entry)
        } else {
            None
        }
    }
}

fn canonical_json(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let items: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", serde_json::to_string(k).unwrap_or_default(), canonical_json(&map[k])))
                .collect();
            format!("{{{}}}", items.join(","))
        }
        Value::Array(arr) => {
            let items: Vec<String> = arr.iter().map(canonical_json).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}

fn hash_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

fn normalize_error_sig(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(160)
        .collect::<String>()
        .to_ascii_lowercase()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelRole {
    Main,
    Plan,
    Subagent,
    Fast,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRouting {
    #[serde(default)]
    pub main_model: Option<String>,
    #[serde(default)]
    pub plan_model: Option<String>,
    #[serde(default)]
    pub subagent_model: Option<String>,
    #[serde(default)]
    pub fast_model: Option<String>,
}

impl ModelRouting {
    pub fn from_settings(settings: &Settings) -> Self {
        let mut r = settings
            .get("modelRouting")
            .or_else(|| settings.get("model_routing"))
            .and_then(|v| serde_json::from_value::<ModelRouting>(v.clone()).ok())
            .unwrap_or_default();
        if let Some(obj) = settings
            .get("modelRouting")
            .or_else(|| settings.get("model_routing"))
            .and_then(Value::as_object)
        {
            if let Some(s) = obj.get("main_model").and_then(Value::as_str) {
                r.main_model = Some(s.to_string());
            }
            if let Some(s) = obj.get("plan_model").and_then(Value::as_str) {
                r.plan_model = Some(s.to_string());
            }
            if let Some(s) = obj.get("subagent_model").and_then(Value::as_str) {
                r.subagent_model = Some(s.to_string());
            }
            if let Some(s) = obj.get("fast_model").and_then(Value::as_str) {
                r.fast_model = Some(s.to_string());
            }
        }
        r
    }

    pub fn resolve(&self, role: ModelRole, fallback: &str) -> String {
        let pick = match role {
            ModelRole::Main => self.main_model.as_deref(),
            ModelRole::Plan => self.plan_model.as_deref(),
            ModelRole::Subagent => self.subagent_model.as_deref(),
            ModelRole::Fast => self.fast_model.as_deref(),
        };
        pick.map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback)
            .to_string()
    }
}

/// Optional per-model USD pricing per 1M tokens.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomPricing {
    #[serde(default)]
    pub input: f64,
    #[serde(default)]
    pub output: f64,
    #[serde(default)]
    pub cache_read: Option<f64>,
    #[serde(default)]
    pub cache_write: Option<f64>,
}

pub fn lookup_custom_pricing(settings: &Settings, model: &str) -> Option<CustomPricing> {
    let table = settings
        .get("customPricing")
        .or_else(|| settings.get("custom_pricing"))
        .and_then(Value::as_object)?;
    let raw = table.get(model).or_else(|| {
        let lower = model.to_ascii_lowercase();
        table
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == lower)
            .map(|(_, v)| v)
    })?;
    serde_json::from_value::<CustomPricing>(raw.clone()).ok()
}

pub fn compute_custom_cost_micros(p: CustomPricing, u: &Usage) -> i64 {
    let in_per_tok = p.input / 1_000_000.0;
    let out_per_tok = p.output / 1_000_000.0;
    let cache_read_per_tok = p.cache_read.map(|v| v / 1_000_000.0).unwrap_or(in_per_tok * 0.10);
    let cache_write_per_tok = p.cache_write.map(|v| v / 1_000_000.0).unwrap_or(in_per_tok * 1.25);

    let total_usd = u.input_tokens as f64 * in_per_tok
        + u.cache_read_input_tokens as f64 * cache_read_per_tok
        + u.cache_creation_input_tokens as f64 * cache_write_per_tok
        + u.output_tokens as f64 * out_per_tok;
    (total_usd * 1_000_000.0).round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn doom_loop_triggers_on_repeated_identical_failure() {
        let mut tracker = DoomLoopTracker::new(3);
        let args = json!({"file_path": "a.rs", "old_string": "foo", "new_string": "bar"});
        assert_eq!(tracker.record_outcome("Edit", &args, true, "not found"), None);
        assert_eq!(tracker.record_outcome("Edit", &args, true, "not found"), None);
        assert_eq!(tracker.record_outcome("Edit", &args, true, "not found"), Some(3));
        // Successful call does not increment failure counter.
        assert_eq!(tracker.record_outcome("Edit", &args, false, "ok"), None);
    }

    #[test]
    fn role_routing_and_custom_pricing_override() {
        let routing = ModelRouting {
            main_model: Some("main-m".into()),
            plan_model: Some("plan-m".into()),
            subagent_model: None,
            fast_model: Some("fast-m".into()),
        };
        assert_eq!(routing.resolve(ModelRole::Main, "fallback"), "main-m");
        assert_eq!(routing.resolve(ModelRole::Plan, "fallback"), "plan-m");
        assert_eq!(routing.resolve(ModelRole::Subagent, "fallback"), "fallback");
        assert_eq!(routing.resolve(ModelRole::Fast, "fallback"), "fast-m");

        let usage = Usage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_read_input_tokens: 500_000,
            cache_creation_input_tokens: 0,
        };
        let micros = compute_custom_cost_micros(
            CustomPricing {
                input: 2.0,
                output: 6.0,
                cache_read: Some(0.2),
                cache_write: None,
            },
            &usage,
        );
        // 2.0 + 6.0 + 0.1 = $8.10 -> 8_100_000 micros
        assert_eq!(micros, 8_100_000);
    }
}
