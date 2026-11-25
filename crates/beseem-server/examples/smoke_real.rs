//! Real-provider smoke test: ONE small turn per account already logged in on this PC.
//! Uses your subscription; keep it rare.
//!
//!   cargo run -p beseem-server --example smoke_real -- [claude|codex]

use beseem_core::decide::ReadModel;
use beseem_core::*;
use beseem_server::{serve, App, AppConfig, ServeOptions};
use serde_json::json;
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let only = std::env::args().nth(1);
    let dir = tempfile::tempdir()?;
    let app = App::new(AppConfig::new(dir.path().to_path_buf()))?;
    let server = serve(app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None }).await?;
    app.start().await?;

    let accounts = app.accounts.detect().await?;
    for a in &accounts {
        println!("account {}: {:?} (cli {:?}, plan {:?})", a.provider.as_str(), a.status, a.cli_version, a.plan);
    }
    let mut failures = 0;
    for account in accounts.iter().filter(|a| a.status == AccountStatus::Ready && only.as_deref().is_none_or(|o| o == a.provider.as_str())) {
        let p = account.provider.as_str();
        let model = if account.provider == ProviderKind::Claude { "haiku" } else { "" };
        app.orch.dispatch(json!({ "type": "workspace.create", "commandId": format!("c-{p}"), "workspaceId": format!("ws-{p}"), "name": "Smoke" }));
        let started = Instant::now();
        let result = app.orch.dispatch(json!({
            "type": "view.create", "commandId": format!("v-{p}"), "viewId": format!("v-{p}"), "runId": format!("r-{p}"), "workspaceId": format!("ws-{p}"),
            "need": "Une petite liste de courses avec trois articles d'exemple, qu'on peut cocher.",
            "modelSelection": { "accountId": account.id, "model": model }
        }));
        if !result.ok {
            println!("  {p}: rejected {:?}", result.code);
            failures += 1;
            continue;
        }
        let deadline = Instant::now() + Duration::from_secs(300);
        while Instant::now() < deadline && app.orch.run(&format!("r-{p}")).is_some_and(|r| r.status.is_active()) {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let run = app.orch.run(&format!("r-{p}")).unwrap();
        let view = app.orch.view(&format!("v-{p}")).unwrap();
        let (html, items, keys) = app.orch.read(|s| {
            (
                s.version(&view.id, view.current_version).map(|v| v.html.len()).unwrap_or(0),
                s.items(&view.id, 100),
                s.store_entries(&view.id).into_iter().map(|e| e.key).collect::<Vec<_>>(),
            )
        });
        println!("  {p}: run {:?} {:?} in {}s", run.status, run.error, started.elapsed().as_secs());
        println!("    title={:?} versions={} dock={:?} html={html} chars store={keys:?}", view.title, view.latest_version, view.layout.prompt_dock);
        let tools: Vec<String> = items.iter().filter(|i| i.kind == ItemKind::ToolCall).map(|i| format!("{}:{:?}", i.tool_name.clone().unwrap_or_default(), i.tool_status)).collect();
        println!("    tools: {}", tools.join(", "));
        let reply: Vec<&str> = items.iter().filter(|i| i.kind == ItemKind::AssistantMessage).map(|i| i.text.as_str()).collect();
        println!("    reply: {}", reply.join(" | ").chars().take(300).collect::<String>());
        if run.status != RunStatus::Completed || view.current_version == 0 {
            failures += 1;
        }

        // A background task with the fast model, outside the conversation.
        let saved = app.orch.dispatch(json!({
            "type": "view.task.save", "commandId": format!("t-{p}"), "viewId": view.id, "author": "user",
            "task": { "id": "summarize", "label": "Résumer", "input": { "text": "string" }, "outputKey": "summaries/latest",
                      "instructions": "Summarize the given text in one short sentence, in French. The result is that sentence, as a JSON string.",
                      "trigger": { "kind": "manual" }, "model": { "mode": "fast" } }
        }));
        let started = Instant::now();
        let text = "Bonjour, la réunion budget de jeudi est déplacée à vendredi 10h, salle B. Merci de confirmer votre présence.";
        let reply = beseem_server::actions::run_task(&app.orch, &view.id, "summarize", json!({ "text": text }), Duration::from_secs(300)).await?;
        println!("  {p} task (saved {}): {:?} {:?} in {}s -> {}", saved.ok, reply.status, reply.error, started.elapsed().as_secs(), reply.value);
        if reply.status != Some(RunStatus::Completed) {
            failures += 1;
        }
    }
    server.shutdown.cancel();
    app.stop().await;
    std::process::exit(if failures > 0 { 1 } else { 0 });
}
