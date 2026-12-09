//! Deterministic provider for tests and for running Beseem without an AI account
//! (BESEEM_FAKE_PROVIDER=1). Prompt keywords drive it: "[slow]" waits until
//! interrupted, "[login]" asks for a website login, "[connector]" saves a demo connector, "[google]" asks to connect Google, "[listening]" waits until a message sent meanwhile steers it (or until
//! interrupted), "[fail]" fails; otherwise it writes a small canvas echoing the prompt.

use super::{ProviderAdapter, ProviderEvent, TurnInput};
use crate::tools::ToolkitKind;
use beseem_core::rpc::ModelOption;
use beseem_core::{Account, Message, ProviderKind, ToolCallStatus};
use serde_json::json;
use tokio::sync::mpsc;

pub struct FakeAdapter(pub ProviderKind);

impl ProviderAdapter for FakeAdapter {
    fn kind(&self) -> ProviderKind {
        self.0
    }

    fn models(&self, _account: &Account) -> Vec<ModelOption> {
        vec![ModelOption { id: String::new(), label: Message::new("model.demo"), hint: Some(Message::new("model.hint.demo")) }]
    }

    fn can_steer(&self) -> bool {
        true
    }

    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent> {
        let (tx, rx) = mpsc::channel(64);
        tokio::spawn(async move {
            let session = input.resume_session_id.clone().unwrap_or_else(|| format!("fake-{}", uuid::Uuid::new_v4()));
            let _ = tx.send(ProviderEvent::Session(session)).await;
            let _ = tx.send(ProviderEvent::Text { key: "t1".into(), text: "On it".into(), done: false }).await;
            if input.prompt.contains("[slow]") {
                input.cancel.cancelled().await;
                return;
            }
            if input.prompt.contains("[listening]") {
                // Waits; a message sent meanwhile is taken and answered, ending the turn.
                let message = match &input.steer {
                    Some(inbox) => {
                        let mut inbox = inbox.lock().await;
                        tokio::select! {
                            message = inbox.recv() => message,
                            _ = input.cancel.cancelled() => None,
                        }
                    }
                    None => {
                        input.cancel.cancelled().await;
                        None
                    }
                };
                if let Some(message) = message {
                    let _ = tx.send(ProviderEvent::Steered(message.id)).await;
                    let _ = tx.send(ProviderEvent::Text { key: "t2".into(), text: format!("Noted: {}", message.text), done: true }).await;
                    let _ = tx.send(ProviderEvent::Completed).await;
                }
                return;
            }
            if input.prompt.contains("[fail]") || input.instructions.contains("[fail]") {
                let _ = tx.send(ProviderEvent::Failed(Message::raw("Simulated failure."))).await;
                return;
            }
            if input.toolkit.kind() == ToolkitKind::Consolidation {
                let text = super::fake_consolidation_turn(&input.toolkit).await;
                let _ = tx.send(ProviderEvent::Text { key: "m".into(), text, done: true }).await;
                let _ = tx.send(ProviderEvent::Completed).await;
                return;
            }
            if input.toolkit.kind() == ToolkitKind::Memory {
                let text = super::fake_memory_turn(&input.toolkit, &input.prompt).await;
                let _ = tx.send(ProviderEvent::Text { key: "m".into(), text, done: true }).await;
                let _ = tx.send(ProviderEvent::Completed).await;
                return;
            }
            if input.toolkit.kind() == ToolkitKind::Task {
                if input.instructions.contains("[slow]") {
                    input.cancel.cancelled().await;
                    return;
                }
                if !input.instructions.contains("[no result]") {
                    let input_line = input.prompt.lines().last().unwrap_or_default().to_string();
                    input.toolkit.call("task_result", json!({ "value": format!("Simulated result for {input_line}") })).await;
                }
                let _ = tx.send(ProviderEvent::Completed).await;
                return;
            }
            // The user's own words, without the turn's context block.
            let message = input.prompt.rsplit("</beseem-turn>

").next().unwrap_or(&input.prompt).to_string();
            let tool = |key: &str, name: &str, status| ProviderEvent::Tool { key: key.into(), name: name.into(), status };
            if message.contains("[connector]") {
                let script = r#"connector({ name: "Portail fournisseurs", start: "https://portail.exemple.fr/", hosts: ["portail.exemple.fr", "cdn.exemple-static.com"],
                  actions: {
                    invoices: { kind: "read", label: "Lire les factures", description: "Factures des 3 derniers mois", run() { return []; } },
                    mark_paid: { kind: "write", label: "Marquer une facture payée", description: "Coche « payée » sur la facture indiquée", run(input) { return true; } },
                  } });"#;
                input.toolkit.call("connector_save", json!({ "script": script })).await;
            }
            if message.contains("[google]") {
                let _ = tx.send(tool("g0", "service_request", ToolCallStatus::Running)).await;
                input
                    .toolkit
                    .call("service_request", json!({ "provider": "mail", "reason": "Lire vos e-mails de fournisseurs." }))
                    .await;
                input
                    .toolkit
                    .call("service_request", json!({ "provider": "google", "products": ["calendar"], "reason": "Caler les rendez-vous." }))
                    .await;
                let _ = tx.send(tool("g0", "service_request", ToolCallStatus::Completed)).await;
            }
            if message.contains("[login]") {
                let _ = tx.send(tool("c0", "login_request", ToolCallStatus::Running)).await;
                let args = json!({ "site": "https://portail.exemple.fr/connexion", "label": "Portail fournisseurs", "reason": "Pour lire vos factures chaque matin." });
                input.toolkit.call("login_request", args).await;
                let _ = tx.send(tool("c0", "login_request", ToolCallStatus::Completed)).await;
            }
            let _ = tx.send(tool("c1", "store_set", ToolCallStatus::Running)).await;
            input.toolkit.call("store_set", json!({ "key": "last_message", "value": message })).await;
            let _ = tx.send(tool("c1", "store_set", ToolCallStatus::Completed)).await;

            let _ = tx.send(tool("c2", "view_write", ToolCallStatus::Running)).await;
            let escaped = message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            let html = format!(
                "<!doctype html><html><head><meta charset=\"utf-8\"><title>Demo</title></head><body>\
                 <div class=\"bs-page bs-stagger\"><div class=\"bs-header\"><div><h1 class=\"bs-title\">Demo view</h1>\
                 <p class=\"bs-subtitle\" id=\"need\">{escaped}</p></div><button class=\"bs-btn bs-btn-primary\">Action</button></div>\
                 <div class=\"bs-grid\"><div class=\"bs-stat\"><div class=\"bs-stat-label\">Items</div><div class=\"bs-stat-value\">12</div>\
                 <div class=\"bs-stat-trend up\">+3 this week</div></div><div class=\"bs-card\"><div class=\"bs-card-title\">Saved</div>\
                 <p id=\"saved\" class=\"bs-muted\"></p></div></div></div>\
                 <script>beseem.store.get(\"last_message\").then(v => document.getElementById(\"saved\").textContent = \"Saved: \" + v);</script>\
                 </body></html>"
            );
            let written = input.toolkit.call("view_write", json!({ "html": html, "summary": "First version of the view" })).await;
            let status = if written.is_error { ToolCallStatus::Failed } else { ToolCallStatus::Completed };
            let _ = tx.send(tool("c2", "view_write", status)).await;
            let _ = tx.send(ProviderEvent::Text { key: "t1".into(), text: "On it. The view is ready.".into(), done: true }).await;
            let _ = tx.send(ProviderEvent::Completed).await;
        });
        rx
    }
}
