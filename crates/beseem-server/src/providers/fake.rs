//! Deterministic provider for tests and for running Beseem without an AI account
//! (BESEEM_FAKE_PROVIDER=1). Prompt keywords drive it: "[slow]" waits until
//! interrupted, "[fail]" fails; otherwise it writes a small canvas echoing the prompt.

use super::{ProviderAdapter, ProviderEvent, TurnInput};
use beseem_core::rpc::ModelOption;
use beseem_core::{Account, ProviderKind, ToolCallStatus};
use serde_json::json;
use tokio::sync::mpsc;

pub struct FakeAdapter(pub ProviderKind);

impl ProviderAdapter for FakeAdapter {
    fn kind(&self) -> ProviderKind {
        self.0
    }

    fn models(&self, _account: &Account) -> Vec<ModelOption> {
        vec![ModelOption { id: String::new(), label: "Démo".into(), hint: "réponses simulées".into() }]
    }

    fn run_turn(&self, input: TurnInput) -> mpsc::Receiver<ProviderEvent> {
        let (tx, rx) = mpsc::channel(64);
        tokio::spawn(async move {
            let session = input.resume_session_id.clone().unwrap_or_else(|| format!("fake-{}", uuid::Uuid::new_v4()));
            let _ = tx.send(ProviderEvent::Session(session)).await;
            let _ = tx.send(ProviderEvent::Text { key: "t1".into(), text: "Je m'en occupe".into(), done: false }).await;
            if input.prompt.contains("[slow]") {
                input.cancel.cancelled().await;
                return;
            }
            if input.prompt.contains("[fail]") {
                let _ = tx.send(ProviderEvent::Failed("Échec simulé.".into())).await;
                return;
            }
            let tool = |key: &str, name: &str, status| ProviderEvent::Tool { key: key.into(), name: name.into(), status };
            let _ = tx.send(tool("c1", "store_set", ToolCallStatus::Running)).await;
            input.toolkit.call("store_set", json!({ "key": "dernier_message", "value": input.prompt })).await;
            let _ = tx.send(tool("c1", "store_set", ToolCallStatus::Completed)).await;

            let _ = tx.send(tool("c2", "view_write", ToolCallStatus::Running)).await;
            let escaped = input.prompt.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            let html = format!(
                "<!doctype html><html><head><meta charset=\"utf-8\"><title>Démo</title></head><body style=\"font-family:system-ui;padding:24px\">\
                 <h1>Vue de démonstration</h1><p id=\"need\">{escaped}</p><p id=\"saved\"></p>\
                 <script>beseem.store.get(\"dernier_message\").then(v => document.getElementById(\"saved\").textContent = \"Enregistré : \" + v);</script>\
                 </body></html>"
            );
            let written = input.toolkit.call("view_write", json!({ "html": html, "summary": "Première version de la vue" })).await;
            let status = if written.is_error { ToolCallStatus::Failed } else { ToolCallStatus::Completed };
            let _ = tx.send(tool("c2", "view_write", status)).await;
            let _ = tx.send(ProviderEvent::Text { key: "t1".into(), text: "Je m'en occupe. La vue est prête.".into(), done: true }).await;
            let _ = tx.send(ProviderEvent::Completed).await;
        });
        rx
    }
}
