//! Real-provider smoke test of the memory: three related emails ingested with the fast
//! model of the Claude account logged in on this PC, then what was filed and linked.
//! Uses your subscription (a handful of small calls).
//!
//!   cargo run -p beseem-server --example smoke_memory

use beseem_core::decide::ReadModel;
use beseem_core::*;
use beseem_server::memory;
use beseem_server::{serve, App, AppConfig, ServeOptions};
use serde_json::json;
use std::time::{Duration, Instant};

fn email(reference: &str, thread: &str, date: &str, content: &str) -> IngestRequest {
    IngestRequest {
        content: content.into(),
        source: Some(SourceRef { kind: "email".into(), reference: reference.into(), url: None, thread_key: Some(thread.into()) }),
        occurred_at: Some(date.into()),
        topic_id: None,
        entities: vec![],
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let dir = tempfile::tempdir()?;
    let app = App::new(AppConfig::new(dir.path().to_path_buf()))?;
    let server = serve(app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None }).await?;
    app.start().await?;
    let accounts = app.accounts.detect().await?;
    let Some(claude) = accounts.iter().find(|a| a.provider == ProviderKind::Claude && a.status == AccountStatus::Ready) else {
        anyhow::bail!("no ready Claude account");
    };
    app.orch.dispatch(json!({ "type": "workspace.create", "commandId": "c", "workspaceId": "ws", "name": "Travail" }));
    app.orch.dispatch(json!({ "type": "workspace.setAccounts", "commandId": "a", "workspaceId": "ws", "accountIds": [claude.id],
        "defaultModel": { "accountId": claude.id, "model": "" } }));
    memory::note_entity(&app.orch, "ws", "Jean-Pierre Martin", EntityKind::Person, &["JPM".into(), "jp.martin@arcadia.fr".into()], "DAF d'Arcadia")?;

    let started = Instant::now();
    let mails = [
        email("m1", "thread-a", "2026-11-20", "De : jp.martin@arcadia.fr\nObjet : Facture 2024-118\n\nBonjour,\nNous contestons la facture 2024-118 de 1 240 € : la livraison du 12/11 était incomplète. Merci de nous adresser un avoir avant le 28/11.\nJean-Pierre Martin, DAF Arcadia"),
        email("m2", "thread-b", "2026-11-22", "De : sophie.leroy@notre-societe.fr\nObjet : Clôture T4\n\nPour la clôture du T4, il faut que le litige Arcadia (avoir sur la facture 2024-118) soit réglé avant le 5 décembre.\nSophie, comptabilité"),
        email("m3", "thread-a", "2026-11-24", "De : jp.martin@arcadia.fr\nObjet : RE: Facture 2024-118\n\nMerci, nous attendons l'avoir. Pouvez-vous confirmer la date d'émission ?\n\nLe 21/11/2026, Compta a écrit :\n> L'avoir sera émis la semaine prochaine."),
    ];
    for mail in mails {
        app.memory.queue_ingest("ws", mail)?;
    }
    app.worker.drain(Duration::from_secs(600)).await?;
    println!("ingested 3 emails (+ summaries) in {}s", started.elapsed().as_secs());

    let failed: Vec<(String, Option<String>)> = {
        let conn = app.orch.db().lock();
        let mut stmt = conn.prepare("SELECT id, error FROM memory_ingests WHERE status != 'done'")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
        rows
    };
    println!("failed ingestions: {failed:?}");
    let (topics, entities, entries, edges) = app.orch.read(|s| {
        (
            s.memory_nodes("ws", NodeKind::Topic, 50),
            s.memory_nodes("ws", NodeKind::Entity, 50),
            s.memory_nodes("ws", NodeKind::Entry, 50),
            s.memory_all_edges("ws", 500),
        )
    });
    let title = |id: &str| app.orch.read(|s| s.memory_node(id)).map(|n| n.title).unwrap_or_else(|| id.to_string());
    println!("\nTOPICS");
    for t in &topics {
        println!("- {} (pending {})\n  {}", t.title, t.summary_pending, t.body.replace('\n', "\n  "));
    }
    println!("\nENTITIES");
    for e in &entities {
        println!("- {} {:?} aliases={:?} note={:?}", e.title, e.entity_kind, e.aliases, e.body);
    }
    println!("\nENTRIES");
    for e in &entries {
        println!("- {} | facts={:?} dates={:?}", e.title, e.body, e.dates);
    }
    println!("\nLINKS");
    for e in &edges {
        println!("- {} --{}{}--> {} [{:?} {:.2}]", title(&e.from), e.kind.as_str(), if e.label.is_empty() { String::new() } else { format!(" ({})", e.label) }, title(&e.to), e.status, e.confidence);
    }
    let packet = app.orch.read(|s| memory::prompt_context(s, "ws", "JPM relance encore sur la facture 2024-118, que lui répondre ?"));
    println!("\nCONTEXT PACKET ({} chars)\n{packet}", packet.len());

    server.shutdown.cancel();
    app.stop().await;
    let ok = failed.is_empty() && !topics.is_empty() && entries.len() == 3;
    std::process::exit(if ok { 0 } else { 1 });
}
