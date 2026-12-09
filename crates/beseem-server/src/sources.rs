//! Workspace sources: a connector's reading action, refreshed on a schedule into data the
//! workspace's views and tasks read (instead of each calling the site). A refresh goes
//! through the connector's usual checks and journal, then verify, extract, validate; when
//! the result has the same fingerprint as before, nothing is written.

use crate::connectors::service::{CallRequest, ConnectorService};
use crate::orchestrator::{Commit, Orchestrator};
use crate::util::now_iso;
use anyhow::{anyhow, bail, Result};
use beseem_core::sources::MAX_SOURCES_PER_WORKSPACE;
use beseem_core::*;
use serde_json::Value;
use sha2::Digest;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct SourceService {
    orch: Arc<Orchestrator>,
    connectors: Arc<ConnectorService>,
    /// A scheduled refresh is running (one pass at a time).
    syncing: AtomicBool,
}

/// The fingerprint of a source's data: same fingerprint, nothing changed.
pub fn fingerprint(data: &Value) -> String {
    format!("{:x}", sha2::Sha256::digest(data.to_string().as_bytes()))
}

impl SourceService {
    pub fn new(orch: Arc<Orchestrator>, connectors: Arc<ConnectorService>) -> Self {
        Self { orch, connectors, syncing: AtomicBool::new(false) }
    }

    pub fn list(&self, workspace_id: &str) -> Vec<Source> {
        self.orch.read(|s| s.sources()).into_iter().filter(|s| s.workspace_id == workspace_id).collect()
    }

    /// A source and its data (None until its first refresh).
    pub fn read(&self, workspace_id: &str, id: &str) -> Result<(Source, Option<Value>)> {
        self.orch.read(|s| {
            let source = s.source(workspace_id, id).ok_or_else(|| anyhow!("No source {id} in this workspace."))?;
            Ok((source, s.source_data(workspace_id, id)))
        })
    }

    /// The sources a view may read: those whose connection it may use.
    pub fn list_for_view(&self, view: &View) -> Vec<Source> {
        self.list(&view.workspace_id).into_iter().filter(|s| view.connector_access.allows(&s.definition.connector_id)).collect()
    }

    /// A source of the view's workspace, if the view may use its connection.
    pub fn read_for_view(&self, view: &View, id: &str) -> Result<(Source, Option<Value>)> {
        let (source, data) = self.read(&view.workspace_id, id)?;
        if !view.connector_access.allows(&source.definition.connector_id) {
            bail!("The source {id} reads a connection this view may not use: the user can allow it in the view's settings (Connections tab).");
        }
        Ok((source, data))
    }

    /// Creates or changes a source. A changed definition is refreshed at the next pass.
    pub fn define(&self, workspace_id: &str, definition: SourceDefinition) -> Result<Source> {
        let definition = definition.normalized().map_err(|e| anyhow!(e))?;
        let connector = self.connectors.connector(&definition.connector_id).filter(|c| c.workspace_id == workspace_id);
        let connector = connector.ok_or_else(|| anyhow!("No connector {} in this workspace.", definition.connector_id))?;
        match connector.manifest.actions.iter().find(|a| a.id == definition.action_id) {
            Some(a) if a.kind == ConnectorActionKind::Read => {}
            Some(_) => bail!("{} writes: a source reads only.", definition.action_id),
            None => bail!("The connector has no action {}.", definition.action_id),
        }
        let mut saved = None;
        self.orch.commit(|s| {
            let existing = s.source(workspace_id, &definition.id);
            if existing.is_none() && s.sources().iter().filter(|x| x.workspace_id == workspace_id).count() >= MAX_SOURCES_PER_WORKSPACE {
                bail!("This workspace has {MAX_SOURCES_PER_WORKSPACE} sources: remove one first.");
            }
            let now = now_iso();
            let changed = existing.as_ref().is_none_or(|e| e.definition != definition);
            let source = match existing {
                // Same definition: nothing to do.
                Some(e) if !changed => e,
                Some(e) => Source { definition: definition.clone(), checked_at: None, last_error: None, updated_at: now, ..e },
                None => Source {
                    workspace_id: workspace_id.into(),
                    definition: definition.clone(),
                    status: SourceStatus::New,
                    fingerprint: None,
                    item_count: 0,
                    synced_at: None,
                    checked_at: None,
                    last_error: None,
                    created_at: now.clone(),
                    updated_at: now,
                },
            };
            saved = Some(source.clone());
            Ok(changed.then(|| Commit::events(vec![DomainEvent::SourceUpserted { source }])))
        })?;
        saved.ok_or_else(|| anyhow!("not saved"))
    }

    pub fn remove(&self, workspace_id: &str, id: &str) -> Result<()> {
        self.orch.commit(|s| {
            if s.source(workspace_id, id).is_none() {
                bail!("not_found");
            }
            Ok(Some(Commit::events(vec![DomainEvent::SourceRemoved { workspace_id: workspace_id.into(), source_id: id.into() }])))
        })
    }

    /// Refreshes one source now. A failed refresh keeps the data of the one before.
    pub async fn sync(&self, workspace_id: &str, id: &str) -> Result<Source> {
        let (source, _) = self.read(workspace_id, id)?;
        let definition = source.definition.clone();
        let outcome = self
            .connectors
            .call(CallRequest {
                connector_id: definition.connector_id.clone(),
                workspace_id: workspace_id.into(),
                action_id: definition.action_id.clone(),
                input: definition.input.clone(),
                caller: format!("source:{id}"),
                idempotency_key: None,
                // A broken script is repaired when a view or a task uses it.
                repair_in: None,
            })
            .await;
        let extracted = match outcome {
            Ok(o) if o.status == ConnectorRunStatus::Completed => definition.extract(o.output.as_ref().unwrap_or(&Value::Null)),
            Ok(o) => Err(o.error.unwrap_or_else(|| "the connector did not run".into())),
            Err(e) => Err(e.to_string()),
        };
        let now = now_iso();
        let mut saved = None;
        self.orch.commit(|s| {
            // Removed or redefined meanwhile: this result is for nothing.
            let Some(current) = s.source(workspace_id, id).filter(|c| c.definition == definition) else { return Ok(None) };
            let (source, writes) = match &extracted {
                Err(error) => (Source { status: SourceStatus::Failed, last_error: Some(error.clone()), checked_at: Some(now.clone()), ..current }, vec![]),
                Ok(data) => {
                    let print = fingerprint(data);
                    let count = data.as_array().map(|a| a.len() as u32).unwrap_or(1);
                    if current.fingerprint.as_deref() == Some(print.as_str()) {
                        (Source { status: SourceStatus::Ready, last_error: None, checked_at: Some(now.clone()), ..current }, vec![])
                    } else {
                        let write = Write::SetSourceData { workspace_id: workspace_id.into(), source_id: id.into(), data: data.clone(), at: now.clone() };
                        let source = Source {
                            status: SourceStatus::Ready,
                            fingerprint: Some(print),
                            item_count: count,
                            synced_at: Some(now.clone()),
                            checked_at: Some(now.clone()),
                            last_error: None,
                            ..current
                        };
                        (source, vec![write])
                    }
                }
            };
            saved = Some(source.clone());
            Ok(Some(Commit { events: vec![DomainEvent::SourceUpserted { source }], writes, ..Default::default() }))
        })?;
        saved.ok_or_else(|| anyhow!("The source changed during its refresh."))
    }

    /// Refreshes every source that is due (never checked, or its interval passed), one
    /// pass at a time. Returns how many were refreshed.
    pub async fn sync_due(&self) -> usize {
        if self.syncing.swap(true, Ordering::AcqRel) {
            return 0;
        }
        let now = chrono::Utc::now();
        let due: Vec<Source> = self
            .orch
            .read(|s| s.sources())
            .into_iter()
            .filter(|s| {
                let every = chrono::Duration::minutes(i64::from(s.definition.every_minutes));
                s.checked_at.as_deref().and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()).is_none_or(|at| now - at.with_timezone(&chrono::Utc) >= every)
            })
            .filter(|s| self.connectors.connector(&s.definition.connector_id).is_some_and(|c| !c.paused))
            .collect();
        let mut done = 0;
        for source in due {
            match self.sync(&source.workspace_id, &source.definition.id).await {
                Ok(_) => done += 1,
                Err(error) => tracing::warn!(source = source.definition.id, "source refresh failed: {error:#}"),
            }
        }
        self.syncing.store(false, Ordering::Release);
        done
    }
}
