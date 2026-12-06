// kiri-engine: clean-room agent engine.
// Contract: newline-delimited JSON messages and nested control envelopes.
// Speaks newline-delimited JSON over stdin/stdout. Never binds a socket.

mod agent;
mod api;
mod api_openai;
mod cli;
mod compact;
mod custom_tools;
mod diagnostics;
mod exec;
mod guardrails;
mod hooks;
mod mcp;
mod memory;
mod out;
mod permissions;
mod probe;
mod prompt;
mod protocol;
mod rules_mdc;
mod runtime;
mod secret;
mod session_state;
mod skills;
mod subagents;
mod tools;
mod workspaces;

use clap::Parser;

fn main() -> anyhow::Result<()> {
    let cli = cli::Cli::parse();

    // Read provider credentials on the single main thread BEFORE Tokio spawns
    // any worker threads, then scrub all secret env vars from the process.
    let env_key = secret::SecretString::new(
        std::env::var("KIRI_PROVIDER_KEY")
            .or_else(|_| std::env::var("ANTHROPIC_API_KEY"))
            .or_else(|_| std::env::var("KIRI_MODEL_KEY"))
            .unwrap_or_default(),
    );
    let mut cfg = if cli.probe {
        None
    } else {
        Some(session_state::from_cli_with_key(cli.clone(), env_key.clone())?)
    };
    secret::scrub_env_secrets();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    rt.block_on(async move {
        if cli.probe {
            let kind = cli
                .provider_kind
                .as_deref()
                .map(crate::api::ProviderKind::parse)
                .unwrap_or(crate::api::ProviderKind::Anthropic);
            let base = std::env::var("KIRI_BASE_URL")
                .or_else(|_| std::env::var("ANTHROPIC_BASE_URL"))
                .unwrap_or_else(|_| match kind {
                    crate::api::ProviderKind::OpenAi => {
                        crate::api::DEFAULT_OPENAI_BASE.to_string()
                    }
                    crate::api::ProviderKind::Anthropic => crate::api::DEFAULT_BASE.to_string(),
                });
            let model = cli
                .model
                .clone()
                .or_else(|| std::env::var("KIRI_MODEL").ok())
                .unwrap_or_default();
            let out = probe::run(kind, &base, env_key.expose(), &model).await;
            println!("{}", serde_json::to_string(&out)?);
            return Ok(());
        }

        session_state::init_logger(cli.debug);
        let cfg = cfg.take().expect("checked non-probe");
        agent::run(cfg).await
    })
}
