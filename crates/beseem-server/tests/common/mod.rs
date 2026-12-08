#![allow(dead_code)]

use beseem_core::decide::ReadModel;
use beseem_core::*;
use beseem_server::providers::Adapters;
use beseem_server::{App, AppConfig};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

pub struct Harness {
    pub app: Arc<App>,
    pub dir: tempfile::TempDir,
}

pub async fn harness() -> Harness {
    harness_with(None).await
}

pub async fn harness_with(adapters: Option<Adapters>) -> Harness {
    harness_config(|config| config.adapters = adapters).await
}

pub async fn harness_config(change: impl FnOnce(&mut AppConfig)) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let mut config = AppConfig::new(dir.path().to_path_buf());
    config.in_memory = true;
    config.fake_providers = true;
    config.google = None;
    config.microsoft = None;
    config.worker_poll = Duration::from_millis(20);
    change(&mut config);
    let app = App::new(config).unwrap();
    app.start().await.unwrap();
    Harness { app, dir }
}

impl Harness {
    pub fn dispatch(&self, mut command: Value) -> CommandResult {
        if command.get("commandId").is_none() {
            command["commandId"] = json!(uuid::Uuid::new_v4().to_string());
        }
        self.app.orch.dispatch(command)
    }

    /// A ready (simulated) account and a workspace using it.
    pub async fn setup_workspace(&self, name: &str) -> (String, String) {
        let account_id = format!("acc-{}", uuid::Uuid::new_v4());
        let account = self.app.accounts.add(&account_id, ProviderKind::Claude, "Test").await.unwrap();
        assert_eq!(account.status, AccountStatus::Ready);
        let workspace_id = format!("ws-{}", uuid::Uuid::new_v4());
        let result = self.dispatch(json!({ "type": "workspace.create", "workspaceId": workspace_id, "name": name }));
        assert!(result.ok, "{result:?}");
        (workspace_id, account_id)
    }

    pub fn create_view(&self, workspace_id: &str, view_id: &str, run_id: &str, need: &str) -> CommandResult {
        self.dispatch(json!({ "type": "view.create", "viewId": view_id, "runId": run_id, "workspaceId": workspace_id, "need": need }))
    }

    pub fn send(&self, view_id: &str, run_id: &str, text: &str) -> CommandResult {
        self.dispatch(json!({ "type": "view.sendMessage", "viewId": view_id, "runId": run_id, "text": text }))
    }

    pub fn run(&self, id: &str) -> Run {
        self.app.orch.run(id).unwrap()
    }

    pub fn view(&self, id: &str) -> View {
        self.app.orch.view(id).unwrap()
    }

    pub fn items(&self, view_id: &str) -> Vec<Item> {
        self.app.orch.read(|s| s.items(view_id, 500))
    }

    pub fn version_html(&self, view_id: &str, version: u32) -> String {
        self.app.orch.read(|s| s.version(view_id, version)).unwrap().html
    }

    pub async fn drain(&self) {
        self.app.worker.drain(Duration::from_secs(10)).await.unwrap();
    }

    pub async fn wait_run(&self, run_id: &str, status: RunStatus) {
        wait_for(|| self.app.orch.run(run_id).is_some_and(|r| r.status == status)).await;
    }

    pub async fn close(self) {
        self.app.stop().await;
    }
}

pub async fn wait_for(check: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "wait_for timed out");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
