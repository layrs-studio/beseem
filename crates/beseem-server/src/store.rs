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
                "SELECT version, summary, author, run_id, created_at, restored_from FROM view_versions WHERE view_id = ?1 ORDER BY version",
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
        }
        Ok(())
    }

    pub fn write(&self, write: &Write) -> rusqlite::Result<()> {
        match write {
            Write::InsertVersion(v) => {
                self.conn.execute(
                    "INSERT INTO view_versions (view_id, version, html, summary, author, run_id, created_at, restored_from)                      VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![v.view_id, v.version, v.html, v.summary, v.author.as_str(), v.run_id, v.created_at, v.restored_from],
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
        }
        Ok(())
    }
}

impl ReadModel for Store<'_> {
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
                "SELECT html, summary, author, run_id, created_at, restored_from FROM view_versions WHERE view_id = ?1 AND version = ?2",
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
