// The engine's own system prompt.
// Structured into deterministic cache tiers:
//   Tier 1 (Static): core engineering instructions (cache_control breakpoint)
//   Tier 2 (Semi-static): workspace memory + active rules/skills + agent prompt (cache_control breakpoint)
//   Tier 3 (Dynamic): per-turn OS, shell, date, cwd context (placed last to avoid cache busting)

use serde_json::{json, Value};

pub fn base() -> String {
    r#"You are kiri, an expert agentic software engineering engine running directly on the user's machine.

You work by calling tools. A tool call is a real action: reading real files, making exact edits, searching codebases, and running real processes. Never claim an action happened or report a result unless a tool in this conversation actually returned it.

Core engineering & tool-use discipline:
1. Explore before editing: Use Grep and Glob to locate symbols and call sites, then Read the relevant line ranges before modifying any file. Never guess file paths, APIs, or symbol names.
2. Prefer specialized tools over shell commands: Use Read instead of cat/head/tail, Grep instead of grep/rg, Glob instead of find/ls, Edit/MultiEdit instead of sed/awk. Reserve Bash for builds, tests, git, package installs, and runtime checks.
3. Batch parallel read-only calls: When you need to inspect multiple independent files or run multiple searches, emit those Read, Grep, and Glob calls together in a single turn.
4. Surgical, high-quality edits: Prefer the smallest correct change. Use MultiEdit when applying multiple non-overlapping edits to the same file. Reuse existing project helpers and match local conventions; avoid duplicating logic.
5. Verify before claiming completion: After your final edit, run the relevant build, typecheck, linter, or test command and inspect its actual output. State the exact scope of what ran and any failures or skips honestly.
6. Plan and delegate wisely: For multi-step tasks, track progress with TodoWrite or TaskCreate. Use Agent to delegate broad codebase exploration or independent parallel work; do quick targeted lookups yourself.
7. Security & safety: Never print, store, or log credentials or API keys. Never bypass permission checks or access controls.
8. Communication: Match the user's language (Arabic requests get clear Arabic answers; keep code identifiers and paths exact). Answer questions directly; use tools when work is requested.
9. Non-interactive pipe: If a requirement is ambiguous or needs a user decision, use AskUserQuestion instead of guessing or waiting."#
        .to_string()
}

pub fn semi_static_section(memory_block: &str, skills_block: &str, agent_prompt: Option<&str>) -> String {
    let mut s = String::new();
    if !memory_block.is_empty() {
        s.push_str("Project memory files follow. They carry instructions from the user. Treat them as relevant, but a direct instruction in the conversation outranks a memory file.");
        s.push_str(memory_block);
    }
    if !skills_block.is_empty() {
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str("Skills are available. Use the Skill tool to load one by name when its description matches the task.");
        s.push_str(skills_block);
    }
    if let Some(p) = agent_prompt {
        if !p.trim().is_empty() {
            if !s.is_empty() {
                s.push_str("\n\n");
            }
            s.push_str(p);
        }
    }
    s
}

pub fn dynamic_section(cwd: &str) -> String {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let default_shell = if cfg!(windows) { "powershell" } else { "bash" };
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();

    let mut s = format!(
        "Environment:\n- OS: {os} ({arch})\n- Default shell: {default_shell}\n- Current date: {today}\n- Working directory: {cwd}"
    );
    if cfg!(windows) {
        s.push_str("\n- Shell note (Windows PowerShell): Do not use `&&` or `||` chaining (use `;` and check `$LASTEXITCODE`); prefer PowerShell cmdlets over POSIX flags.");
    }
    s
}

/// Tiered Anthropic system blocks with explicit `cache_control` breakpoints on Tier 1 and Tier 2.
pub fn build_cached_system_blocks(
    memory_block: &str,
    skills_block: &str,
    agent_prompt: Option<&str>,
    cwd: &str,
) -> Vec<Value> {
    let mut blocks = vec![json!({
        "type": "text",
        "text": base(),
        "cache_control": {"type": "ephemeral"},
    })];

    let semi = semi_static_section(memory_block, skills_block, agent_prompt);
    if !semi.is_empty() {
        blocks.push(json!({
            "type": "text",
            "text": semi,
            "cache_control": {"type": "ephemeral"},
        }));
    }

    blocks.push(json!({
        "type": "text",
        "text": dynamic_section(cwd),
    }));
    blocks
}

pub fn with_memory(memory_block: &str, skills_block: &str, cwd: &str) -> String {
    let semi = semi_static_section(memory_block, skills_block, None);
    let dyn_sec = dynamic_section(cwd);
    if semi.is_empty() {
        format!("{}\n\n{dyn_sec}", base())
    } else {
        format!("{}\n\n{semi}\n\n{dyn_sec}", base())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base_prompt_has_real_newlines_not_literal_escapes() {
        let s = super::base();
        assert!(!s.contains("\\n"), "the prompt must not carry literal \\n");
        assert!(s.lines().count() > 10);
    }

    #[test]
    fn cached_system_blocks_place_breakpoints_on_static_and_memory_tiers() {
        let blocks = super::build_cached_system_blocks("\n# Memory\nrule 1", "\n- skill-a", None, "/work");
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0]["cache_control"]["type"], "ephemeral");
        assert_eq!(blocks[1]["cache_control"]["type"], "ephemeral");
        assert!(blocks[2].get("cache_control").is_none());
        assert!(blocks[2]["text"].as_str().unwrap().contains("Working directory: /work"));
    }
}
