//! Wires the orchestrator, the outbox worker, providers and accounts together.

use crate::db::Database;
use crate::mcp::McpGateway;
use crate::orchestrator::Orchestrator;
use crate::providers::accounts::AccountService;
use crate::providers::claude::ClaudeAdapter;
use crate::providers::codex::CodexAdapter;
use crate::providers::fake::FakeAdapter;
use crate::providers::runtimes::{RuntimeManager, RuntimeSpec};
use crate::providers::Adapters;
use crate::runs::RunExecutor;
use crate::worker::EffectWorker;
use anyhow::Result;
use beseem_core::{ProviderKind, Signal};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;

#[derive(Clone)]
pub struct AppConfig {
    pub data_dir: PathBuf,
    /// In-memory database (tests).
    pub in_memory: bool,
    /// Simulated AI instead of Claude/Codex.
    pub fake_providers: bool,
    /// Replaces providers (tests).
    pub adapters: Option<Adapters>,
    /// npm registry for runtime downloads.
    pub registry: Option<String>,
    pub runtime_specs: Option<HashMap<ProviderKind, RuntimeSpec>>,
    pub worker_poll: Duration,
}

impl AppConfig {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            in_memory: false,
            fake_providers: false,
            adapters: None,
            registry: None,
            runtime_specs: None,
            worker_poll: Duration::from_secs(1),
        }
    }
}

pub struct App {
    pub config: AppConfig,
    pub orch: Arc<Orchestrator>,
    pub gateway: Arc<McpGateway>,
    pub runtimes: Arc<RuntimeManager>,
    pub accounts: Arc<AccountService>,
    pub executor: Arc<RunExecutor>,
    pub worker: Arc<EffectWorker<RunExecutor>>,
    base_url: Arc<Mutex<String>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl App {
    pub fn new(config: AppConfig) -> Result<Arc<Self>> {
        let db = Arc::new(if config.in_memory {
            Database::in_memory()?
        } else {
            Database::open(&config.data_dir.join("beseem.sqlite"))?
        });
        let orch = Arc::new(Orchestrator::new(db.clone()));
        let gateway = Arc::new(McpGateway::default());
        let adapters: Adapters = match &config.adapters {
            Some(adapters) => adapters.clone(),
            None if config.fake_providers => HashMap::from([
                (ProviderKind::Claude, Arc::new(FakeAdapter(ProviderKind::Claude)) as _),
                (ProviderKind::Codex, Arc::new(FakeAdapter(ProviderKind::Codex)) as _),
            ]),
            None => HashMap::from([
                (ProviderKind::Claude, Arc::new(ClaudeAdapter) as _),
                (ProviderKind::Codex, Arc::new(CodexAdapter) as _),
            ]),
        };
        let runtimes = Arc::new(RuntimeManager::new(config.data_dir.clone(), config.registry.clone(), config.runtime_specs.clone()));
        let fake = config.fake_providers || config.adapters.is_some();
        let accounts = Arc::new(AccountService::new(orch.clone(), config.data_dir.clone(), adapters.clone(), runtimes.clone(), fake));
        let base_url = Arc::new(Mutex::new("http://127.0.0.1:0".to_string()));
        let executor = Arc::new(RunExecutor::new(
            orch.clone(),
            accounts.clone(),
            adapters,
            gateway.clone(),
            config.data_dir.clone(),
            base_url.clone(),
        ));
        let worker = EffectWorker::new(db, executor.clone(), orch.effects_notify(), config.worker_poll);
        let interrupts = executor.clone();
        orch.on_signal(move |signal| match signal {
            Signal::InterruptRun(run_id) => interrupts.interrupt(&run_id),
        });
        Ok(Arc::new(Self { config, orch, gateway, runtimes, accounts, executor, worker, base_url, tasks: Mutex::new(Vec::new()) }))
    }

    pub fn set_base_url(&self, url: String) {
        *self.base_url.lock().unwrap_or_else(|p| p.into_inner()) = url;
    }

    pub async fn start(self: &Arc<Self>) -> Result<()> {
        self.worker.recover().await?;
        let worker = self.worker.clone();
        self.executor.reconcile(|key| worker.status_of(key));
        let mut tasks = vec![self.worker.start()];
        let app = self.clone();
        tasks.push(tokio::spawn(async move {
            let mut ticks: u64 = 0;
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            interval.tick().await;
            loop {
                interval.tick().await;
                ticks += 1;
                // Runs that nothing will ever move again (e.g. a failed settle) are settled.
                let worker = app.worker.clone();
                app.executor.reconcile(|key| worker.status_of(key));
                if ticks.is_multiple_of(60) {
                    // The event log is a replay buffer: keep a week of it.
                    let _ = app.orch.prune_events(chrono::Duration::days(7), 1000);
                    app.update_runtimes().await;
                }
            }
        }));
        self.tasks.lock().unwrap_or_else(|p| p.into_inner()).extend(tasks);
        Ok(())
    }

    /// Updates the CLIs Beseem downloaded itself. Running turns keep their binary.
    pub async fn update_runtimes(&self) {
        if self.config.fake_providers {
            return;
        }
        for provider in ProviderKind::ALL {
            if self.runtimes.active(provider).is_none() {
                continue;
            }
            match self.runtimes.update(provider).await {
                Ok(Some(updated)) => {
                    self.accounts.invalidate_executables().await;
                    tracing::info!(provider = provider.as_str(), release = %updated.release, "runtime updated");
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(provider = provider.as_str(), %error, "runtime update failed"),
            }
        }
    }

    pub async fn stop(&self) {
        for task in self.tasks.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            task.abort();
        }
        self.accounts.dispose();
        self.worker.stop().await;
    }
}
