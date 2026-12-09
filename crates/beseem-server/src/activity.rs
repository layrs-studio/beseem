//! What each running task run and each running consolidation is doing, from their tool
//! calls: kept in memory (not in the event log), read by `tasks.active` and the memory
//! snapshot, and pushed to clients at most about once a second per run or consolidation.

use crate::util::now_iso;
use beseem_core::rpc::{ConsolidationAction, ConsolidationActivity, RunActivity, RunActivityUpdate, RunStep};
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
    throttle: Throttle,
}

/// When the last push went out, and whether one waits.
#[derive(Default)]
struct Throttle {
    pushed_at: Option<Instant>,
    /// A push is waiting for the throttle.
    scheduled: bool,
}

enum Due {
    Now,
    Later(Duration),
    /// A push is scheduled already and will carry this change.
    Scheduled,
}

impl Throttle {
    fn due(&mut self) -> Due {
        if self.scheduled {
            return Due::Scheduled;
        }
        match self.pushed_at.map(|at| at.elapsed()) {
            Some(elapsed) if elapsed < PUSH_EVERY => {
                self.scheduled = true;
                Due::Later(PUSH_EVERY - elapsed)
            }
            _ => Due::Now,
        }
    }

    fn pushed(&mut self) {
        self.scheduled = false;
        self.pushed_at = Some(Instant::now());
    }
}

/// Runs `push` now, or after `due`'s wait (at once outside a runtime).
fn throttled(due: Due, push: impl FnOnce() + Send + 'static) {
    match due {
        Due::Scheduled => {}
        Due::Now => push(),
        Due::Later(wait) => match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    tokio::time::sleep(wait).await;
                    push();
                });
            }
            Err(_) => push(),
        },
    }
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
                throttle: Throttle::default(),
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
        let due = {
            let mut inner = self.inner();
            let Some(entry) = inner.runs.get_mut(run_id) else { return };
            entry.throttle.due()
        };
        let (this, run_id) = (self.clone(), run_id.to_string());
        throttled(due, move || this.push(&run_id));
    }

    fn push(&self, run_id: &str) {
        let update = {
            let mut inner = self.inner();
            let Some(entry) = inner.runs.get_mut(run_id) else { return };
            entry.throttle.pushed();
            RunActivityUpdate { view_id: entry.view_id.clone(), run_id: run_id.to_string(), activity: entry.activity.clone() }
        };
        let _ = self.updates.send(update);
    }
}

/// Of a consolidation's calls, how many its activity keeps.
pub const RECENT_ACTIONS: usize = 8;

/// What a consolidation's tool call counts for, once it succeeded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub reads: u32,
    pub writes: u32,
    pub merged: u32,
    pub searches: u32,
    pub checks: u32,
}

struct ConsolidationEntry {
    activity: ConsolidationActivity,
    next: u32,
    throttle: Throttle,
}

/// What each running consolidation is doing, by consolidation id.
pub struct ConsolidationActivities {
    inner: Mutex<HashMap<String, ConsolidationEntry>>,
    updates: broadcast::Sender<ConsolidationActivity>,
}

impl Default for ConsolidationActivities {
    fn default() -> Self {
        let (updates, _) = broadcast::channel(256);
        Self { inner: Mutex::default(), updates }
    }
}

/// A consolidation's call in progress; `ConsolidationActivities::finish` closes it.
#[derive(Debug, Clone, Copy)]
pub struct ActionToken {
    id: u32,
    counts: Counts,
}

impl ConsolidationActivities {
    fn inner(&self) -> std::sync::MutexGuard<'_, HashMap<String, ConsolidationEntry>> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ConsolidationActivity> {
        self.updates.subscribe()
    }

    /// The consolidation's activity, once it started a step.
    pub fn get(&self, consolidation_id: &str) -> Option<ConsolidationActivity> {
        self.inner().get(consolidation_id).map(|e| e.activity.clone())
    }

    /// A step (model turn) starts: the first one begins the activity.
    pub fn turn(self: &Arc<Self>, consolidation_id: &str, workspace_id: &str, turn: u32, max_turns: u32) {
        {
            let mut inner = self.inner();
            let now = now_iso();
            let entry = inner.entry(consolidation_id.to_string()).or_insert_with(|| ConsolidationEntry {
                activity: ConsolidationActivity {
                    consolidation_id: consolidation_id.to_string(),
                    workspace_id: workspace_id.to_string(),
                    since: now.clone(),
                    ..Default::default()
                },
                next: 0,
                throttle: Throttle::default(),
            });
            let a = &mut entry.activity;
            (a.turn, a.max_turns, a.turn_started_at) = (turn, max_turns, now.clone());
            if !a.recent.iter().any(|x| x.finished_at.is_none()) {
                a.idle_since = Some(now);
            }
        }
        self.changed(consolidation_id);
    }

    /// A tool call started (not tracked once the consolidation ended).
    pub fn start(self: &Arc<Self>, consolidation_id: &str, mut action: ConsolidationAction, counts: Counts) -> Option<ActionToken> {
        let id = {
            let mut inner = self.inner();
            let entry = inner.get_mut(consolidation_id)?;
            entry.next += 1;
            action.id = entry.next;
            action.started_at = now_iso();
            action.finished_at = None;
            let a = &mut entry.activity;
            a.idle_since = None;
            a.recent.insert(0, action);
            // The oldest that ended go first; calls still running stay.
            while a.recent.len() > RECENT_ACTIONS {
                let Some(at) = a.recent.iter().rposition(|x| x.finished_at.is_some()) else { break };
                a.recent.remove(at);
            }
            entry.next
        };
        self.changed(consolidation_id);
        Some(ActionToken { id, counts })
    }

    /// A tool call returned; `ok` false when it failed (it then counts for nothing).
    pub fn finish(self: &Arc<Self>, consolidation_id: &str, token: ActionToken, ok: bool) {
        {
            let mut inner = self.inner();
            let Some(entry) = inner.get_mut(consolidation_id) else { return };
            let a = &mut entry.activity;
            let now = now_iso();
            if let Some(action) = a.recent.iter_mut().find(|x| x.id == token.id) {
                action.finished_at = Some(now.clone());
                action.failed = !ok;
            }
            a.calls += 1;
            if ok {
                let c = token.counts;
                a.reads += c.reads;
                a.writes += c.writes;
                a.merged += c.merged;
                a.searches += c.searches;
                a.checks += c.checks;
            }
            if !a.recent.iter().any(|x| x.finished_at.is_none()) {
                a.idle_since = Some(now);
            }
        }
        self.changed(consolidation_id);
    }

    /// The consolidation ended: its activity is forgotten.
    pub fn end(&self, consolidation_id: &str) {
        self.inner().remove(consolidation_id);
    }

    fn changed(self: &Arc<Self>, consolidation_id: &str) {
        let due = {
            let mut inner = self.inner();
            let Some(entry) = inner.get_mut(consolidation_id) else { return };
            entry.throttle.due()
        };
        let (this, id) = (self.clone(), consolidation_id.to_string());
        throttled(due, move || this.push(&id));
    }

    fn push(&self, consolidation_id: &str) {
        let activity = {
            let mut inner = self.inner();
            let Some(entry) = inner.get_mut(consolidation_id) else { return };
            entry.throttle.pushed();
            entry.activity.clone()
        };
        let _ = self.updates.send(activity);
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

    #[tokio::test]
    async fn a_consolidation_keeps_its_last_calls_and_counts_what_succeeded() {
        let a = Arc::new(ConsolidationActivities::default());
        let action = |tool: &str| ConsolidationAction { tool: tool.into(), ..Default::default() };
        assert!(a.start("c", action("memory_get"), Counts::default()).is_none(), "not before its first step");
        a.turn("c", "w", 1, 30);
        let first = a.get("c").unwrap();
        assert_eq!((first.turn, first.max_turns), (1, 30));
        assert!(first.idle_since.is_some(), "waits for the model");
        for _ in 0..RECENT_ACTIONS + 2 {
            let token = a.start("c", action("memory_get"), Counts { reads: 2, ..Default::default() }).unwrap();
            assert!(a.get("c").unwrap().idle_since.is_none());
            a.finish("c", token, true);
        }
        let failed = a.start("c", action("memory_search"), Counts { searches: 1, ..Default::default() }).unwrap();
        a.finish("c", failed, false);
        let now = a.get("c").unwrap();
        assert_eq!((now.calls, now.reads, now.searches), (RECENT_ACTIONS as u32 + 3, 2 * (RECENT_ACTIONS as u32 + 2), 0));
        assert_eq!(now.recent.len(), RECENT_ACTIONS);
        assert_eq!((now.recent[0].tool.as_str(), now.recent[0].failed, now.recent[0].id), ("memory_search", true, RECENT_ACTIONS as u32 + 3));
        assert!(now.idle_since.is_some());
        a.end("c");
        assert!(a.get("c").is_none());
    }
}
