//! Connectors of a workspace: their script versions, what the user approved, their
//! journal, and the checks every call goes through (paused, approval, daily limits,
//! repeated writes). Runs of one connector happen one at a time (they share a session).

use super::engine::{read_manifest, run_action, RunReport, RunSpec};
use crate::logins::LoginService;
use crate::orchestrator::{Commit, Orchestrator};
use crate::util::now_iso;
use anyhow::{anyhow, bail, Result};
use beseem_core::decide::Write;
use beseem_core::*;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const RUN_TIMEOUT: Duration = Duration::from_secs(120);
/// Keep the journal light: what a writing call sent and got back, up to this size.
const MAX_JOURNAL_VALUE_BYTES: usize = 64_000;

pub struct SaveRequest {
    pub connector_id: Option<String>,
    pub workspace_id: String,
    pub login_id: Option<String>,
    pub script: String,
    /// "ai" or "user".
    pub author: String,
}

pub struct CallRequest {
    pub connector_id: String,
    /// The caller's workspace: a connector serves its own workspace only.
    pub workspace_id: String,
    pub action_id: String,
    pub input: Value,
    pub caller: String,
    pub idempotency_key: Option<String>,
}

/// What a call gave: the result, or why it did not run or failed.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallOutcome {
    pub run_id: String,
    pub status: ConnectorRunStatus,
    pub output: Option<Value>,
    /// Machine-readable reason (`paused`, `needs_approval`, `daily_limit`, `login_not_ready`, `failed`).
    pub code: Option<String>,
    pub error: Option<String>,
    /// For the AI that writes or repairs the script.
    pub logs: Vec<String>,
    pub blocked: Vec<String>,
}

pub struct ConnectorService {
    orch: Arc<Orchestrator>,
    logins: Arc<LoginService>,
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

fn capped(value: &Value) -> Value {
    if value.to_string().len() <= MAX_JOURNAL_VALUE_BYTES {
        value.clone()
    } else {
        Value::String("(too big to keep in the journal)".into())
    }
}

fn day_start() -> String {
    chrono::Utc::now().format("%Y-%m-%dT00:00:00.000Z").to_string()
}

impl ConnectorService {
    pub fn new(orch: Arc<Orchestrator>, logins: Arc<LoginService>) -> Self {
        Self { orch, logins, locks: Mutex::new(HashMap::new()) }
    }

    pub fn connector(&self, id: &str) -> Option<Connector> {
        self.orch.read(|s| s.connector(id))
    }

    pub fn for_workspace(&self, workspace_id: &str) -> Vec<Connector> {
        self.orch.read(|s| s.connectors()).into_iter().filter(|c| c.workspace_id == workspace_id).collect()
    }

    pub fn script(&self, connector: &Connector) -> Option<String> {
        self.orch.read(|s| s.connector_script(&connector.id, connector.version))
    }

    /// A login the workspace may use (for a connector of that workspace).
    fn workspace_login(&self, workspace_id: &str, login_id: &str) -> Result<SiteLogin> {
        let login = self.orch.read(|s| s.login(login_id)).ok_or_else(|| anyhow!("No login has the id {login_id}."))?;
        if !login.workspace_ids.iter().any(|w| w == workspace_id) {
            bail!("The login {login_id} is not shared with this workspace.");
        }
        Ok(login)
    }

    fn sites(&self, connector: &Connector, login: Option<&SiteLogin>) -> Vec<String> {
        let mut hosts: Vec<String> = login.map(|l| vec![l.domain.clone()]).unwrap_or_default();
        for host in &connector.manifest.hosts {
            let own = login.is_some_and(|l| domain_matches(&l.domain, host));
            if (own || connector.approved_hosts.contains(host)) && !hosts.contains(host) {
                hosts.push(host.clone());
            }
        }
        hosts
    }

    fn publish(&self, connector: Connector) -> Result<Connector> {
        let published = connector.clone();
        self.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::ConnectorUpserted { connector }]))))?;
        Ok(published)
    }

    /// Creates a connector or a new version of its script. New reading actions work right
    /// away; writing actions and other sites wait for the user's approval.
    pub fn save(&self, request: SaveRequest) -> Result<Connector> {
        let manifest = read_manifest(&request.script)?;
        if let Some(login_id) = &request.login_id {
            self.workspace_login(&request.workspace_id, login_id)?;
        }
        let existing = request.connector_id.as_deref().and_then(|id| self.connector(id));
        if let Some(existing) = &existing {
            if existing.workspace_id != request.workspace_id {
                bail!("This connector belongs to another workspace.");
            }
        }
        let now = now_iso();
        let id = request.connector_id.clone().unwrap_or_else(|| format!("connector_{}", uuid::Uuid::new_v4().simple()));
        if !beseem_core::commands::is_valid_id(&id) {
            bail!("Invalid connector id.");
        }
        let version = existing.as_ref().map(|c| c.version + 1).unwrap_or(1);
        let connector = Connector {
            id: id.clone(),
            workspace_id: request.workspace_id.clone(),
            name: if manifest.name.is_empty() { existing.as_ref().map(|c| c.name.clone()).unwrap_or_else(|| "Connector".into()) } else { manifest.name.clone() },
            login_id: request.login_id.clone().or_else(|| existing.as_ref().and_then(|c| c.login_id.clone())),
            version,
            manifest,
            approved_hosts: existing.as_ref().map(|c| c.approved_hosts.clone()).unwrap_or_default(),
            approved_writes: existing.as_ref().map(|c| c.approved_writes.clone()).unwrap_or_default(),
            paused: existing.as_ref().is_some_and(|c| c.paused),
            last_run_at: existing.as_ref().and_then(|c| c.last_run_at.clone()),
            last_error: None,
            created_at: existing.as_ref().map(|c| c.created_at.clone()).unwrap_or_else(|| now.clone()),
            updated_at: now.clone(),
        };
        let write = Write::InsertConnectorVersion { connector_id: id, version, script: request.script, author: request.author, at: now };
        let published = connector.clone();
        self.orch.commit(|_| Ok(Some(Commit { writes: vec![write], events: vec![DomainEvent::ConnectorUpserted { connector }], ..Default::default() })))?;
        Ok(published)
    }

    /// The user allows sites and writing actions (their current code).
    pub fn approve(&self, id: &str, hosts: &[String], writes: &[String]) -> Result<Connector> {
        let mut connector = self.connector(id).ok_or_else(|| anyhow!("not_found"))?;
        for host in hosts {
            if connector.manifest.hosts.contains(host) && !connector.approved_hosts.contains(host) {
                connector.approved_hosts.push(host.clone());
            }
        }
        for action_id in writes {
            let action = connector.manifest.actions.iter().find(|a| &a.id == action_id && a.kind == ConnectorActionKind::Write).cloned();
            let Some(action) = action else { bail!("unknown_action") };
            connector.approved_writes.retain(|w| &w.action_id != action_id);
            connector.approved_writes.push(ApprovedWrite { action_id: action.id, source_hash: action.source_hash });
        }
        connector.updated_at = now_iso();
        self.publish(connector)
    }

    /// The user withdraws a writing action's approval.
    pub fn revoke(&self, id: &str, action_id: &str) -> Result<Connector> {
        let mut connector = self.connector(id).ok_or_else(|| anyhow!("not_found"))?;
        connector.approved_writes.retain(|w| w.action_id != action_id);
        connector.updated_at = now_iso();
        self.publish(connector)
    }

    pub fn set_paused(&self, id: &str, paused: bool) -> Result<Connector> {
        let connector = self.connector(id).ok_or_else(|| anyhow!("not_found"))?;
        self.publish(Connector { paused, updated_at: now_iso(), ..connector })
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        self.connector(id).ok_or_else(|| anyhow!("not_found"))?;
        self.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::ConnectorRemoved { connector_id: id.into() }]))))
    }

    pub fn journal(&self, id: &str, limit: u32) -> Vec<ConnectorRun> {
        self.orch.read(|s| s.connector_runs(id, limit))
    }

    fn record(&self, run: ConnectorRun, connector: Option<Connector>) -> Result<()> {
        let mut events = vec![DomainEvent::ConnectorRunRecorded { run }];
        if let Some(connector) = connector {
            events.push(DomainEvent::ConnectorUpserted { connector });
        }
        self.orch.commit(|_| Ok(Some(Commit::events(events))))
    }

    /// Runs an action of a saved connector, after every check.
    pub async fn call(&self, request: CallRequest) -> Result<CallOutcome> {
        let connector = self.connector(&request.connector_id).filter(|c| c.workspace_id == request.workspace_id);
        let connector = connector.ok_or_else(|| anyhow!("No connector {} in this workspace.", request.connector_id))?;
        let action = connector.manifest.actions.iter().find(|a| a.id == request.action_id).cloned();
        let action = action.ok_or_else(|| anyhow!("The connector has no action {}.", request.action_id))?;
        let started_at = now_iso();
        let run_id = format!("crun_{}", uuid::Uuid::new_v4().simple());
        let keep_input = action.kind == ConnectorActionKind::Write;
        let base = ConnectorRun {
            id: run_id.clone(),
            connector_id: connector.id.clone(),
            action_id: action.id.clone(),
            kind: action.kind,
            version: connector.version,
            status: ConnectorRunStatus::Refused,
            caller: request.caller.clone(),
            input: keep_input.then(|| capped(&request.input)),
            output: None,
            idempotency_key: request.idempotency_key.clone(),
            error: None,
            started_at: started_at.clone(),
            finished_at: started_at.clone(),
        };
        let refuse = |code: &str, error: String| -> Result<CallOutcome> {
            self.record(ConnectorRun { error: Some(error.clone()), ..base.clone() }, None)?;
            Ok(CallOutcome { run_id: run_id.clone(), status: ConnectorRunStatus::Refused, output: None, code: Some(code.into()), error: Some(error), logs: vec![], blocked: vec![] })
        };

        // A repeated writing call (same key) gets the first result back, without acting twice.
        if let Some(key) = &request.idempotency_key {
            if let Some(done) = self.orch.read(|s| s.connector_run_by_key(&connector.id, &action.id, key)) {
                return Ok(CallOutcome { run_id: done.id, status: done.status, output: done.output, code: None, error: None, logs: vec![], blocked: vec![] });
            }
        }
        if connector.paused {
            return refuse("paused", "The user paused this connector.".into());
        }
        if !connector.allowed(&action) {
            return refuse("needs_approval", format!("The writing action {} waits for the user's approval (Connections page).", action.id));
        }
        let limit = if action.kind == ConnectorActionKind::Write { MAX_CONNECTOR_WRITES_PER_DAY } else { MAX_CONNECTOR_READS_PER_DAY };
        if self.orch.read(|s| s.connector_runs_since(&connector.id, &action.id, &day_start())) >= limit {
            return refuse("daily_limit", format!("{} ran {limit} times today: that is the daily limit.", action.id));
        }
        let login = match &connector.login_id {
            Some(id) => match self.workspace_login(&connector.workspace_id, id) {
                Ok(login) if login.status == SiteLoginStatus::Ready => Some(login),
                Ok(_) => return refuse("login_not_ready", "The login is not ready: the user must fill it in or check it (Connections page).".into()),
                Err(error) => return refuse("login_not_ready", error.to_string()),
            },
            None => None,
        };
        let Some(script) = self.script(&connector) else { bail!("The connector's script is missing.") };

        // One run at a time per connector: they share the site's session.
        let lock = self.locks.lock().unwrap_or_else(|p| p.into_inner()).entry(connector.id.clone()).or_default().clone();
        let _guard = lock.lock().await;
        let hosts = self.sites(&connector, login.as_ref());
        let report = run_action(
            self.logins.clone(),
            RunSpec { script, action: action.id.clone(), input: request.input.clone(), hosts, login: login.clone(), timeout: RUN_TIMEOUT },
        )
        .await;
        if report.login_failed {
            if let Some(login) = &login {
                self.logins.mark_attention(&login.id)?;
            }
        }
        let finished_at = now_iso();
        let status = if report.error.is_none() { ConnectorRunStatus::Completed } else { ConnectorRunStatus::Failed };
        let run = ConnectorRun {
            status,
            output: keep_input.then(|| report.output.as_ref().map(capped)).flatten(),
            error: report.error.clone(),
            finished_at: finished_at.clone(),
            ..base
        };
        let latest = self.connector(&connector.id).unwrap_or(connector);
        let updated = Connector { last_run_at: Some(finished_at.clone()), last_error: report.error.clone(), updated_at: finished_at, ..latest };
        self.record(run, Some(updated))?;
        Ok(outcome(run_id, report))
    }

    /// Tries a script that is not saved, for the AI writing it: reading actions only, on
    /// the login's site (and sites already approved for that connector).
    pub async fn try_script(&self, workspace_id: &str, connector_id: Option<&str>, login_id: Option<&str>, script: String, action: &str, input: Value) -> Result<CallOutcome> {
        let manifest = read_manifest(&script)?;
        let kind = manifest.actions.iter().find(|a| a.id == action).map(|a| a.kind).ok_or_else(|| anyhow!("The script has no action {action}."))?;
        if kind != ConnectorActionKind::Read {
            bail!("Only reading actions can be tried; a writing action runs once saved and approved by the user.");
        }
        let saved = connector_id.and_then(|id| self.connector(id)).filter(|c| c.workspace_id == workspace_id);
        let login = match login_id.map(str::to_string).or_else(|| saved.as_ref().and_then(|c| c.login_id.clone())) {
            Some(id) => {
                let login = self.workspace_login(workspace_id, &id)?;
                if login.status != SiteLoginStatus::Ready {
                    bail!("The login is not ready: the user must fill it in first.");
                }
                Some(login)
            }
            None => None,
        };
        let probe = Connector {
            id: String::new(),
            workspace_id: workspace_id.into(),
            name: String::new(),
            login_id: None,
            version: 0,
            manifest,
            approved_hosts: saved.map(|c| c.approved_hosts).unwrap_or_default(),
            approved_writes: vec![],
            paused: false,
            last_run_at: None,
            last_error: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let hosts = self.sites(&probe, login.as_ref());
        if hosts.is_empty() {
            bail!("The script can reach no site: give it a login, or have the user approve its sites first.");
        }
        let report = run_action(self.logins.clone(), RunSpec { script, action: action.into(), input, hosts, login, timeout: RUN_TIMEOUT }).await;
        Ok(outcome(String::new(), report))
    }
}

fn outcome(run_id: String, report: RunReport) -> CallOutcome {
    let failed = report.error.is_some();
    CallOutcome {
        run_id,
        status: if failed { ConnectorRunStatus::Failed } else { ConnectorRunStatus::Completed },
        output: report.output,
        code: failed.then(|| if report.login_failed { "login_failed".to_string() } else { "failed".to_string() }),
        error: report.error,
        logs: report.logs,
        blocked: report.blocked,
    }
}
