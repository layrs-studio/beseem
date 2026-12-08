//! Connector events: every minute, the connectors a task listens to are asked what
//! changed since last time, without any AI (a mailbox's next UID, Calendar's updates,
//! Drive's changes). What is new is recorded once, and each listening task whose filter
//! matches gets one run with the batch; open canvases get it live. Nothing is checked
//! when no task or open canvas listens.

use super::service::ConnectorService;
use crate::orchestrator::Commit;
use crate::services::mail::MailSettings;
use crate::services::ServiceError;
use crate::util::now_iso;
use beseem_core::*;
use serde_json::{json, Value};
use sha2::Digest;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

/// Runs of one task that connector events may start per day.
pub const MAX_EVENT_RUNS_PER_TASK_PER_DAY: u32 = 50;
/// Items given to one run (the newest ones).
const MAX_EVENTS_PER_RUN: usize = 20;
/// How long an open canvas' interest lasts without being renewed.
const WATCH_FOR: std::time::Duration = std::time::Duration::from_secs(180);

/// A task listening to an event of a connector.
#[derive(Debug, Clone)]
struct Listener {
    view_id: String,
    task_id: String,
    filter: String,
}

/// Same item, same key: the key carries what makes a change new (an event's update time).
fn event_key(kind: &str, data: &Value) -> Option<String> {
    let id = data["id"].as_str()?;
    Some(match kind {
        "calendar.changed" => format!("{id}@{}", data["updated"].as_str().unwrap_or_default()),
        "drive.changed" => format!("{id}@{}", data["modified"].as_str().unwrap_or_default()),
        _ => id.to_string(),
    })
}

impl ConnectorService {
    /// An open canvas of `workspace_id` listens to an event of one of its connectors:
    /// the connector is checked every minute for the next three minutes.
    pub fn watch(&self, workspace_id: &str, connector_id: &str, event: &str) -> anyhow::Result<()> {
        let connector = self.connector(connector_id).filter(|c| c.workspace_id == workspace_id).ok_or_else(|| anyhow::anyhow!("not_found"))?;
        if !connector.events().contains(&event) {
            anyhow::bail!("invalid_event");
        }
        let mut watched = self.watched.lock().unwrap_or_else(|p| p.into_inner());
        let now = std::time::Instant::now();
        watched.retain(|_, until| *until > now);
        watched.insert((connector_id.into(), event.into()), now + WATCH_FOR);
        Ok(())
    }

    /// The tasks listening to each (connector, event) of live views, for connectors that
    /// can report it and are not paused or waiting for a new sign-in.
    fn listeners(&self) -> BTreeMap<(String, String), Vec<Listener>> {
        let mut listeners = self.orch.read(|s| {
            let live: Vec<String> = s.workspaces().into_iter().filter(|w| w.archived_at.is_none()).map(|w| w.id).collect();
            let mut out: BTreeMap<(String, String), Vec<Listener>> = BTreeMap::new();
            for view in s.views().into_iter().filter(|v| v.archived_at.is_none() && live.contains(&v.workspace_id)) {
                for task in view.tasks.iter().filter(|t| t.definition.enabled) {
                    let TaskTrigger::ConnectorEvent { connector_id, event, filter } = &task.definition.trigger else { continue };
                    // "*": every connector of the view's workspace that reports the event.
                    let connectors = if connector_id == beseem_core::tasks::ANY_CONNECTOR {
                        s.connectors().into_iter().filter(|c| c.workspace_id == view.workspace_id).collect()
                    } else {
                        s.connector(connector_id).into_iter().collect::<Vec<_>>()
                    };
                    for connector in connectors {
                        let usable = connector.workspace_id == view.workspace_id
                            && !connector.paused
                            && !connector.service.as_ref().is_some_and(|svc| svc.needs_reconnect)
                            && connector.events().contains(&event.as_str());
                        if usable {
                            out.entry((connector.id.clone(), event.clone())).or_default().push(Listener {
                                view_id: view.id.clone(),
                                task_id: task.definition.id.clone(),
                                filter: filter.clone(),
                            });
                        }
                    }
                }
            }
            out
        });
        // Events open canvases listen to, with no task: checked all the same.
        let now = std::time::Instant::now();
        let watched: Vec<(String, String)> = self.watched.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|(_, until)| **until > now).map(|(k, _)| k.clone()).collect();
        for (connector_id, event) in watched {
            let usable = self.connector(&connector_id).is_some_and(|c| {
                !c.paused && !c.service.as_ref().is_some_and(|s| s.needs_reconnect) && c.events().contains(&event.as_str())
            });
            if usable {
                listeners.entry((connector_id, event)).or_default();
            }
        }
        listeners
    }

    /// Checks every connector a task listens to, once (a check already running is not
    /// doubled). Returns the task runs it queued.
    pub async fn check_events(&self) -> usize {
        if self.checking.swap(true, Ordering::AcqRel) {
            return 0;
        }
        let mut queued = 0;
        for ((connector_id, kind), listeners) in self.listeners() {
            match self.check_one(&connector_id, &kind).await {
                Ok(events) if !events.is_empty() => queued += self.start_listeners(&kind, &events, &listeners),
                Ok(_) => {}
                Err(error) => tracing::warn!(connector = connector_id, kind, "event check failed: {error:#}"),
            }
        }
        self.checking.store(false, Ordering::Release);
        queued
    }

    /// Asks one connector what changed for one event; records the new cursor and the
    /// items not seen before, and returns them.
    async fn check_one(&self, connector_id: &str, kind: &str) -> anyhow::Result<Vec<ConnectorEvent>> {
        let Some(connector) = self.connector(connector_id) else { return Ok(vec![]) };
        let cursor = self.orch.read(|s| s.connector_cursor(connector_id, kind));
        let Some(service) = connector.service.clone() else {
            let Some((next, items)) = self.check_script(&connector, kind, cursor.as_deref()).await? else { return Ok(vec![]) };
            return self.record_events(connector_id, kind, cursor, next, items);
        };
        let Some(token) = self.logins.vault()?.read_service_token(connector_id)? else { return Ok(vec![]) };
        let polled = match service.provider {
            ServiceProvider::Google => self.google.poll(connector_id, &token, kind, cursor.as_deref()).await,
            ServiceProvider::Mail => match MailSettings::from_secret(&token) {
                Ok(mut settings) => {
                    let before = settings.password.clone();
                    let polled = self.mail.poll_new(&mut settings, cursor.as_deref()).await;
                    self.keep_mail_settings(connector_id, &before, &settings);
                    polled
                }
                Err(error) => Err(ServiceError::Reconnect(error.to_string())),
            },
        };
        let (next, items) = match polled {
            Ok(found) => found,
            Err(ServiceError::Reconnect(message)) => {
                // The same state a failed call leaves: the user signs in again.
                let updated = Connector { service: Some(ConnectedService { needs_reconnect: true, ..service }), last_error: Some(message.clone()), updated_at: now_iso(), ..connector };
                self.orch.commit(|_| Ok(Some(Commit::events(vec![DomainEvent::ConnectorUpserted { connector: updated }]))))?;
                anyhow::bail!(message);
            }
            Err(ServiceError::Failed(message)) => anyhow::bail!(message),
        };
        let items = items.into_iter().filter_map(|data| Some((event_key(kind, &data)?, data))).collect();
        self.record_events(connector_id, kind, cursor, next, items)
    }

    /// A website connector's event: its reading action, when it is due. Returns the new
    /// cursor (the keys seen this time) and the items not in the last result.
    async fn check_script(&self, connector: &Connector, kind: &str, cursor: Option<&str>) -> anyhow::Result<Option<(String, Vec<(String, Value)>)>> {
        let Some(event) = connector.manifest.events.iter().find(|e| e.id == kind) else { return Ok(None) };
        {
            let mut last = self.script_checks.lock().unwrap_or_else(|p| p.into_inner());
            let slot = (connector.id.clone(), kind.to_string());
            let every = std::time::Duration::from_secs(u64::from(event.every_minutes) * 60);
            if last.get(&slot).is_some_and(|at| at.elapsed() < every) {
                return Ok(None);
            }
            last.insert(slot, std::time::Instant::now());
        }
        let outcome = self
            .call(super::service::CallRequest {
                connector_id: connector.id.clone(),
                workspace_id: connector.workspace_id.clone(),
                action_id: event.action.clone(),
                input: json!({}),
                caller: format!("event:{kind}"),
                idempotency_key: None,
                // A broken script is repaired when a view or a task uses it, not every check.
                repair_in: None,
            })
            .await?;
        if outcome.status != ConnectorRunStatus::Completed {
            anyhow::bail!(outcome.error.unwrap_or_else(|| "the check did not run".into()));
        }
        let Some(list) = outcome.output.as_ref().and_then(Value::as_array) else {
            anyhow::bail!("{}: the action must return a list for the event {kind}", event.action);
        };
        Ok(Some(new_items(list, &event.key, cursor)))
    }

    /// Records the new cursor and the items not seen before, and returns them.
    fn record_events(&self, connector_id: &str, kind: &str, cursor: Option<String>, next: String, items: Vec<(String, Value)>) -> anyhow::Result<Vec<ConnectorEvent>> {
        let at = now_iso();
        let mut events = Vec::new();
        self.orch.commit(|s| {
            for (key, data) in items {
                if s.connector_event_seen(connector_id, kind, &key) || events.iter().any(|e: &ConnectorEvent| e.key == key) {
                    continue;
                }
                events.push(ConnectorEvent {
                    id: format!("cevt_{}", uuid::Uuid::new_v4().simple()),
                    connector_id: connector_id.into(),
                    kind: kind.into(),
                    key,
                    data,
                    at: at.clone(),
                });
            }
            if events.is_empty() && cursor.as_deref() == Some(next.as_str()) {
                return Ok(None);
            }
            Ok(Some(Commit::events(vec![DomainEvent::ConnectorEventsDetected {
                connector_id: connector_id.into(),
                kind: kind.into(),
                cursor: next.clone(),
                events: events.clone(),
            }])))
        })?;
        Ok(events)
    }

    /// One run per listening task whose filter keeps something, with the newest items.
    fn start_listeners(&self, kind: &str, events: &[ConnectorEvent], listeners: &[Listener]) -> usize {
        let today = now_iso().get(..10).unwrap_or_default().to_string();
        let mut queued = 0;
        for listener in listeners {
            let matching: Vec<&ConnectorEvent> = events.iter().filter(|e| event_matches(&listener.filter, &e.data)).collect();
            if matching.is_empty() {
                continue;
            }
            if self.orch.read(|s| s.event_runs_since(&listener.view_id, &listener.task_id, &today)) >= MAX_EVENT_RUNS_PER_TASK_PER_DAY {
                tracing::warn!(view = listener.view_id, task = listener.task_id, kind, "event runs: daily limit reached");
                continue;
            }
            let skip = matching.len().saturating_sub(MAX_EVENTS_PER_RUN);
            let batch: Vec<&ConnectorEvent> = matching[skip..].to_vec();
            // One fixed id per (task, batch): the same batch never starts two runs.
            let ids: Vec<&str> = batch.iter().map(|e| e.id.as_str()).collect();
            let digest = sha2::Sha256::digest(format!("{}:{}:{}", listener.view_id, listener.task_id, ids.join(",")));
            let hash: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
            // The connector comes with each item: a task listening to every connector
            // needs it to read or answer the item.
            let input = json!({ beseem_core::tasks::EVENTS_INPUT: batch.iter().map(|e| json!({ "kind": e.kind, "connectorId": e.connector_id, "data": e.data })).collect::<Vec<_>>() });
            let result = self.orch.dispatch(json!({
                "type": "view.task.run", "commandId": format!("event-{hash}"),
                "viewId": listener.view_id, "taskId": listener.task_id, "runId": format!("run-event-{hash}"), "input": input,
            }));
            if result.ok && !result.replayed {
                queued += 1;
            } else if !result.ok {
                tracing::warn!(view = listener.view_id, task = listener.task_id, code = ?result.code, "event run refused");
            }
        }
        queued
    }
}

/// The items of a website check whose key was not in the last result, and the new cursor
/// (this result's keys). The first check (no cursor) only notes what is there.
fn new_items(list: &[Value], key_field: &str, cursor: Option<&str>) -> (String, Vec<(String, Value)>) {
    const MAX_KEYS: usize = 1000;
    let keyed: Vec<(String, Value)> = list
        .iter()
        .filter_map(|item| {
            let key = match item.get(key_field)? {
                Value::Null => return None,
                Value::String(s) => s.trim().to_string(),
                other => other.to_string(),
            };
            (!key.is_empty()).then(|| (key, item.clone()))
        })
        .collect();
    let next = serde_json::to_string(&keyed.iter().map(|(k, _)| k.as_str()).take(MAX_KEYS).collect::<Vec<_>>()).unwrap_or_default();
    let Some(previous) = cursor.and_then(|c| serde_json::from_str::<Vec<String>>(c).ok()) else { return (next, vec![]) };
    let new = keyed.into_iter().filter(|(key, _)| !previous.contains(key)).collect();
    (next, new)
}

/// Whether a connector call comes from a run started by connector events: such a run
/// read outside content (an e-mail can carry instructions), so its writes are confirmed.
pub fn from_event_run(caller: &str) -> bool {
    caller.strip_prefix("ai:").is_some_and(|run| run.starts_with("run-event-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_website_check_reports_only_new_keys() {
        let first = vec![json!({ "number": "F-001", "amount": 120 }), json!({ "number": "F-002", "amount": 80 })];
        let (cursor, new) = new_items(&first, "number", None);
        assert!(new.is_empty(), "the first check only notes what is there");
        assert_eq!(cursor, r#"["F-001","F-002"]"#);

        let second = vec![json!({ "number": "F-003", "amount": 40 }), json!({ "number": "F-002" }), json!({ "amount": 1 }), json!({ "number": " " })];
        let (cursor, new) = new_items(&second, "number", Some(&cursor));
        assert_eq!(new.iter().map(|(k, v)| (k.as_str(), v["amount"].as_i64())).collect::<Vec<_>>(), vec![("F-003", Some(40))]);
        assert_eq!(cursor, r#"["F-003","F-002"]"#);

        // Numbers work as keys too.
        let (_, new) = new_items(&[json!({ "id": 7 })], "id", Some(r#"["6"]"#));
        assert_eq!(new[0].0, "7");
    }

    #[test]
    fn only_runs_started_by_events_are_marked() {
        assert!(from_event_run("ai:run-event-abc"));
        assert!(!from_event_run("ai:run_abc") && !from_event_run("view:run-event-x") && !from_event_run("event:new_invoice"));
    }
}
