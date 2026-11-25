//! Real-provider check of what the AI builds: ONE view from a need, with the logged-in
//! Claude account, then its HTML, store and reply written to a folder for review.
//!
//!   cargo run -p beseem-server --example smoke_view -- <out-dir> [model] ["need"]

use beseem_core::decide::ReadModel;
use beseem_core::*;
use beseem_server::{serve, App, AppConfig, ServeOptions};
use serde_json::json;
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().unwrap_or_else(|| "smoke-view".into()));
    let model = args.next().unwrap_or_else(|| "sonnet".into());
    let need = args.next().unwrap_or_else(|| {
        "Suivre les demandes de congés de mon équipe (8 personnes) et voir la couverture par jour pour ne pas me retrouver sans personne.".into()
    });
    std::fs::create_dir_all(&out)?;
    let dir = tempfile::tempdir()?;
    let app = App::new(AppConfig::new(dir.path().to_path_buf()))?;
    let server = serve(app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None }).await?;
    app.start().await?;
    let accounts = app.accounts.detect().await?;
    let Some(claude) = accounts.iter().find(|a| a.provider == ProviderKind::Claude && a.status == AccountStatus::Ready) else {
        anyhow::bail!("no ready Claude account");
    };
    app.orch.dispatch(json!({ "type": "workspace.create", "commandId": "c", "workspaceId": "ws", "name": "Travail" }));
    let started = Instant::now();
    let result = app.orch.dispatch(json!({
        "type": "view.create", "commandId": "v", "viewId": "v", "runId": "r", "workspaceId": "ws", "need": need,
        "modelSelection": { "accountId": claude.id, "model": model }
    }));
    anyhow::ensure!(result.ok, "{result:?}");
    app.worker.drain(Duration::from_secs(900)).await?;
    let run = app.orch.run("r").unwrap();
    let view = app.orch.view("v").unwrap();
    let (html, store, items) = app.orch.read(|s| {
        (s.version("v", view.current_version).map(|v| v.html).unwrap_or_default(), s.store_entries("v"), s.items("v", 200))
    });
    std::fs::write(out.join("view.html"), &html)?;
    std::fs::write(out.join("store.json"), serde_json::to_string_pretty(&store)?)?;
    let reply: Vec<String> = items.iter().filter(|i| i.kind == ItemKind::AssistantMessage).map(|i| i.text.clone()).collect();
    let tools: Vec<String> = items.iter().filter(|i| i.kind == ItemKind::ToolCall).filter_map(|i| i.tool_name.clone()).collect();
    std::fs::write(out.join("reply.txt"), reply.join("\n\n"))?;
    println!("run {:?} {:?} in {}s, title {:?}, {} chars of HTML, {} store keys, {} tasks", run.status, run.error, started.elapsed().as_secs(), view.title, html.len(), store.len(), view.tasks.len());
    println!("tools: {}", tools.join(", "));
    for task in &view.tasks {
        println!("task {} — {:?}: {}", task.definition.label, task.definition.trigger, task.definition.instructions.chars().take(160).collect::<String>());
    }
    println!("\nreply:\n{}", reply.join("\n\n"));
    server.shutdown.cancel();
    app.stop().await;
    Ok(())
}
