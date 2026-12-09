//! What each running task run is doing, from its tool calls: kept in memory (not in
//! the event log), read by `tasks.active` and pushed to open canvases at most about once
//! a second per run.

use crate::util::now_iso;
use beseem_core::rpc::{RunActivity, RunActivityUpdate, RunStep};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// At most one push per run in this time.
pub const PUSH_EVERY: Duration = Duration::from_secs(1);

/// What one tool call counts for, once it returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Search,
    /// Reads this many items.
    Read(u32),
    Ingest,
    StoreWrite,
    Other,
}

impl StepKind {
    /// Classifies a tool call by its name and, for connector_run, its action.
    pub fn of(tool: &str, action: Option<&str>, input: Option<&serde_json::Value>) -> Self {
        match tool {
            "memory_ingest" => Self::Ingest,
            "store_set" => Self::StoreWrite,
            "connector_run" => {
                let action = action.unwrap_or_default();
                if action.contains("search") || action.ends_with("_list") {
                    Self::Search
                } else if action.contains("read") || action.ends_with("_get") {
                    let many = input.and_then(|i| i.get("ids")).and_then(serde_json::Value::as_array).map(|ids| ids.len() as u32);
                    Self::Read(many.unwrap_or(1).max(1))
                } else {
                    Self::Other
                }
            }
            _ => Self::Other,
        }
    }
}

struct Entry {
    view_id: String,
    activity: RunActivity,
    /// Calls still running, oldest first.
    open: Vec<(u64, RunStep)>,
    pushed_at: Option<Instant>,
    /// A push is waiting for the throttle.
    scheduled: bool,
}

#[derive(Default)]
struct Inner {
    runs: HashMap<String, Entry>,
    next: u64,
}

pub struct Activities {
    inner: Mutex<Inner>,
    updates: broadcast::Sender<RunActivityUpdate>,
}

impl Default for Activities {
    fn default() -> Self {
        let (updates, _) = broadcast::channel(256);
        Self { inner: Mutex::new(Inner::default()), updates }
    }
}

/// A call in progress; `Activities::finish` closes it.
#[derive(Debug, Clone, Copy)]
pub struct StepToken {
    id: u64,
    kind: StepKind,
}

impl Activities {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RunActivityUpdate> {
        self.updates.subscribe()
    }

    /// The run's activity, if it made a tool call.
    pub fn get(&self, run_id: &str) -> Option<RunActivity> {
        self.inner().runs.get(run_id).map(|e| e.activity.clone())
    }

    /// A tool call started.
    pub fn start(self: &Arc<Self>, run_id: &str, view_id: &str, step: RunStep, kind: StepKind) -> StepToken {
        let id = {
            let mut inner = self.inner();
            inner.next += 1;
            let id = inner.next;
            let entry = inner.runs.entry(run_id.to_string()).or_insert_with(|| Entry {
                view_id: view_id.to_string(),
                activity: RunActivity { since: step.started_at.clone(), ..Default::default() },
                open: Vec::new(),
                pushed_at: None,
                scheduled: false,
            });
            if kind == StepKind::Ingest {
                entry.activity.ingests_pending += 1;
            }
            entry.activity.current = Some(step.clone());
            entry.open.push((id, step));
            id
        };
        self.changed(run_id);
        StepToken { id, kind }
    }

    /// A tool call returned; `ok` false when it failed (it then counts for nothing).
    pub fn finish(self: &Arc<Self>, run_id: &str, token: StepToken, ok: bool) {
        {
            let mut inner = self.inner();
            let Some(entry) = inner.runs.get_mut(run_id) else { return };
            let Some(at) = entry.open.iter().position(|(id, _)| *id == token.id) else { return };
            let (_, mut step) = entry.open.remove(at);
            let a = &mut entry.activity;
            a.calls += 1;
            match token.kind {
                StepKind::Ingest => {
                    a.ingests_pending = a.ingests_pending.saturating_sub(1);
                    if ok {
                        a.ingests_done += 1;
                    }
                }
                StepKind::Search if ok => a.searches += 1,
                StepKind::Read(n) if ok => a.reads += n,
                StepKind::StoreWrite if ok => a.store_writes += 1,
                _ => {}
            }
            // The latest call still running, else the one that just returned.
            a.current = Some(match entry.open.last() {
                Some((_, running)) => running.clone(),
                None => {
                    step.running = false;
                    step
                }
            });
        }
        self.changed(run_id);
    }

    /// The run ended: its activity is forgotten.
    pub fn end(&self, run_id: &str) {
        self.inner().runs.remove(run_id);
    }

    /// Pushes now, or once the throttle allows.
    fn changed(self: &Arc<Self>, run_id: &str) {
        let wait = {
            let mut inner = self.inner();
            let Some(entry) = inner.runs.get_mut(run_id) else { return };
            if entry.scheduled {
                return;
            }
            match entry.pushed_at.map(|at| at.elapsed()) {
                Some(elapsed) if elapsed < PUSH_EVERY => {
                    entry.scheduled = true;
                    Some(PUSH_EVERY - elapsed)
                }
                _ => None,
            }
        };
        match wait {
            None => self.push(run_id),
            Some(wait) => {
                let (this, run_id) = (self.clone(), run_id.to_string());
                match tokio::runtime::Handle::try_current() {
                    Ok(handle) => {
                        handle.spawn(async move {
                            tokio::time::sleep(wait).await;
                            this.push(&run_id);
                        });
                    }
                    Err(_) => self.push(&run_id),
                }
            }
        }
    }

    fn push(&self, run_id: &str) {
        let update = {
            let mut inner = self.inner();
            let Some(entry) = inner.runs.get_mut(run_id) else { return };
            entry.scheduled = false;
            entry.pushed_at = Some(Instant::now());
            RunActivityUpdate { view_id: entry.view_id.clone(), run_id: run_id.to_string(), activity: entry.activity.clone() }
        };
        let _ = self.updates.send(update);
    }
}

/// A step that starts now.
pub fn step(tool: &str, action: Option<String>, connector: Option<String>) -> RunStep {
    RunStep { tool: tool.to_string(), action, connector, started_at: now_iso(), running: true }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn calls_are_classified_by_tool_and_action() {
        assert_eq!(StepKind::of("connector_run", Some("gmail_search"), None), StepKind::Search);
        assert_eq!(StepKind::of("connector_run", Some("mail_read"), Some(&json!({ "id": "1" }))), StepKind::Read(1));
        assert_eq!(StepKind::of("connector_run", Some("gmail_read"), Some(&json!({ "ids": ["1", "2", "3"] }))), StepKind::Read(3));
        assert_eq!(StepKind::of("connector_run", Some("mail_send"), None), StepKind::Other);
        assert_eq!(StepKind::of("memory_ingest", None, None), StepKind::Ingest);
        assert_eq!(StepKind::of("store_set", None, None), StepKind::StoreWrite);
        assert_eq!(StepKind::of("store_list", None, None), StepKind::Other);
    }

    #[tokio::test]
    async fn a_waiting_ingest_stays_current_and_pushes_are_throttled() {
        let a = Arc::new(Activities::default());
        let mut updates = a.subscribe();
        let ingest = a.start("r", "v", step("memory_ingest", None, None), StepKind::Ingest);
        let search = a.start("r", "v", step("connector_run", Some("mail_search".into()), Some("Gmail".into())), StepKind::Search);
        a.finish("r", search, true);
        let now = a.get("r").unwrap();
        assert_eq!((now.ingests_pending, now.searches, now.calls), (1, 1, 1));
        let current = now.current.unwrap();
        assert_eq!((current.tool.as_str(), current.running), ("memory_ingest", true), "the call still running is current");
        a.finish("r", ingest, true);
        let now = a.get("r").unwrap();
        assert_eq!((now.ingests_pending, now.ingests_done), (0, 1));
        assert!(!now.current.unwrap().running);
        // Four changes: one push at once, the rest gathered in one a second later.
        assert_eq!(updates.recv().await.unwrap().activity.calls, 0);
        let later = tokio::time::timeout(Duration::from_millis(1500), updates.recv()).await.unwrap().unwrap();
        assert_eq!(later.activity.calls, 2);
        assert!(updates.try_recv().is_err());
        a.end("r");
        assert!(a.get("r").is_none());
    }
}
