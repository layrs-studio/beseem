//! Real-provider check of prompt caching: three turns of one view; the second and third
//! should mostly read the conversation from the provider's cache. Uses your subscription.
//!
//!   cargo run -p beseem-server --example smoke_cache -- [claude|codex]

use beseem_core::*;
use beseem_server::{serve, App, AppConfig, ServeOptions};
use serde_json::json;
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn,beseem_server::providers=info").with_target(false).init();
    let dir = tempfile::tempdir()?;
    let app = App::new(AppConfig::new(dir.path().to_path_buf()))?;
    let server = serve(app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None }).await?;
    app.start().await?;
    let provider = if std::env::args().nth(1).as_deref() == Some("codex") { ProviderKind::Codex } else { ProviderKind::Claude };
    let model = if provider == ProviderKind::Claude { "haiku" } else { "" };
    let accounts = app.accounts.detect().await?;
    let Some(account) = accounts.iter().find(|a| a.provider == provider && a.status == AccountStatus::Ready) else {
        anyhow::bail!("no {} account ready on this PC", provider.as_str());
    };
    app.orch.dispatch(json!({ "type": "workspace.create", "commandId": "c1", "workspaceId": "ws", "name": "Cache" }));
    let turns = [
        ("view.create", "Une liste de courses avec trois articles d'exemple, qu'on peut cocher."),
        ("view.sendMessage", "Ajoute une colonne Prix avec un prix d'exemple."),
        ("view.sendMessage", "Affiche le total des prix en bas."),
    ];
    for (i, (kind, text)) in turns.iter().enumerate() {
        let run = format!("r{i}");
        let mut command = json!({ "type": kind, "commandId": format!("m{i}"), "viewId": "v", "runId": run, "workspaceId": "ws",
                                  "modelSelection": { "accountId": account.id, "model": model } });
        command[if *kind == "view.create" { "need" } else { "text" }] = json!(text);
        anyhow::ensure!(app.orch.dispatch(command).ok);
        let started = Instant::now();
        while app.orch.run(&run).is_some_and(|r| r.status.is_active()) {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        println!("turn {i}: {:?} in {}s", app.orch.run(&run).unwrap().status, started.elapsed().as_secs());
    }
    server.shutdown.cancel();
    app.stop().await;
    Ok(())
}
