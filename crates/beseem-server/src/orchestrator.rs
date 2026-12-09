//! Entry point for every state change:
//! validate → receipt check → decide (no I/O) → one transaction (receipt, extra writes,
//! events, projections, outbox) → publish in order → signals.

use crate::db::Database;
use crate::store::Store;
use crate::util::{now_iso, now_ms};
use anyhow::Result;
use beseem_core::decide::{decide, EffectRequest, ReadModel, Signal, Write};
use beseem_core::{Command, CommandResult, DomainEvent, EventEnvelope, Message, Rejection};
use rusqlite::{params, OptionalExtension};
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, Notify};

/// What one transaction writes.
#[derive(Debug, Default)]
pub struct Commit {
    pub receipt: Option<CommandResult>,
    pub events: Vec<DomainEvent>,
    pub effects: Vec<EffectRequest>,
    pub writes: Vec<Write>,
}

impl Commit {
    pub fn events(events: Vec<DomainEvent>) -> Self {
        Self { events, ..Default::default() }
    }
}

/// Appends an event to the log and applies it to the projections.
fn record(tx: &rusqlite::Transaction, store: &Store, at: &str, event: DomainEvent) -> Result<EventEnvelope> {
    let sequence: i64 = tx.query_row(
        "INSERT INTO events (at, type, payload) VALUES (?1, ?2, ?3) RETURNING sequence",
        params![at, event.type_name(), serde_json::to_string(&event)?],
        |r| r.get(0),
    )?;
    store.apply(&event)?;
    Ok(EventEnvelope { sequence: sequence as u64, at: at.into(), event })
}

type SignalHandler = Box<dyn Fn(Signal) + Send + Sync>;

pub struct Orchestrator {
    db: Arc<Database>,
    events: broadcast::Sender<EventEnvelope>,
    effects: Arc<Notify>,
    signal_handler: Mutex<Option<SignalHandler>>,
    /// What running task runs are doing (memory only).
    activity: Arc<crate::activity::Activities>,
    /// What running consolidations are doing (memory only).
    consolidation_activity: Arc<crate::activity::ConsolidationActivities>,
}

impl Orchestrator {
    pub fn new(db: Arc<Database>) -> Self {
        let (events, _) = broadcast::channel(4096);
        Self { db, events, effects: Arc::new(Notify::new()), signal_handler: Mutex::new(None), activity: Arc::default(), consolidation_activity: Arc::default() }
    }

    /// What running task runs are doing, from their tool calls.
    pub fn activity(&self) -> &Arc<crate::activity::Activities> {
        &self.activity
    }

    /// What running consolidations are doing, from their tool calls.
    pub fn consolidation_activity(&self) -> &Arc<crate::activity::ConsolidationActivities> {
        &self.consolidation_activity
    }

    pub fn db(&self) -> &Arc<Database> {
        &self.db
    }

    /// Woken whenever effects are enqueued.
    pub fn effects_notify(&self) -> Arc<Notify> {
        self.effects.clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.events.subscribe()
    }

    pub fn on_signal(&self, handler: impl Fn(Signal) + Send + Sync + 'static) {
        *self.signal_handler.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(handler));
    }

    /// Reads a consistent state.
    pub fn read<T>(&self, f: impl FnOnce(&Store) -> T) -> T {
        let conn = self.db.lock();
        f(&Store::new(&conn))
    }

    /// Dispatches a client command (JSON). Never fails: problems become rejections.
    pub fn dispatch(&self, raw: serde_json::Value) -> CommandResult {
        let command_id = raw.get("commandId").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let command = match serde_json::from_value::<Command>(raw).map_err(|e| Rejection::invalid(Message::new("rejection.malformed").with("detail", e))) {
            Ok(c) => c.normalize(),
            Err(rejection) => Err(rejection),
        };
        let command = match command {
            Ok(c) => c,
            Err(rejection) => return CommandResult::rejected(&command_id, &rejection),
        };

        let mut signals = Vec::new();
        let outcome = self.write(|store| {
            let previous: Option<String> = store
                .conn()
                .query_row("SELECT result FROM command_receipts WHERE command_id = ?1", [command.command_id()], |r| r.get(0))
                .optional()?;
            if let Some(previous) = previous {
                let mut result: CommandResult = serde_json::from_str(&previous)?;
                result.replayed = true;
                return Ok((None, result));
            }
            let now = now_iso();
            Ok(match decide(store, &command, &now) {
                Ok(decision) => {
                    let result = CommandResult::ok(command.command_id());
                    signals = decision.signals;
                    let commit = Commit {
                        receipt: Some(result.clone()),
                        events: decision.events,
                        effects: decision.effects,
                        writes: decision.writes,
                    };
                    (Some(commit), result)
                }
                // Rejections are recorded too, so a retry gets the same answer.
                Err(rejection) => {
                    let result = CommandResult::rejected(command.command_id(), &rejection);
                    (Some(Commit { receipt: Some(result.clone()), ..Default::default() }), result)
                }
            })
        });
        match outcome {
            Ok(result) => {
                if let Some(handler) = &*self.signal_handler.lock().unwrap_or_else(|p| p.into_inner()) {
                    for signal in signals {
                        handler(signal);
                    }
                }
                result
            }
            Err(error) => {
                tracing::error!(%error, "dispatch failed");
                CommandResult {
                    command_id,
                    ok: false,
                    code: Some("internal".into()),
                    message: Some(Message::new("rejection.internal")),
                    replayed: false,
                }
            }
        }
    }

    /// Reads the current state and writes what `build` returns, in one transaction.
    /// Events are published in commit order, before the lock is released.
    pub fn write<T>(&self, build: impl FnOnce(&Store) -> Result<(Option<Commit>, T)>) -> Result<T> {
        let mut conn = self.db.lock();
        let tx = conn.transaction()?;
        let reader = Store::new(&tx);
        let (commit, value) = build(&reader)?;
        // A decision taken on a failed read (busy or corrupt database) is not recorded:
        // the caller gets an error and can retry with the same commandId.
        if let Some(error) = reader.read_error() {
            anyhow::bail!("database read failed: {error}");
        }
        let Some(commit) = commit else {
            return Ok(value);
        };
        let at = now_iso();
        let store = Store::new(&tx);
        if let Some(receipt) = &commit.receipt {
            tx.execute(
                "INSERT INTO command_receipts (command_id, result, created_at) VALUES (?1, ?2, ?3)",
                params![receipt.command_id, serde_json::to_string(receipt)?, at],
            )?;
        }
        for write in &commit.writes {
            store.write(write)?;
        }
        let mut envelopes = Vec::with_capacity(commit.events.len());
        for event in commit.events {
            envelopes.push(record(&tx, &store, &at, event)?);
        }
        // Example data of presets goes once real data can arrive (same transaction).
        let (writes, events) = crate::demo::cleanup(&store, envelopes.iter().map(|e| &e.event), &at);
        for write in &writes {
            store.write(write)?;
        }
        for event in events {
            envelopes.push(record(&tx, &store, &at, event)?);
        }
        let now = now_ms();
        for effect in &commit.effects {
            tx.execute(
                "INSERT INTO outbox (lane, kind, payload, dedupe_key, status, attempts, available_at, created_at) \
                 VALUES (?1, ?2, ?3, ?4, 'pending', 0, ?5, ?6) ON CONFLICT(dedupe_key) DO NOTHING",
                params![effect.lane, effect.kind.as_str(), effect.payload.to_string(), effect.dedupe_key, now, at],
            )?;
        }
        tx.commit()?;
        for envelope in envelopes {
            // No receiver is fine (nobody connected).
            let _ = self.events.send(envelope);
        }
        if !commit.effects.is_empty() {
            self.effects.notify_one();
        }
        drop(conn);
        Ok(value)
    }

    /// Shorthand for writes that only build a commit.
    pub fn commit(&self, build: impl FnOnce(&Store) -> Result<Option<Commit>>) -> Result<()> {
        self.write(|store| Ok((build(store)?, ())))
    }

    pub fn last_sequence(&self) -> u64 {
        self.sequence_bound("MAX")
    }

    /// Oldest retained sequence (the log is pruned).
    pub fn first_sequence(&self) -> u64 {
        self.sequence_bound("MIN")
    }

    fn sequence_bound(&self, f: &str) -> u64 {
        let conn = self.db.lock();
        conn.query_row(&format!("SELECT {f}(sequence) FROM events"), [], |r| r.get::<_, Option<i64>>(0))
            .ok()
            .flatten()
            .unwrap_or(0) as u64
    }

    pub fn events_after(&self, sequence: u64, limit: u32) -> Result<Vec<EventEnvelope>> {
        let conn = self.db.lock();
        let mut stmt = conn.prepare_cached("SELECT sequence, at, payload FROM events WHERE sequence > ?1 ORDER BY sequence LIMIT ?2")?;
        let rows = stmt.query_map(params![sequence as i64, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (sequence, at, payload) = row?;
            out.push(EventEnvelope { sequence: sequence as u64, at, event: serde_json::from_str(&payload)? });
        }
        Ok(out)
    }

    /// The event log is a replay buffer, not the source of truth.
    pub fn prune_events(&self, max_age: chrono::Duration, keep_at_least: i64) -> Result<usize> {
        let cutoff = (chrono::Utc::now() - max_age).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let conn = self.db.lock();
        Ok(conn.execute(
            "DELETE FROM events WHERE at < ?1 AND sequence <= (SELECT MAX(sequence) - ?2 FROM events)",
            params![cutoff, keep_at_least],
        )?)
    }

    /// Convenience for tests and callers holding no lock.
    pub fn run(&self, id: &str) -> Option<beseem_core::Run> {
        self.read(|s| s.run(id))
    }

    pub fn view(&self, id: &str) -> Option<beseem_core::View> {
        self.read(|s| s.view(id))
    }
}
