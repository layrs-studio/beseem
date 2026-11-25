//! Real-provider check of steering: a message sent while the AI builds a view must be
//! taken by the running turn. Uses your subscription (one small turn, two at most).
//!
//!   cargo run -p beseem-server --example smoke_steer -- [claude|codex]

use beseem_core::decide::ReadModel;
use beseem_core::*;
use beseem_server::{serve, App, AppConfig, ServeOptions};
use serde_json::json;
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let dir = tempfile::tempdir()?;
    let app = App::new(AppConfig::new(dir.path().to_path_buf()))?;
    let server = serve(app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None }).await?;
    app.start().await?;

    let provider = if std::env::args().nth(1).as_deref() == Some("codex") { ProviderKind::Codex } else { ProviderKind::Claude };
    let model = if provider == ProviderKind::Claude { "haiku".to_string() } else { String::new() };
    let accounts = app.accounts.detect().await?;
    let Some(account) = accounts.iter().find(|a| a.provider == provider && a.status == AccountStatus::Ready) else {
        anyhow::bail!("no {} account ready on this PC", provider.as_str());
    };
    app.orch.dispatch(json!({ "type": "workspace.create", "commandId": "c1", "workspaceId": "ws", "name": "Steer" }));
    let started = Instant::now();
    let created = app.orch.dispatch(json!({
        "type": "view.create", "commandId": "v1", "viewId": "v", "runId": "r1", "workspaceId": "ws",
        "need": "Une liste de courses avec trois articles d'exemple, qu'on peut cocher.",
        "modelSelection": { "accountId": account.id, "model": model }
    }));
    anyhow::ensure!(created.ok, "rejected: {:?}", created.code);
    while app.orch.run("r1").is_some_and(|r| r.status != RunStatus::Running) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    tokio::time::sleep(Duration::from_secs(6)).await;
    let sent = app.orch.dispatch(json!({
        "type": "view.sendMessage", "commandId": "m2", "viewId": "v", "runId": "r2",
        "text": "Ajoute aussi une colonne « Prix » avec un prix d'exemple pour chaque article.",
        "modelSelection": { "accountId": account.id, "model": model }
    }));
    println!("message sent at {}s (ok={})", started.elapsed().as_secs(), sent.ok);

    let deadline = Instant::now() + Duration::from_secs(400);
    while Instant::now() < deadline && ["r1", "r2"].iter().any(|id| app.orch.run(id).is_some_and(|r| r.status.is_active())) {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let (r1, r2) = (app.orch.run("r1").unwrap(), app.orch.run("r2").unwrap());
    println!("r1 {:?} {:?} | r2 {:?} (started {:?}) after {}s", r1.status, r1.error, r2.status, r2.started_at.is_some(), started.elapsed().as_secs());
    let view = app.orch.view("v").unwrap();
    let html = app.orch.read(|s| s.version(&view.id, view.current_version).map(|v| v.html).unwrap_or_default());
    println!("versions={} html has Prix: {}", view.latest_version, html.contains("Prix"));
    // As the app shows it: by creation time (a steered message moves to where it was read).
    let mut items = app.orch.read(|s| s.items("v", 100));
    items.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    for item in items {
        let text: String = item.text.chars().take(90).collect();
        println!("  [{}] {:?} {} {}", item.run_id, item.kind, item.tool_name.unwrap_or_default(), text.replace('\n', " "));
    }
    let steered = r2.status == RunStatus::Completed && r2.started_at == r2.completed_at;
    println!("{}", if steered { "STEERED into the running turn" } else { "NOT steered (ran as its own turn)" });
    server.shutdown.cancel();
    app.stop().await;
    Ok(())
}
