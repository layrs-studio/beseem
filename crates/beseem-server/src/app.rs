//! Wires the orchestrator, the outbox worker, providers and accounts together.

use crate::db::Database;
use crate::mcp::McpGateway;
use crate::memory::{EffectRouter, MemoryService, ModelCaller};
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
use beseem_core::{parse_time, ProviderKind, Signal, TaskTrigger};
use chrono::Timelike;
use sha2::Digest;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;

/// Another Beseem already uses this data folder.
#[derive(Debug, thiserror::Error)]
#[error("Beseem is already running (data folder {0}).")]
pub struct AlreadyRunning(pub String);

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
    /// Beseem's Google OAuth client (None: the Google connector is not offered).
    pub google: Option<crate::services::google::GoogleConfig>,
    /// Beseem's Microsoft OAuth client (None: Outlook is not offered).
    pub microsoft: Option<crate::services::microsoft::MicrosoftConfig>,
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
            google: crate::services::google::GoogleConfig::from_env(),
            microsoft: crate::services::microsoft::MicrosoftConfig::from_env(),
        }
    }
}

pub struct App {
    /// Held for the app's lifetime: one Beseem per data folder.
    _instance_lock: Option<std::fs::File>,
    pub config: AppConfig,
    pub orch: Arc<Orchestrator>,
    pub gateway: Arc<McpGateway>,
    pub runtimes: Arc<RuntimeManager>,
    pub accounts: Arc<AccountService>,
    pub executor: Arc<RunExecutor>,
    pub memory: Arc<MemoryService>,
    pub logins: Arc<crate::logins::LoginService>,
    pub connectors: Arc<crate::connectors::service::ConnectorService>,
    pub sources: Arc<crate::sources::SourceService>,
    pub worker: Arc<EffectWorker<EffectRouter>>,
    base_url: Arc<Mutex<String>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl App {
    pub fn new(config: AppConfig) -> Result<Arc<Self>> {
        let instance_lock = if config.in_memory {
            None
        } else {
            std::fs::create_dir_all(&config.data_dir)?;
            let file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(config.data_dir.join("beseem.lock"))?;
            match file.try_lock() {
                Ok(()) => Some(file),
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(AlreadyRunning(config.data_dir.display().to_string()).into())
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        };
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
        let vault = if config.in_memory { crate::vault::Vault::in_memory()? } else { crate::vault::Vault::open(&config.data_dir)? };
        let logins = Arc::new(crate::logins::LoginService::new(orch.clone(), vault));
        let connectors = Arc::new(crate::connectors::service::ConnectorService::new(orch.clone(), logins.clone(), config.data_dir.join("browsers"), config.google.clone(), config.microsoft.clone()));
        connectors.expire_stale_confirmations()?;
        let sources = Arc::new(crate::sources::SourceService::new(orch.clone(), connectors.clone()));
        let base_url = Arc::new(Mutex::new("http://127.0.0.1:0".to_string()));
        let executor = Arc::new(RunExecutor::new(
            orch.clone(),
            accounts.clone(),
            adapters.clone(),
            gateway.clone(),
            config.data_dir.clone(),
            base_url.clone(),
            connectors.clone(),
        ));
        let memory = Arc::new(MemoryService {
            orch: orch.clone(),
            models: ModelCaller {
                orch: orch.clone(),
                accounts: accounts.clone(),
                adapters,
                gateway: gateway.clone(),
                data_dir: config.data_dir.clone(),
                base_url: base_url.clone(),
                connectors: Some(connectors.clone()),
            },
        });
        let router = Arc::new(EffectRouter { runs: executor.clone(), memory: memory.clone() });
        let worker = EffectWorker::new(db, router, orch.effects_notify(), config.worker_poll);
        let interrupts = executor.clone();
        orch.on_signal(move |signal| match signal {
            Signal::InterruptRun(run_id) => interrupts.interrupt(&run_id),
            Signal::SteerRun(run_id) => interrupts.steer(&run_id),
        });
        Ok(Arc::new(Self { _instance_lock: instance_lock, config, orch, gateway, runtimes, accounts, executor, memory, logins, connectors, sources, worker, base_url, tasks: Mutex::new(Vec::new()) }))
    }

    pub fn base_url(&self) -> String {
        self.base_url.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn set_base_url(&self, url: String) {
        *self.base_url.lock().unwrap_or_else(|p| p.into_inner()) = url;
    }

    pub async fn start(self: &Arc<Self>) -> Result<()> {
        let closed = self.connectors.sweep_orphans().await;
        if closed > 0 {
            tracing::info!("closed {closed} invisible browser(s) left running by a previous crash");
        }
        self.worker.recover().await?;
        let worker = self.worker.clone();
        self.executor.reconcile(|key| worker.status_of(key));
        let mut tasks = vec![self.worker.start()];
        self.schedule_tasks(chrono::Local::now());
        // A daily consolidation missed while Beseem was closed runs now.
        self.memory.schedule_consolidations(chrono::Local::now());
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
                app.schedule_tasks(chrono::Local::now());
                app.memory.schedule_consolidations(chrono::Local::now());
                // Connector events: checked in the background, one check at a time.
                let connectors = app.connectors.clone();
                tokio::spawn(async move { connectors.check_events().await });
                // Sources due for a refresh, in the background, one pass at a time.
                let sources = app.sources.clone();
                tokio::spawn(async move { sources.sync_due().await });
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

    /// Queues the scheduled task runs that are due at `now`. Each slot (an interval
    /// period, or a day) maps to a fixed command id, so it runs at most once however
    /// often this is called; slots missed while Beseem was closed are not replayed.
    pub fn schedule_tasks(&self, now: chrono::DateTime<chrono::Local>) -> usize {
        let views = self.orch.read(|s| {
            let live: Vec<String> = s.workspaces().into_iter().filter(|w| w.archived_at.is_none()).map(|w| w.id).collect();
            s.views().into_iter().filter(|v| v.archived_at.is_none() && live.contains(&v.workspace_id)).collect::<Vec<_>>()
        });
        let epoch_minutes = now.timestamp() / 60;
        let local_minutes = now.hour() * 60 + now.minute();
        let mut queued = 0;
        for view in views {
            for task in view.tasks.iter().filter(|t| t.definition.enabled) {
                let slot = match &task.definition.trigger {
                    TaskTrigger::Manual | TaskTrigger::ConnectorEvent { .. } => continue,
                    TaskTrigger::Interval { minutes } => format!("i{minutes}:{}", epoch_minutes / i64::from((*minutes).max(1))),
                    TaskTrigger::Daily { time } => match parse_time(time) {
                        Some(at) if local_minutes >= at => format!("d{time}:{}", now.format("%Y-%m-%d")),
                        _ => continue,
                    },
                };
                let digest = sha2::Sha256::digest(format!("{}:{}:{slot}", view.id, task.definition.id));
                let hash: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
                let result = self.orch.dispatch(serde_json::json!({
                    "type": "view.task.run", "commandId": format!("sched-{hash}"),
                    "viewId": view.id, "taskId": task.definition.id, "runId": format!("run-sched-{hash}"),
                }));
                if result.replayed {
                    continue;
                }
                if result.ok {
                    queued += 1;
                } else {
                    tracing::warn!(view = view.id, task = task.definition.id, code = ?result.code, "scheduled task refused");
                }
            }
        }
        queued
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
        let tasks: Vec<_> = self.tasks.lock().unwrap_or_else(|p| p.into_inner()).drain(..).collect();
        for task in &tasks {
            task.abort();
        }
        // Wait until aborted tasks are dropped: they hold references to the app (and its
        // instance lock) that must be gone once stop() returns.
        for task in tasks {
            let _ = task.await;
        }
        self.accounts.dispose();
        self.worker.stop().await;
    }
}
