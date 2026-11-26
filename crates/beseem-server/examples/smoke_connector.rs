//! Real-provider check: Claude builds a view that needs a website without API. A small
//! local site (login with two-step code, invoices) stands in for a supplier portal.
//! Then the site is redesigned: the view's next call fails and Claude repairs the
//! connector by itself. Uses your subscription (one builder turn, one repair turn).
//!
//!   cargo run -p beseem-server --example smoke_connector

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use beseem_core::*;
use beseem_server::connectors::totp;
use beseem_server::logins::LoginInput;
use beseem_server::{serve, App, AppConfig, ServeOptions};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KEY: &str = "JBSWY3DPEHPK3PXP";
/// The site's new look (no more table): the connector must be repaired.
static REDESIGNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn logged(h: &HeaderMap) -> bool {
    h.get(header::COOKIE).and_then(|c| c.to_str().ok()).is_some_and(|c| c.contains("sid=ok"))
}

async fn home(h: HeaderMap) -> Html<&'static str> {
    Html(if logged(&h) {
        r#"<html><body><nav><a href="/factures">Mes factures</a> <a id="deconnexion" href="/logout">Déconnexion</a></nav><h1>Espace fournisseur</h1></body></html>"#
    } else {
        r#"<html><body><h1>Portail fournisseurs</h1><form method="post" action="/login"><label>E-mail <input name="email" id="email"></label>
           <label>Mot de passe <input type="password" name="pwd" id="pwd"></label><label>Code de vérification <input name="otp" id="otp"></label>
           <button type="submit" class="btn-login">Se connecter</button></form></body></html>"#
    })
}

async fn login(State(n): State<Arc<Mutex<usize>>>, Form(f): Form<HashMap<String, String>>) -> Response {
    *n.lock().unwrap() += 1;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let ok_code = [now - 30, now, now + 30].iter().any(|t| totp::code_at(KEY, *t).as_deref() == f.get("otp").map(String::as_str));
    if f.get("email").map(String::as_str) == Some("compta@exemple.fr") && f.get("pwd").map(String::as_str) == Some("Portail-2026!") && ok_code {
        (StatusCode::SEE_OTHER, [(header::SET_COOKIE, "sid=ok; Path=/; HttpOnly"), (header::LOCATION, "/")]).into_response()
    } else {
        Html("<p>Identifiants incorrects</p>").into_response()
    }
}

async fn invoices(h: HeaderMap) -> Response {
    if !logged(&h) {
        return (StatusCode::SEE_OTHER, [(header::LOCATION, "/")]).into_response();
    }
    if REDESIGNED.load(std::sync::atomic::Ordering::SeqCst) {
        return Html(r#"<html><body><h1>Vos factures</h1><section class="liste">
          <article class="facture"><h3>F-2026-118</h3><p class="date">02/11/2026</p><p class="montant">1 240,00 €</p><span class="etat">Payée</span></article>
          <article class="facture"><h3>F-2026-131</h3><p class="date">14/11/2026</p><p class="montant">860,50 €</p><span class="etat">En attente</span></article>
          <article class="facture"><h3>F-2026-140</h3><p class="date">21/11/2026</p><p class="montant">3 100,00 €</p><span class="etat">En retard</span></article>
          </section></body></html>"#)
        .into_response();
    }
    Html(r#"<html><body><h1>Factures</h1><table id="factures"><thead><tr><th>N°</th><th>Date</th><th>Montant</th><th>Statut</th></tr></thead><tbody>
      <tr><td>F-2026-118</td><td>02/11/2026</td><td>1 240,00 €</td><td>Payée</td></tr>
      <tr><td>F-2026-131</td><td>14/11/2026</td><td>860,50 €</td><td>En attente</td></tr>
      <tr><td>F-2026-140</td><td>21/11/2026</td><td>3 100,00 €</td><td>En retard</td></tr></tbody></table></body></html>"#)
    .into_response()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let logins_count: Arc<Mutex<usize>> = Arc::default();
    let site = Router::new().route("/", get(home)).route("/login", post(login)).route("/factures", get(invoices)).with_state(logins_count.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });

    let dir = tempfile::tempdir()?;
    let mut config = AppConfig::new(dir.path().to_path_buf());
    config.in_memory = true;
    let app = App::new(config)?;
    let server = serve(app.clone(), ServeOptions { host: "127.0.0.1".into(), port: 0, web_dir: None, allowed_origins: vec![], token: None }).await?;
    app.start().await?;
    let accounts = app.accounts.detect().await?;
    let account = accounts.iter().find(|a| a.provider == ProviderKind::Claude && a.status == AccountStatus::Ready).ok_or_else(|| anyhow::anyhow!("no Claude account"))?;
    app.orch.dispatch(json!({ "type": "workspace.create", "commandId": "c1", "workspaceId": "ws", "name": "Compta" }));
    let login = app.logins.save(LoginInput {
        label: "Portail fournisseurs".into(),
        domain: "localhost".into(),
        workspace_ids: vec!["ws".into()],
        username: Some("compta@exemple.fr".into()),
        password: Some("Portail-2026!".into()),
        totp: Some(KEY.into()),
        ..Default::default()
    })?;
    let started = Instant::now();
    let need = format!("Je veux voir mes factures du portail fournisseurs http://localhost:{port}/ (ma connexion est déjà enregistrée dans Beseem), avec le total de ce qui reste à payer.");
    anyhow::ensure!(app.orch.dispatch(json!({ "type": "view.create", "commandId": "v1", "viewId": "v", "runId": "r1", "workspaceId": "ws", "need": need,
        "modelSelection": { "accountId": account.id, "model": "sonnet" } })).ok);
    while app.orch.run("r1").is_some_and(|r| r.status.is_active()) && started.elapsed() < Duration::from_secs(900) {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let run = app.orch.run("r1").unwrap();
    println!("run {:?} {:?} in {}s, site logins: {}", run.status, run.error, started.elapsed().as_secs(), logins_count.lock().unwrap());
    let items = app.orch.read(|s| s.items("v", 300));
    let tools: Vec<String> = items.iter().filter(|i| i.kind == ItemKind::ToolCall).map(|i| format!("{}:{:?}", i.tool_name.clone().unwrap_or_default(), i.tool_status.unwrap())).collect();
    println!("tools: {}", tools.join(", "));
    for c in app.connectors.for_workspace("ws") {
        println!("connector {} v{} login={:?} actions={:?} pending={:?}", c.name, c.version, c.login_id == Some(login.id.clone()),
            c.manifest.actions.iter().map(|a| (&a.id, a.kind)).collect::<Vec<_>>(), c.pending_writes().len());
        for r in app.connectors.journal(&c.id, 20) {
            println!("  run {} {:?} {:?}", r.action_id, r.status, r.error);
        }
        let out = app.connectors.call(beseem_server::connectors::service::CallRequest { connector_id: c.id.clone(), workspace_id: "ws".into(),
            action_id: c.manifest.actions[0].id.clone(), input: json!({}), caller: "smoke".into(), idempotency_key: None, repair_in: None }).await?;
        println!("  call now: {:?} -> {}", out.status, serde_json::to_string(&out.output).unwrap_or_default().chars().take(400).collect::<String>());
    }
    let view = app.orch.view("v").unwrap();
    let html = app.orch.read(|s| s.version("v", view.current_version).map(|v| v.html).unwrap_or_default());
    println!("view v{} '{}' uses connectors.call: {}", view.current_version, view.title, html.contains("connectors.call"));
    let reply: Vec<&str> = items.iter().filter(|i| i.kind == ItemKind::AssistantMessage).map(|i| i.text.as_str()).collect();
    println!("reply: {}", reply.last().copied().unwrap_or_default().chars().take(600).collect::<String>());
    let all = serde_json::to_string(&items)?;
    println!("secret in conversation: {}", all.contains("Portail-2026!") || all.contains(KEY));

    // The site changes: the view's next call fails and Beseem starts one repair turn.
    REDESIGNED.store(true, std::sync::atomic::Ordering::SeqCst);
    let Some(connector) = app.connectors.for_workspace("ws").into_iter().next() else { anyhow::bail!("no connector") };
    let action = connector.manifest.actions.iter().find(|a| a.kind == ConnectorActionKind::Read).unwrap().id.clone();
    let call = |caller: &str| beseem_server::connectors::service::CallRequest {
        connector_id: connector.id.clone(), workspace_id: "ws".into(), action_id: action.clone(), input: json!({}),
        caller: caller.into(), idempotency_key: None, repair_in: Some("v".into()),
    };
    let failed = app.connectors.call(call("view:v")).await?;
    println!("after redesign: {:?} {:?} repair={:?}", failed.status, failed.error, failed.repair_run_id);
    let Some(repair) = failed.repair_run_id else { anyhow::bail!("no repair started") };
    let started = Instant::now();
    while app.orch.run(&repair).is_some_and(|r| r.status.is_active()) && started.elapsed() < Duration::from_secs(900) {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let run = app.orch.run(&repair).unwrap();
    println!("repair {:?} {:?} in {}s", run.status, run.error, started.elapsed().as_secs());
    let items = app.orch.read(|s| s.items("v", 300));
    let tools: Vec<String> = items.iter().filter(|i| i.run_id == repair && i.kind == ItemKind::ToolCall)
        .map(|i| format!("{}:{:?}", i.tool_name.clone().unwrap_or_default(), i.tool_status.unwrap())).collect();
    println!("repair tools: {}", tools.join(", "));
    let reply: Vec<&str> = items.iter().filter(|i| i.run_id == repair && i.kind == ItemKind::AssistantMessage).map(|i| i.text.as_str()).collect();
    println!("repair reply: {}", reply.join(" / ").chars().take(600).collect::<String>());
    let repaired = app.connectors.connector(&connector.id).unwrap();
    let again = app.connectors.call(call("view:v")).await?;
    println!("connector v{} -> v{}; call now: {:?} {}", connector.version, repaired.version, again.status,
        serde_json::to_string(&again.output).unwrap_or_default().chars().take(400).collect::<String>());
    server.shutdown.cancel();
    app.stop().await;
    Ok(())
}
