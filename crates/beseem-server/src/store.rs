//! Read model over the projection tables, and the projection writer.

use beseem_core::decide::{ReadModel, Write};
use beseem_core::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;

/// Projections seen through one connection (or transaction).
pub struct Store<'c> {
    conn: &'c Connection,
    /// First read error, if any: a write built on a failed read must not commit.
    error: std::cell::RefCell<Option<String>>,
}

fn decode<T: DeserializeOwned>(data: String) -> Option<T> {
    match serde_json::from_str(&data) {
        Ok(v) => Some(v),
        Err(error) => {
            tracing::error!(%error, "corrupt projection row");
            None
        }
    }
}

impl<'c> Store<'c> {
    pub fn new(conn: &'c Connection) -> Self {
        Self { conn, error: std::cell::RefCell::new(None) }
    }

    fn failed(&self, error: &dyn std::fmt::Display, what: &str) {
        tracing::error!(%error, what, "read failed");
        self.error.borrow_mut().get_or_insert_with(|| error.to_string());
    }

    /// The first read error since this store was created.
    pub fn read_error(&self) -> Option<String> {
        self.error.borrow().clone()
    }

    pub fn conn(&self) -> &Connection {
        self.conn
    }

    fn one<T: DeserializeOwned>(&self, sql: &str, key: &str) -> Option<T> {
        let row: Result<Option<String>, _> = self.conn.query_row(sql, [key], |r| r.get(0)).optional();
        match row {
            Ok(data) => data.and_then(decode),
            Err(error) => {
                self.failed(&error, sql);
                None
            }
        }
    }

    fn many<T: DeserializeOwned>(&self, sql: &str, args: impl rusqlite::Params) -> Vec<T> {
        let result = (|| -> rusqlite::Result<Vec<String>> {
            let mut stmt = self.conn.prepare_cached(sql)?;
            let rows = stmt.query_map(args, |r| r.get::<_, String>(0))?;
            rows.collect()
        })();
        match result {
            Ok(rows) => rows.into_iter().filter_map(decode).collect(),
            Err(error) => {
                self.failed(&error, sql);
                Vec::new()
            }
        }
    }

    pub fn logins(&self) -> Vec<SiteLogin> {
        let mut list: Vec<SiteLogin> = self.many("SELECT data FROM logins", []);
        list.sort_by_key(|l| l.label.to_lowercase());
        list
    }

    pub fn sources(&self) -> Vec<Source> {
        self.many("SELECT data FROM sources ORDER BY workspace_id, id", [])
    }

    pub fn source(&self, workspace_id: &str, id: &str) -> Option<Source> {
        self.many("SELECT data FROM sources WHERE workspace_id = ?1 AND id = ?2", params![workspace_id, id]).into_iter().next()
    }

    /// A source's data, if it was synced.
    pub fn source_data(&self, workspace_id: &str, id: &str) -> Option<serde_json::Value> {
        self.conn
            .query_row("SELECT data FROM source_data WHERE workspace_id = ?1 AND id = ?2", params![workspace_id, id], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
    }

    /// Where a connector's check for an event stopped last time.
    pub fn connector_cursor(&self, connector_id: &str, kind: &str) -> Option<String> {
        self.conn
            .query_row("SELECT cursor FROM connector_cursors WHERE connector_id = ?1 AND kind = ?2", params![connector_id, kind], |r| r.get(0))
            .ok()
    }

    /// Whether an item was already reported.
    pub fn connector_event_seen(&self, connector_id: &str, kind: &str, key: &str) -> bool {
        self.conn
            .query_row("SELECT 1 FROM connector_events WHERE connector_id = ?1 AND kind = ?2 AND key = ?3", params![connector_id, kind, key], |_| Ok(()))
            .is_ok()
    }

    /// Connector calls waiting for the user's confirmation, oldest first.
    pub fn pending_confirmations(&self) -> Vec<ConnectorConfirmation> {
        self.many(
            "SELECT data FROM connector_confirmations WHERE status = ?1 ORDER BY created_at",
            params![json(&ConfirmationStatus::Pending)],
        )
    }

    pub fn confirmation(&self, id: &str) -> Option<ConnectorConfirmation> {
        self.one("SELECT data FROM connector_confirmations WHERE id = ?1", id)
    }

    pub fn connectors(&self) -> Vec<Connector> {
        self.many("SELECT data FROM connectors ORDER BY id", [])
    }

    pub fn connector(&self, id: &str) -> Option<Connector> {
        self.one("SELECT data FROM connectors WHERE id = ?1", id)
    }

    pub fn connector_script(&self, id: &str, version: u32) -> Option<String> {
        self.conn
            .query_row("SELECT script FROM connector_versions WHERE connector_id = ?1 AND version = ?2", params![id, version], |r| r.get(0))
            .ok()
    }

    /// The journal, newest first.
    pub fn connector_runs(&self, id: &str, limit: u32) -> Vec<ConnectorRun> {
        self.many("SELECT data FROM connector_runs WHERE connector_id = ?1 ORDER BY started_at DESC LIMIT ?2", params![id, limit])
    }

    /// Runs of an action since a time (daily limits); refused calls do not count.
    pub fn connector_runs_since(&self, id: &str, action: &str, since: &str) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM connector_runs WHERE connector_id = ?1 AND action_id = ?2 AND started_at >= ?3 AND status != ?4",
                params![id, action, since, json(&ConnectorRunStatus::Refused)],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// A completed run with this key (a repeated writing call gets its result back).
    pub fn connector_run_by_key(&self, id: &str, action: &str, key: &str) -> Option<ConnectorRun> {
        self.many::<ConnectorRun>(
            "SELECT data FROM connector_runs WHERE connector_id = ?1 AND action_id = ?2 AND idempotency_key = ?3 AND status = ?4 LIMIT 1",
            params![id, action, key, json(&ConnectorRunStatus::Completed)],
        )
        .into_iter()
        .next()
    }

    pub fn login(&self, id: &str) -> Option<SiteLogin> {
        self.one("SELECT data FROM logins WHERE id = ?1", id)
    }

    pub fn workspaces(&self) -> Vec<Workspace> {
        let mut list: Vec<Workspace> = self.many("SELECT data FROM workspaces", []);
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }

    pub fn views(&self) -> Vec<View> {
        let mut list: Vec<View> = self.many("SELECT data FROM views", []);
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }

    pub fn versions(&self, view_id: &str) -> Vec<ViewVersionInfo> {
        let result = (|| -> rusqlite::Result<Vec<ViewVersionInfo>> {
            let mut stmt = self.conn.prepare_cached(
                "SELECT version, summary, author, run_id, created_at, restored_from, COALESCE(major, version), COALESCE(minor, 0) \
                 FROM view_versions WHERE view_id = ?1 ORDER BY version",
            )?;
            let rows = stmt.query_map([view_id], |r| {
                Ok(ViewVersionInfo {
                    view_id: view_id.to_string(),
                    version: r.get(0)?,
                    summary: r.get(1)?,
                    author: VersionAuthor::parse(&r.get::<_, String>(2)?),
                    run_id: r.get(3)?,
                    created_at: r.get(4)?,
                    restored_from: r.get(5)?,
                    major: r.get(6)?,
                    minor: r.get(7)?,
                })
            })?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "versions read failed");
            Vec::new()
        })
    }

    pub fn runs_for_view(&self, view_id: &str, limit: u32) -> Vec<Run> {
        let mut list: Vec<Run> = self.many(
            "SELECT data FROM runs WHERE view_id = ?1 AND json_extract(data, '$.kind') != 'task' ORDER BY created_at DESC LIMIT ?2",
            params![view_id, limit],
        );
        list.reverse();
        list
    }

    /// The latest run of each task of a view.
    pub fn last_task_runs(&self, view_id: &str) -> Vec<Run> {
        self.many(
            "SELECT data FROM runs r WHERE view_id = ?1 AND json_extract(data, '$.kind') = 'task'              AND created_at = (SELECT MAX(created_at) FROM runs WHERE view_id = r.view_id                                AND json_extract(data, '$.taskId') = json_extract(r.data, '$.taskId'))",
            [view_id],
        )
    }

    /// A view's task runs that are queued or running, or that finished at `since` or later,
    /// oldest first.
    pub fn recent_task_runs(&self, view_id: &str, since: &str) -> Vec<Run> {
        let mut list: Vec<Run> = self.many(
            "SELECT data FROM runs WHERE view_id = ?1 AND json_extract(data, '$.kind') = 'task' \
             AND (status IN ('queued', 'running') OR json_extract(data, '$.completedAt') >= ?2)",
            params![view_id, since],
        );
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        list
    }

    pub fn item(&self, id: &str) -> Option<Item> {
        self.one("SELECT data FROM items WHERE id = ?1", id)
    }

    pub fn items(&self, view_id: &str, limit: u32) -> Vec<Item> {
        let mut list: Vec<Item> = self.many(
            "SELECT data FROM items WHERE view_id = ?1 ORDER BY seq DESC LIMIT ?2",
            params![view_id, limit],
        );
        list.reverse();
        list
    }

    pub fn store_entries(&self, view_id: &str) -> Vec<StoreEntry> {
        let result = (|| -> rusqlite::Result<Vec<StoreEntry>> {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT key, value, updated_at FROM view_store WHERE view_id = ?1 ORDER BY key")?;
            let rows = stmt.query_map([view_id], |r| {
                let raw: String = r.get(1)?;
                Ok(StoreEntry {
                    key: r.get(0)?,
                    value: serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null),
                    updated_at: r.get(2)?,
                })
            })?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "store read failed");
            Vec::new()
        })
    }

    /// Applies an event to the projections (inside the commit transaction).
    pub fn apply(&self, event: &DomainEvent) -> rusqlite::Result<()> {
        match event {
            DomainEvent::WorkspaceUpserted { workspace } => {
                self.conn.execute(
                    "INSERT INTO workspaces (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                    params![workspace.id, json(workspace)],
                )?;
            }
            DomainEvent::AccountUpserted { account } => {
                self.conn.execute(
                    "INSERT INTO accounts (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                    params![account.id, json(account)],
                )?;
            }
            DomainEvent::AccountRemoved { account_id } => {
                self.conn.execute("DELETE FROM accounts WHERE id = ?1", [account_id])?;
            }
            DomainEvent::LoginUpserted { login } => {
                self.conn.execute(
                    "INSERT INTO logins (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                    params![login.id, json(login)],
                )?;
            }
            DomainEvent::LoginRemoved { login_id } => {
                self.conn.execute("DELETE FROM logins WHERE id = ?1", [login_id])?;
            }
            DomainEvent::ConnectorUpserted { connector } => {
                self.conn.execute(
                    "INSERT INTO connectors (id, workspace_id, data) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                    params![connector.id, connector.workspace_id, json(connector)],
                )?;
            }
            DomainEvent::ConnectorRemoved { connector_id } => {
                self.conn.execute("DELETE FROM connectors WHERE id = ?1", [connector_id])?;
                self.conn.execute("DELETE FROM connector_versions WHERE connector_id = ?1", [connector_id])?;
                self.conn.execute("DELETE FROM connector_runs WHERE connector_id = ?1", [connector_id])?;
                self.conn.execute("DELETE FROM connector_cursors WHERE connector_id = ?1", [connector_id])?;
                self.conn.execute("DELETE FROM connector_events WHERE connector_id = ?1", [connector_id])?;
            }
            DomainEvent::SourceUpserted { source } => {
                self.conn.execute(
                    "INSERT INTO sources (workspace_id, id, data) VALUES (?1, ?2, ?3) ON CONFLICT(workspace_id, id) DO UPDATE SET data = excluded.data",
                    params![source.workspace_id, source.definition.id, json(source)],
                )?;
            }
            DomainEvent::SourceRemoved { workspace_id, source_id } => {
                self.conn.execute("DELETE FROM sources WHERE workspace_id = ?1 AND id = ?2", params![workspace_id, source_id])?;
                self.conn.execute("DELETE FROM source_data WHERE workspace_id = ?1 AND id = ?2", params![workspace_id, source_id])?;
            }
            DomainEvent::ConnectorEventsDetected { connector_id, kind, cursor, events } => {
                self.conn.execute(
                    "INSERT INTO connector_cursors (connector_id, kind, cursor) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(connector_id, kind) DO UPDATE SET cursor = excluded.cursor",
                    params![connector_id, kind, cursor],
                )?;
                for event in events {
                    self.conn.execute(
                        "INSERT OR IGNORE INTO connector_events (id, connector_id, kind, key, at, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![event.id, event.connector_id, event.kind, event.key, event.at, json(event)],
                    )?;
                }
            }
            DomainEvent::ConnectorConfirmationUpserted { confirmation } => {
                self.conn.execute(
                    "INSERT INTO connector_confirmations (id, status, created_at, data) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT(id) DO UPDATE SET status = excluded.status, data = excluded.data",
                    params![confirmation.id, json(&confirmation.status), confirmation.created_at, json(confirmation)],
                )?;
            }
            DomainEvent::ConnectorRunRecorded { run } => {
                self.conn.execute(
                    "INSERT OR REPLACE INTO connector_runs (id, connector_id, action_id, status, idempotency_key, started_at, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![run.id, run.connector_id, run.action_id, json(&run.status), run.idempotency_key, run.started_at, json(run)],
                )?;
            }
            DomainEvent::ViewUpserted { view } => {
                self.conn.execute(
                    "INSERT INTO views (id, workspace_id, data) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                    params![view.id, view.workspace_id, json(view)],
                )?;
            }
            DomainEvent::RunUpserted { run } => {
                self.conn.execute(
                    "INSERT INTO runs (id, view_id, status, created_at, data) VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT(id) DO UPDATE SET status = excluded.status, data = excluded.data",
                    params![run.id, run.view_id, run.status.as_str(), run.created_at, json(run)],
                )?;
            }
            DomainEvent::ItemUpserted { item } => {
                let existing: Option<i64> = self
                    .conn
                    .query_row("SELECT seq FROM items WHERE id = ?1", [&item.id], |r| r.get(0))
                    .optional()?;
                let seq = match existing {
                    Some(seq) => seq,
                    None => crate::db::next_counter(self.conn, "items")?,
                };
                self.conn.execute(
                    "INSERT INTO items (id, view_id, run_id, seq, data) VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                    params![item.id, item.view_id, item.run_id, seq, json(item)],
                )?;
            }
            // Version bodies and store values come as `Write`s in the same commit.
            DomainEvent::ViewVersionAdded { .. } | DomainEvent::ViewStoreChanged { .. } => {}
            DomainEvent::MemoryNodeUpserted { node } => {
                self.conn.execute(
                    "INSERT INTO memory_nodes (id, workspace_id, kind, updated_at, data) VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT(id) DO UPDATE SET updated_at = excluded.updated_at, data = excluded.data",
                    params![node.id, node.workspace_id, node.kind.as_str(), node.updated_at, json(node)],
                )?;
                self.unindex_node(&node.id)?;
                let mut body = node.body.clone();
                if node.kind == NodeKind::Entity {
                    let mut names = vec![normalize_name(&node.title)];
                    names.extend(node.aliases.iter().map(|a| normalize_name(a)));
                    for alias in names.into_iter().filter(|a| a.chars().count() >= 2) {
                        self.conn.execute(
                            "INSERT OR IGNORE INTO memory_aliases (workspace_id, alias, node_id) VALUES (?1, ?2, ?3)",
                            params![node.workspace_id, alias, node.id],
                        )?;
                    }
                    body.push('\n');
                    body.push_str(&node.aliases.join(" "));
                }
                // A deleted node is kept but found by nothing.
                if node.deleted_at.is_none() {
                    for source in &node.sources {
                        self.conn.execute(
                            "INSERT OR IGNORE INTO memory_sources (workspace_id, source, node_id) VALUES (?1, ?2, ?3)",
                            params![node.workspace_id, source.key(), node.id],
                        )?;
                    }
                    self.conn.execute(
                        "INSERT INTO memory_fts (node_id, workspace_id, kind, title, short, body) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![node.id, node.workspace_id, node.kind.as_str(), node.title, node.short, body],
                    )?;
                }
            }
            DomainEvent::MemoryNodeRemoved { node_id, .. } => {
                self.conn.execute("DELETE FROM memory_nodes WHERE id = ?1", [node_id])?;
                self.conn.execute("DELETE FROM memory_history WHERE node_id = ?1", [node_id])?;
                self.unindex_node(node_id)?;
            }
            DomainEvent::MemoryCleared { workspace_id, kinds } => {
                for kind in kinds {
                    let gone = "SELECT id FROM memory_nodes WHERE workspace_id = ?1 AND kind = ?2";
                    for sql in [
                        format!("DELETE FROM memory_edges WHERE from_id IN ({gone}) OR to_id IN ({gone})"),
                        format!("DELETE FROM memory_aliases WHERE node_id IN ({gone})"),
                        format!("DELETE FROM memory_sources WHERE node_id IN ({gone})"),
                        format!("DELETE FROM memory_history WHERE node_id IN ({gone})"),
                        "DELETE FROM memory_fts WHERE workspace_id = ?1 AND kind = ?2".to_string(),
                        "DELETE FROM memory_nodes WHERE workspace_id = ?1 AND kind = ?2".to_string(),
                    ] {
                        self.conn.execute(&sql, params![workspace_id, kind.as_str()])?;
                    }
                }
            }
            DomainEvent::MemoryEdgeUpserted { edge } => {
                self.conn.execute(
                    "INSERT INTO memory_edges (id, workspace_id, from_id, to_id, kind, status, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                     ON CONFLICT(id) DO UPDATE SET status = excluded.status, data = excluded.data",
                    params![edge.id, edge.workspace_id, edge.from, edge.to, edge.kind.as_str(), edge_status(edge.status), json(edge)],
                )?;
            }
            DomainEvent::MemoryEdgeRemoved { edge_id, .. } => {
                self.conn.execute("DELETE FROM memory_edges WHERE id = ?1", [edge_id])?;
            }
            DomainEvent::MemoryConsolidationUpserted { consolidation: c } => {
                self.conn.execute(
                    "INSERT INTO memory_consolidations (id, workspace_id, status, queued_at, data) VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT(id) DO UPDATE SET status = excluded.status, data = excluded.data",
                    params![c.id, c.workspace_id, c.status.as_str(), c.queued_at, json(c)],
                )?;
            }
        }
        Ok(())
    }

    pub fn write(&self, write: &Write) -> rusqlite::Result<()> {
        match write {
            Write::SetSourceData { workspace_id, source_id, data, at } => {
                self.conn.execute(
                    "INSERT INTO source_data (workspace_id, id, data, synced_at) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT(workspace_id, id) DO UPDATE SET data = excluded.data, synced_at = excluded.synced_at",
                    params![workspace_id, source_id, json(data), at],
                )?;
            }
            Write::InsertConnectorVersion { connector_id, version, script, author, at } => {
                self.conn.execute(
                    "INSERT INTO connector_versions (connector_id, version, script, author, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![connector_id, version, script, author, at],
                )?;
            }
            Write::InsertVersion(v) => {
                self.conn.execute(
                    "INSERT INTO view_versions (view_id, version, html, summary, author, run_id, created_at, restored_from, major, minor) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![v.view_id, v.version, v.html, v.summary, v.author.as_str(), v.run_id, v.created_at, v.restored_from, v.major, v.minor],
                )?;
            }
            Write::SetStoreValue { view_id, key, value, at } => {
                self.conn.execute(
                    "INSERT INTO view_store (view_id, key, value, updated_at) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT(view_id, key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                    params![view_id, key, value.to_string(), at],
                )?;
            }
            Write::DeleteStoreValue { view_id, key } => {
                self.conn.execute("DELETE FROM view_store WHERE view_id = ?1 AND key = ?2", params![view_id, key])?;
            }
            Write::ClearStore { view_id } => {
                self.conn.execute("DELETE FROM view_store WHERE view_id = ?1", [view_id])?;
            }
            Write::QueueIngest { id, workspace_id, request, at } => {
                self.conn.execute(
                    "INSERT INTO memory_ingests (id, workspace_id, status, request, created_at, updated_at) VALUES (?1, ?2, 'queued', ?3, ?4, ?4)",
                    params![id, workspace_id, json(request), at],
                )?;
            }
            Write::StartIngestAttempt { ids, at } => {
                for id in ids {
                    self.conn.execute("UPDATE memory_ingests SET attempts = attempts + 1, updated_at = ?2 WHERE id = ?1", params![id, at])?;
                }
            }
            Write::SettleIngest { id, status, error, at } => {
                self.conn.execute(
                    "UPDATE memory_ingests SET status = ?2, error = ?3, updated_at = ?4 WHERE id = ?1",
                    params![id, status, error, at],
                )?;
            }
            Write::RecordMemoryChange(change) => {
                self.conn.execute(
                    "INSERT INTO memory_history (workspace_id, node_id, at, data) VALUES (?1, ?2, ?3, ?4)",
                    params![change.workspace_id, change.node_id, change.at, json(change)],
                )?;
            }
            Write::SetMemorySession { workspace_id, session } => match session {
                Some(session) => {
                    self.conn.execute(
                        "INSERT INTO memory_sessions (workspace_id, data) VALUES (?1, ?2) ON CONFLICT(workspace_id) DO UPDATE SET data = excluded.data",
                        params![workspace_id, json(session)],
                    )?;
                }
                None => {
                    self.conn.execute("DELETE FROM memory_sessions WHERE workspace_id = ?1", [workspace_id])?;
                }
            },
            Write::ClearMemoryWork { workspace_id } => {
                self.conn.execute("DELETE FROM memory_ingests WHERE workspace_id = ?1 AND status = 'queued'", [workspace_id])?;
                self.conn.execute("DELETE FROM memory_sessions WHERE workspace_id = ?1", [workspace_id])?;
                // A consolidation under way stops writing; it reports itself failed when it ends.
                self.conn.execute(
                    "UPDATE memory_consolidations SET status = 'failed', \
                     data = json_set(data, '$.status', 'failed', '$.error', 'The memory was cleared.') \
                     WHERE workspace_id = ?1 AND status IN ('queued', 'running')",
                    [workspace_id],
                )?;
            }
            Write::SettleMemoryHistory { workspace_id, through_seq } => {
                self.conn.execute("DELETE FROM memory_history WHERE workspace_id = ?1 AND seq <= ?2", params![workspace_id, through_seq])?;
                self.conn.execute(
                    "UPDATE memory_history SET reviewed = 1 WHERE workspace_id = ?1 AND json_extract(data, '$.by') = 'consolidation'",
                    [workspace_id],
                )?;
            }
        }
        Ok(())
    }
}

fn edge_status(status: EdgeStatus) -> &'static str {
    match status {
        EdgeStatus::Active => "active",
        EdgeStatus::Suggested => "suggested",
        EdgeStatus::Rejected => "rejected",
    }
}

/// A request waiting for the ingestion agent.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedIngest {
    pub id: String,
    pub request: IngestRequest,
    /// Turns that already tried it.
    pub attempts: u32,
    /// Why the last try failed.
    pub error: Option<String>,
    pub created_at: String,
}

/// A full-text hit.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryHit {
    pub node_id: String,
    /// Lower is better (bm25).
    pub rank: f64,
    pub snippet: String,
}

impl Store<'_> {
    fn unindex_node(&self, node_id: &str) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM memory_aliases WHERE node_id = ?1", [node_id])?;
        self.conn.execute("DELETE FROM memory_sources WHERE node_id = ?1", [node_id])?;
        self.conn.execute("DELETE FROM memory_fts WHERE node_id = ?1", [node_id])?;
        Ok(())
    }

    pub fn memory_nodes(&self, workspace_id: &str, kind: NodeKind, limit: u32) -> Vec<MemoryNode> {
        self.many(
            "SELECT data FROM memory_nodes WHERE workspace_id = ?1 AND kind = ?2 ORDER BY updated_at DESC LIMIT ?3",
            params![workspace_id, kind.as_str(), limit],
        )
    }

    pub fn memory_edges_in(&self, workspace_id: &str, status: EdgeStatus, limit: u32) -> Vec<MemoryEdge> {
        self.many(
            "SELECT data FROM memory_edges WHERE workspace_id = ?1 AND status = ?2 LIMIT ?3",
            params![workspace_id, edge_status(status), limit],
        )
    }

    pub fn memory_all_edges(&self, workspace_id: &str, limit: u32) -> Vec<MemoryEdge> {
        self.many("SELECT data FROM memory_edges WHERE workspace_id = ?1 LIMIT ?2", params![workspace_id, limit])
    }

    /// Every normalized alias of the workspace's lexicon, with its entity.
    pub fn memory_aliases(&self, workspace_id: &str) -> Vec<(String, String)> {
        let result = (|| -> rusqlite::Result<Vec<(String, String)>> {
            let mut stmt = self.conn.prepare_cached("SELECT alias, node_id FROM memory_aliases WHERE workspace_id = ?1")?;
            let rows = stmt.query_map([workspace_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            self.failed(&error, "memory_aliases");
            Vec::new()
        })
    }

    /// Live tree nodes an ingested source fed.
    pub fn memory_nodes_for_source(&self, workspace_id: &str, source: &SourceRef) -> Vec<String> {
        let result = (|| -> rusqlite::Result<Vec<String>> {
            let mut stmt = self.conn.prepare_cached("SELECT node_id FROM memory_sources WHERE workspace_id = ?1 AND source = ?2")?;
            let rows = stmt.query_map(params![workspace_id, source.key()], |r| r.get(0))?;
            rows.collect()
        })();
        result.unwrap_or_else(|error| {
            self.failed(&error, "memory_sources");
            Vec::new()
        })
    }

    /// Full-text search over the workspace's memory, best first: a match in a title
    /// counts more than one in a short description, more than one in a long one.
    /// `query` is an FTS5 expression; `kinds` empty means every kind.
    pub fn memory_search(&self, workspace_id: &str, query: &str, kinds: &[NodeKind], offset: u32, limit: u32) -> Vec<MemoryHit> {
        let kinds: String = kinds.iter().map(|k| format!(",{},", k.as_str())).collect();
        let result = (|| -> rusqlite::Result<Vec<MemoryHit>> {
            let mut stmt = self.conn.prepare_cached(
                "SELECT node_id, bm25(memory_fts, 0, 0, 0, 10.0, 4.0, 1.0) AS rank, snippet(memory_fts, -1, '[', ']', '…', 16) FROM memory_fts \
                 WHERE memory_fts MATCH ?1 AND workspace_id = ?2 AND (?3 = '' OR instr(?3, ',' || kind || ',') > 0) \
                 ORDER BY rank LIMIT ?4 OFFSET ?5",
            )?;
            let rows = stmt.query_map(params![query, workspace_id, kinds, limit, offset], |r| {
                Ok(MemoryHit { node_id: r.get(0)?, rank: r.get(1)?, snippet: r.get(2)? })
            })?;
            rows.collect()
        })();
        // A malformed query is not a broken store.
        result.unwrap_or_else(|error| {
            tracing::debug!(%error, "memory search failed");
            Vec::new()
        })
    }

    /// What was queued for a workspace's memory and not filed yet, oldest first.
    pub fn queued_ingests(&self, workspace_id: &str, limit: u32) -> Vec<QueuedIngest> {
        type Row = (String, String, u32, Option<String>, String);
        let result = (|| -> rusqlite::Result<Vec<Row>> {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, request, attempts, error, created_at FROM memory_ingests WHERE workspace_id = ?1 AND status = 'queued' ORDER BY created_at, id LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![workspace_id, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
            rows.collect()
        })();
        match result {
            Ok(rows) => rows
                .into_iter()
                .filter_map(|(id, request, attempts, error, created_at)| Some(QueuedIngest { id, request: decode(request)?, attempts, error, created_at }))
                .collect(),
            Err(error) => {
                self.failed(&error, "memory_ingests");
                Vec::new()
            }
        }
    }

    /// The ingestion agent's conversation in a workspace.
    pub fn memory_session(&self, workspace_id: &str) -> Option<MemorySession> {
        self.one("SELECT data FROM memory_sessions WHERE workspace_id = ?1", workspace_id)
    }

    /// Changes of a node since the last consolidation, oldest first.
    pub fn memory_history(&self, node_id: &str) -> Vec<MemoryChange> {
        self.many("SELECT data FROM memory_history WHERE node_id = ?1 ORDER BY seq", [node_id])
    }

    /// A node's history as the memory page shows it, oldest first.
    pub fn memory_history_entries(&self, node_id: &str) -> Vec<MemoryHistoryEntry> {
        let result = (|| -> rusqlite::Result<Vec<(String, bool)>> {
            let mut stmt = self.conn.prepare_cached("SELECT data, reviewed FROM memory_history WHERE node_id = ?1 ORDER BY seq")?;
            let rows = stmt.query_map([node_id], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)))?;
            rows.collect()
        })();
        match result {
            Ok(rows) => rows.into_iter().filter_map(|(data, reviewed)| Some(MemoryHistoryEntry { change: decode(data)?, reviewed })).collect(),
            Err(error) => {
                self.failed(&error, "memory_history");
                Vec::new()
            }
        }
    }

    /// The last change recorded in a workspace's history (0: none).
    pub fn memory_history_last_seq(&self, workspace_id: &str) -> i64 {
        self.conn
            .query_row("SELECT coalesce(max(seq), 0) FROM memory_history WHERE workspace_id = ?1", [workspace_id], |r| r.get(0))
            .unwrap_or(0)
    }

    /// Changes waiting for a consolidation, oldest first, up to `through_seq`: what
    /// others did since the last one (a failed one's partial work included).
    pub fn memory_pending_changes(&self, workspace_id: &str, through_seq: i64) -> Vec<MemoryChange> {
        self.many(
            "SELECT data FROM memory_history WHERE workspace_id = ?1 AND reviewed = 0 AND seq <= ?2 ORDER BY seq",
            params![workspace_id, through_seq],
        )
    }

    /// How many changes by others than the consolidation wait for it, and when the
    /// oldest was made.
    pub fn memory_pending_summary(&self, workspace_id: &str) -> (u32, Option<String>) {
        self.conn
            .query_row(
                "SELECT count(*), min(at) FROM memory_history WHERE workspace_id = ?1 AND reviewed = 0 \
                 AND json_extract(data, '$.by') <> 'consolidation'",
                [workspace_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, None))
    }

    /// Changes after `seq` waiting for the next consolidation, per node.
    pub fn memory_pending_after(&self, workspace_id: &str, seq: i64) -> std::collections::HashMap<String, u32> {
        let result = (|| -> rusqlite::Result<Vec<(String, u32)>> {
            let mut stmt = self.conn.prepare_cached(
                "SELECT node_id, count(*) FROM memory_history WHERE workspace_id = ?1 AND seq > ?2 AND reviewed = 0 \
                 AND json_extract(data, '$.by') <> 'consolidation' GROUP BY node_id",
            )?;
            let rows = stmt.query_map(params![workspace_id, seq], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })();
        result.unwrap_or_default().into_iter().collect()
    }

    /// Changes made by the consolidation after `seq`: (all, restorations).
    pub fn memory_consolidation_work(&self, workspace_id: &str, seq: i64) -> (u32, u32) {
        self.conn
            .query_row(
                "SELECT count(*), coalesce(sum(json_extract(data, '$.op') = 'restore'), 0) FROM memory_history \
                 WHERE workspace_id = ?1 AND seq > ?2 AND json_extract(data, '$.by') = 'consolidation'",
                params![workspace_id, seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0))
    }

    /// Deleted nodes of the tree still kept (a consolidation decides), latest first.
    pub fn memory_tombstones(&self, workspace_id: &str) -> Vec<MemoryNode> {
        self.many(
            "SELECT data FROM memory_nodes WHERE workspace_id = ?1 AND kind = 'topic' AND json_extract(data, '$.deletedAt') IS NOT NULL \
             ORDER BY json_extract(data, '$.deletedAt') DESC",
            [workspace_id],
        )
    }

    pub fn memory_consolidation(&self, id: &str) -> Option<MemoryConsolidation> {
        self.one("SELECT data FROM memory_consolidations WHERE id = ?1", id)
    }

    /// The queued or running consolidation of a workspace.
    pub fn memory_consolidation_active(&self, workspace_id: &str) -> Option<MemoryConsolidation> {
        self.many(
            "SELECT data FROM memory_consolidations WHERE workspace_id = ?1 AND status IN ('queued', 'running') ORDER BY queued_at DESC LIMIT 1",
            [workspace_id],
        )
        .into_iter()
        .next()
    }

    /// The latest consolidation that ended (`done`: the latest that succeeded).
    pub fn memory_consolidation_last(&self, workspace_id: &str, done: bool) -> Option<MemoryConsolidation> {
        let statuses = if done { "('done')" } else { "('done', 'failed')" };
        self.many(
            &format!("SELECT data FROM memory_consolidations WHERE workspace_id = ?1 AND status IN {statuses} ORDER BY queued_at DESC LIMIT 1"),
            [workspace_id],
        )
        .into_iter()
        .next()
    }

    pub fn ingest_request(&self, id: &str) -> Option<(String, IngestRequest, String)> {
        let row: Option<(String, String, String)> = self
            .conn
            .query_row("SELECT workspace_id, request, status FROM memory_ingests WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .unwrap_or(None);
        let (workspace_id, request, status) = row?;
        Some((workspace_id, decode(request)?, status))
    }

    /// Why an ingestion failed, if it did.
    pub fn ingest_error(&self, id: &str) -> Option<String> {
        self.conn.query_row("SELECT error FROM memory_ingests WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0)).optional().unwrap_or(None).flatten()
    }
}

impl ReadModel for Store<'_> {
    fn connector(&self, id: &str) -> Option<Connector> {
        Store::connector(self, id)
    }

    fn connectors_in_workspace(&self, workspace_id: &str) -> Vec<Connector> {
        self.many("SELECT data FROM connectors WHERE workspace_id = ?1 ORDER BY id", [workspace_id])
    }

    fn memory_node(&self, id: &str) -> Option<MemoryNode> {
        self.one("SELECT data FROM memory_nodes WHERE id = ?1", id)
    }

    fn memory_edge(&self, id: &str) -> Option<MemoryEdge> {
        self.one("SELECT data FROM memory_edges WHERE id = ?1", id)
    }

    fn memory_edges(&self, node_id: &str) -> Vec<MemoryEdge> {
        self.many("SELECT data FROM memory_edges WHERE from_id = ?1 OR to_id = ?1", [node_id])
    }

    fn memory_children(&self, workspace_id: &str, parent_id: Option<&str>) -> Vec<MemoryNode> {
        let mut list: Vec<MemoryNode> = match parent_id {
            Some(parent) => self.many(
                "SELECT data FROM memory_nodes WHERE workspace_id = ?1 AND json_extract(data, '$.parentId') = ?2 AND kind = 'topic'",
                params![workspace_id, parent],
            ),
            None => self.many(
                "SELECT data FROM memory_nodes WHERE workspace_id = ?1 AND json_extract(data, '$.parentId') IS NULL AND kind = 'topic'",
                params![workspace_id],
            ),
        };
        list.sort_by_key(|n| n.title.to_lowercase());
        list
    }

    fn views_in_workspace(&self, workspace_id: &str) -> Vec<View> {
        self.many("SELECT data FROM views WHERE workspace_id = ?1", [workspace_id])
    }

    fn task_runs_since(&self, view_id: &str, since: &str) -> u32 {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM runs WHERE view_id = ?1 AND created_at >= ?2 AND json_extract(data, '$.kind') = 'task'",
                params![view_id, since],
                |r| r.get(0),
            )
            .unwrap_or_else(|error| {
                self.failed(&error, "runs");
                u32::MAX
            })
    }

    fn workspace(&self, id: &str) -> Option<Workspace> {
        self.one("SELECT data FROM workspaces WHERE id = ?1", id)
    }

    fn view(&self, id: &str) -> Option<View> {
        self.one("SELECT data FROM views WHERE id = ?1", id)
    }

    fn run(&self, id: &str) -> Option<Run> {
        self.one("SELECT data FROM runs WHERE id = ?1", id)
    }

    fn account(&self, id: &str) -> Option<Account> {
        self.one("SELECT data FROM accounts WHERE id = ?1", id)
    }

    fn accounts(&self) -> Vec<Account> {
        let mut list: Vec<Account> = self.many("SELECT data FROM accounts", []);
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        list
    }

    fn active_runs(&self) -> Vec<Run> {
        let mut list: Vec<Run> = self.many("SELECT data FROM runs WHERE status IN ('queued', 'running')", []);
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }

    fn version(&self, view_id: &str, version: u32) -> Option<ViewVersion> {
        self.conn
            .query_row(
                "SELECT html, summary, author, run_id, created_at, restored_from, COALESCE(major, version), COALESCE(minor, 0) \
                 FROM view_versions WHERE view_id = ?1 AND version = ?2",
                params![view_id, version],
                |r| {
                    Ok(ViewVersion {
                        view_id: view_id.to_string(),
                        version,
                        html: r.get(0)?,
                        summary: r.get(1)?,
                        author: VersionAuthor::parse(&r.get::<_, String>(2)?),
                        run_id: r.get(3)?,
                        created_at: r.get(4)?,
                        restored_from: r.get(5)?,
                        major: r.get(6)?,
                        minor: r.get(7)?,
                    })
                },
            )
            .optional()
            .unwrap_or_else(|error| {
                self.failed(&error, "view_versions");
                None
            })
    }
}

/// Serializes an entity to its JSON column.
fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("entities always serialize")
}
