//! Builds one catalog preset with the logged-in Claude account and writes it to
//! presets/<id>.json (the view, its tasks and its example data).
//!
//!   cargo run -p beseem-server --example make_preset -- <id> <category> "<description>" "<need>" [model]

use beseem_core::*;
use beseem_server::{serve, App, AppConfig, ServeOptions};
use serde_json::json;
use std::time::Duration;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [id, category, description, need] = [0, 1, 2, 3].map(|i| args.get(i).cloned().unwrap_or_default());
    let model = args.get(4).cloned().unwrap_or_else(|| "sonnet".into());
    anyhow::ensure!(!id.is_empty() && !need.is_empty(), "usage: make_preset <id> <category> <description> <need> [model]");
    let dir = tempfile::tempdir()?;
    let app = App::new(AppConfig::new(dir.path().to_path_buf()))?;
    let server = serve(app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None }).await?;
    app.start().await?;
    let accounts = app.accounts.detect().await?;
    let Some(claude) = accounts.iter().find(|a| a.provider == ProviderKind::Claude && a.status == AccountStatus::Ready) else {
        anyhow::bail!("no ready Claude account");
    };
    app.orch.dispatch(json!({ "type": "workspace.create", "commandId": "c", "workspaceId": "ws", "name": "Catalogue" }));
    let need_with_brief = format!("{need}\n\n(Modèle de catalogue : remplis la vue avec des données d'exemple réalistes et variées, sans le mot « exemple » partout ; une seule mention discrète suffit.)");
    let result = app.orch.dispatch(json!({
        "type": "view.create", "commandId": "v", "viewId": "v", "runId": "r", "workspaceId": "ws", "need": need_with_brief,
        "modelSelection": { "accountId": claude.id, "model": model }
    }));
    anyhow::ensure!(result.ok, "{result:?}");
    app.worker.drain(Duration::from_secs(900)).await?;
    let run = app.orch.run("r").unwrap();
    anyhow::ensure!(run.status == RunStatus::Completed, "run {:?} {:?}", run.status, run.error);
    let mut export = app.orch.read(|s| beseem_server::catalog::export_view(s, "v", true)).expect("view exported");
    export.view.need = need;
    export.meta = Some(ExportMeta { description, category, locale: "fr".into() });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../presets").join(format!("{id}.json"));
    std::fs::write(&path, serde_json::to_string_pretty(&export)? + "\n")?;
    println!("{id}: {:?}, {} chars of HTML, {} entries, {} tasks -> {}", export.view.title, export.view.html.len(), export.store.as_ref().map_or(0, Vec::len), export.view.tasks.len(), path.display());
    server.shutdown.cancel();
    app.stop().await;
    Ok(())
}
