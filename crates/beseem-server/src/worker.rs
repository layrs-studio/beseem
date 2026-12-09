//! Runs outbox effects: one at a time per lane (FIFO), several lanes in parallel,
//! retries with backoff, and settles effects interrupted by a crash at startup.

use crate::db::Database;
use crate::util::now_ms;
use anyhow::Result;
use beseem_core::EffectKind;
use rusqlite::{params, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct EffectRow {
    pub id: i64,
    pub lane: String,
    pub kind: EffectKind,
    pub payload: serde_json::Value,
    pub attempts: u32,
}

pub trait EffectHandler: Send + Sync + 'static {
    /// Runs the effect. `cancel` fires on shutdown.
    fn run(&self, effect: EffectRow, cancel: CancellationToken) -> impl Future<Output = Result<()>> + Send;
    /// Settles an effect that was running when the process died (turns cannot resume).
    fn recover(&self, effect: EffectRow) -> impl Future<Output = ()> + Send;
    /// Called once when the effect will not be retried any more.
    fn give_up(&self, effect: EffectRow, error: String) -> impl Future<Output = ()> + Send;
}

const MAX_ATTEMPTS: u32 = 5;

#[derive(Default)]
struct State {
    busy_lanes: HashSet<String>,
    running: HashMap<i64, CancellationToken>,
    /// Running effects that do not count against `concurrency` (see `capped`).
    uncapped: HashSet<i64>,
}

/// Whether an effect takes one of the `concurrency` slots. Memory work does not: a task
/// run may wait for the ingestion of what it handed over (memory_ingest), so runs filling
/// every slot must not keep the memory lane from starting. It stays bounded: one effect
/// at a time per workspace's memory lane.
fn capped(kind: EffectKind) -> bool {
    !matches!(kind, EffectKind::MemoryIngest | EffectKind::MemoryConsolidate)
}

pub struct EffectWorker<H: EffectHandler> {
    db: Arc<Database>,
    handler: Arc<H>,
    wake: Arc<Notify>,
    state: Mutex<State>,
    shutdown: CancellationToken,
    concurrency: usize,
    poll: Duration,
}

impl<H: EffectHandler> EffectWorker<H> {
    pub fn new(db: Arc<Database>, handler: Arc<H>, wake: Arc<Notify>, poll: Duration) -> Arc<Self> {
        Arc::new(Self {
            db,
            handler,
            wake,
            state: Mutex::new(State::default()),
            shutdown: CancellationToken::new(),
            concurrency: 4,
            poll,
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Settles effects that were running when the process stopped.
    pub async fn recover(&self) -> Result<()> {
        let leased = self.rows("SELECT id, lane, kind, payload, attempts FROM outbox WHERE status = 'leased'", None)?;
        for effect in leased {
            let id = effect.id;
            self.handler.recover(effect).await;
            self.db.lock().execute("UPDATE outbox SET status = 'done' WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    pub fn start(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let worker = self.clone();
        tokio::spawn(async move {
            loop {
                worker.claim_ready();
                tokio::select! {
                    _ = worker.wake.notified() => {}
                    _ = tokio::time::sleep(worker.poll) => {}
                    _ = worker.shutdown.cancelled() => break,
                }
            }
        })
    }

    /// Stops claiming, cancels running effects and waits (briefly) for them to settle.
    pub async fn stop(&self) {
        self.shutdown.cancel();
        for token in self.state().running.values() {
            token.cancel();
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while self.active_count() > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    pub fn active_count(&self) -> usize {
        self.state().running.len()
    }

    /// Running effects that take a slot.
    fn capped_count(&self) -> usize {
        let state = self.state();
        state.running.len() - state.uncapped.len()
    }

    /// Status of the effect enqueued with this dedupe key.
    pub fn status_of(&self, dedupe_key: &str) -> Option<String> {
        self.db
            .lock()
            .query_row("SELECT status FROM outbox WHERE dedupe_key = ?1", [dedupe_key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    fn rows(&self, sql: &str, now: Option<i64>) -> Result<Vec<EffectRow>> {
        let conn = self.db.lock();
        let mut stmt = conn.prepare_cached(sql)?;
        let map = |r: &rusqlite::Row| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, u32>(4)?))
        };
        let raw: Vec<_> = match now {
            Some(now) => stmt.query_map([now], map)?.collect::<rusqlite::Result<_>>()?,
            None => stmt.query_map([], map)?.collect::<rusqlite::Result<_>>()?,
        };
        Ok(raw
            .into_iter()
            .filter_map(|(id, lane, kind, payload, attempts)| {
                Some(EffectRow {
                    id,
                    lane,
                    kind: EffectKind::parse(&kind)?,
                    payload: serde_json::from_str(&payload).ok()?,
                    attempts,
                })
            })
            .collect())
    }

    fn claim_ready(self: &Arc<Self>) {
        if self.shutdown.is_cancelled() {
            return;
        }
        // Oldest pending effect of each lane that has nothing running.
        let candidates = match self.rows(
            "SELECT o.id, o.lane, o.kind, o.payload, o.attempts FROM outbox o \
             WHERE o.status = 'pending' AND o.available_at <= ?1 \
               AND o.id = (SELECT MIN(id) FROM outbox p WHERE p.lane = o.lane AND p.status IN ('pending', 'leased')) \
             ORDER BY o.id LIMIT 50",
            Some(now_ms()),
        ) {
            Ok(rows) => rows,
            Err(error) => {
                tracing::error!(%error, "claiming effects failed");
                return;
            }
        };
        for mut effect in candidates {
            if capped(effect.kind) && self.capped_count() >= self.concurrency {
                continue;
            }
            if self.state().busy_lanes.contains(&effect.lane) {
                continue;
            }
            let claimed = self
                .db
                .lock()
                .execute(
                    "UPDATE outbox SET status = 'leased', attempts = attempts + 1 WHERE id = ?1 AND status = 'pending'",
                    [effect.id],
                )
                .unwrap_or(0);
            if claimed != 1 {
                continue;
            }
            effect.attempts += 1;
            let token = self.shutdown.child_token();
            {
                let mut state = self.state();
                state.busy_lanes.insert(effect.lane.clone());
                state.running.insert(effect.id, token.clone());
                if !capped(effect.kind) {
                    state.uncapped.insert(effect.id);
                }
            }
            let worker = self.clone();
            tokio::spawn(async move { worker.execute(effect, token).await });
        }
    }

    async fn execute(self: Arc<Self>, effect: EffectRow, token: CancellationToken) {
        use futures::FutureExt;
        // A panicking effect is cleaned up and retried like a failed one.
        let result = match std::panic::AssertUnwindSafe(self.handler.run(effect.clone(), token)).catch_unwind().await {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!("the effect panicked")),
        };
        let stopped = self.shutdown.is_cancelled();
        match result {
            Ok(()) => {
                let _ = self.db.lock().execute("UPDATE outbox SET status = 'done' WHERE id = ?1", [effect.id]);
            }
            // Stopping leaves the row leased: recover() settles it at next start.
            Err(_) if stopped => {}
            Err(error) => {
                let message = format!("{error:#}");
                tracing::error!(kind = effect.kind.as_str(), id = effect.id, %message, "effect failed");
                if effect.attempts < MAX_ATTEMPTS {
                    let backoff = (500i64 << effect.attempts).min(30_000);
                    let _ = self.db.lock().execute(
                        "UPDATE outbox SET status = 'pending', last_error = ?1, available_at = ?2 WHERE id = ?3",
                        params![message, now_ms() + backoff, effect.id],
                    );
                } else {
                    let _ = self.db.lock().execute(
                        "UPDATE outbox SET status = 'failed', last_error = ?1 WHERE id = ?2",
                        params![message, effect.id],
                    );
                    self.handler.give_up(effect.clone(), message).await;
                }
            }
        }
        {
            let mut state = self.state();
            state.busy_lanes.remove(&effect.lane);
            state.running.remove(&effect.id);
            state.uncapped.remove(&effect.id);
        }
        self.wake.notify_one();
    }

    /// Waits until no effect is pending or running (tests).
    pub async fn drain(&self, timeout: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let pending: i64 = self
                .db
                .lock()
                .query_row("SELECT COUNT(*) FROM outbox WHERE status IN ('pending', 'leased')", [], |r| r.get(0))?;
            if pending == 0 && self.active_count() == 0 {
                return Ok(());
            }
            if tokio::time::Instant::now() > deadline {
                anyhow::bail!("effects did not drain in time");
            }
            self.wake.notify_one();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
