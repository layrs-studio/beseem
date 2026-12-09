//! SQLite persistence. Projections are the source of truth (one table per entity,
//! JSON in `data`); `events` is a short replay log; `command_receipts` makes commands
//! idempotent; `outbox` holds side effects committed with the state requiring them.

use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

const MIGRATIONS: &[(u32, &str, &str)] = &[
    (
    1,
    "initial",
    r#"
    CREATE TABLE events (
        sequence INTEGER PRIMARY KEY AUTOINCREMENT,
        at TEXT NOT NULL,
        type TEXT NOT NULL,
        payload TEXT NOT NULL
    );
    CREATE TABLE command_receipts (
        command_id TEXT PRIMARY KEY,
        result TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE TABLE workspaces (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE accounts (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE views (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, data TEXT NOT NULL);
    CREATE INDEX views_by_workspace ON views(workspace_id);
    CREATE TABLE view_versions (
        view_id TEXT NOT NULL,
        version INTEGER NOT NULL,
        html TEXT NOT NULL,
        summary TEXT NOT NULL,
        author TEXT NOT NULL,
        run_id TEXT,
        created_at TEXT NOT NULL,
        PRIMARY KEY (view_id, version)
    );
    CREATE TABLE view_store (
        view_id TEXT NOT NULL,
        key TEXT NOT NULL,
        value TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (view_id, key)
    );
    CREATE TABLE runs (
        id TEXT PRIMARY KEY,
        view_id TEXT NOT NULL,
        status TEXT NOT NULL,
        created_at TEXT NOT NULL,
        data TEXT NOT NULL
    );
    CREATE INDEX runs_by_view ON runs(view_id, created_at);
    CREATE INDEX runs_by_status ON runs(status);
    CREATE TABLE items (
        id TEXT PRIMARY KEY,
        view_id TEXT NOT NULL,
        run_id TEXT NOT NULL,
        seq INTEGER NOT NULL,
        data TEXT NOT NULL
    );
    CREATE INDEX items_by_view ON items(view_id, seq);
    CREATE TABLE outbox (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        lane TEXT NOT NULL,
        kind TEXT NOT NULL,
        payload TEXT NOT NULL,
        dedupe_key TEXT UNIQUE,
        status TEXT NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        available_at INTEGER NOT NULL,
        last_error TEXT,
        created_at TEXT NOT NULL
    );
    CREATE INDEX outbox_ready ON outbox(status, available_at);
    CREATE TABLE counters (name TEXT PRIMARY KEY, value INTEGER NOT NULL);
    "#,
    ),
    (2, "version_restored_from", "ALTER TABLE view_versions ADD COLUMN restored_from INTEGER;"),
    (
        3,
        "workspace_memory",
        r#"
    CREATE TABLE memory_nodes (
        id TEXT PRIMARY KEY,
        workspace_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        data TEXT NOT NULL
    );
    CREATE INDEX memory_nodes_by_workspace ON memory_nodes(workspace_id, kind, updated_at);
    CREATE INDEX memory_nodes_by_thread ON memory_nodes(workspace_id, json_extract(data, '$.source.threadKey'));
    CREATE TABLE memory_edges (
        id TEXT PRIMARY KEY,
        workspace_id TEXT NOT NULL,
        from_id TEXT NOT NULL,
        to_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        status TEXT NOT NULL,
        data TEXT NOT NULL
    );
    CREATE INDEX memory_edges_from ON memory_edges(from_id);
    CREATE INDEX memory_edges_to ON memory_edges(to_id);
    CREATE INDEX memory_edges_by_workspace ON memory_edges(workspace_id, status);
    -- Names and aliases of entities, normalized: how text is matched to the lexicon.
    CREATE TABLE memory_aliases (
        workspace_id TEXT NOT NULL,
        alias TEXT NOT NULL,
        node_id TEXT NOT NULL,
        PRIMARY KEY (workspace_id, alias, node_id)
    );
    CREATE INDEX memory_aliases_by_node ON memory_aliases(node_id);
    -- Source references already ingested: ingesting one again updates its entry.
    CREATE TABLE memory_sources (
        workspace_id TEXT NOT NULL,
        source TEXT NOT NULL,
        node_id TEXT NOT NULL,
        PRIMARY KEY (workspace_id, source)
    );
    CREATE INDEX memory_sources_by_node ON memory_sources(node_id);
    CREATE VIRTUAL TABLE memory_fts USING fts5(
        node_id UNINDEXED, workspace_id UNINDEXED, kind UNINDEXED, text,
        tokenize = 'unicode61 remove_diacritics 2'
    );
    CREATE TABLE memory_ingests (
        id TEXT PRIMARY KEY,
        workspace_id TEXT NOT NULL,
        status TEXT NOT NULL,
        entry_id TEXT,
        error TEXT,
        request TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX memory_ingests_by_workspace ON memory_ingests(workspace_id, created_at);
    "#,
    ),
    (
        4,
        "logins",
        r#"
    CREATE TABLE logins (id TEXT PRIMARY KEY, data TEXT NOT NULL);
    "#,
    ),
    (
        5,
        "connectors",
        r#"
    CREATE TABLE connectors (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, data TEXT NOT NULL);
    CREATE TABLE connector_versions (
        connector_id TEXT NOT NULL,
        version INTEGER NOT NULL,
        script TEXT NOT NULL,
        author TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (connector_id, version)
    );
    CREATE TABLE connector_runs (
        id TEXT PRIMARY KEY,
        connector_id TEXT NOT NULL,
        action_id TEXT NOT NULL,
        status TEXT NOT NULL,
        idempotency_key TEXT,
        started_at TEXT NOT NULL,
        data TEXT NOT NULL
    );
    CREATE INDEX connector_runs_by_action ON connector_runs(connector_id, action_id, started_at);
    "#,
    ),
    (
        6,
        "connector_confirmations",
        r#"
    CREATE TABLE connector_confirmations (id TEXT PRIMARY KEY, status TEXT NOT NULL, created_at TEXT NOT NULL, data TEXT NOT NULL);
    "#,
    ),
    (
        7,
        "connector_events",
        r#"
    CREATE TABLE connector_cursors (connector_id TEXT NOT NULL, kind TEXT NOT NULL, cursor TEXT NOT NULL, PRIMARY KEY (connector_id, kind));
    CREATE TABLE connector_events (
        id TEXT PRIMARY KEY,
        connector_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        key TEXT NOT NULL,
        at TEXT NOT NULL,
        data TEXT NOT NULL,
        UNIQUE (connector_id, kind, key)
    );
    "#,
    ),
    (
        8,
        "sources",
        r#"
    CREATE TABLE sources (workspace_id TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY (workspace_id, id));
    CREATE TABLE source_data (workspace_id TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL, synced_at TEXT NOT NULL, PRIMARY KEY (workspace_id, id));
    "#,
    ),
    (
        9,
        "memory_tree",
        r#"
    -- The tree replaces topics and entries: the memory of the tree starts from zero.
    DELETE FROM memory_edges WHERE kind IN ('about', 'involves', 'refers_to', 'follows', 'supersedes', 'depends_on')
        OR from_id IN (SELECT id FROM memory_nodes WHERE kind IN ('topic', 'entry'))
        OR to_id IN (SELECT id FROM memory_nodes WHERE kind IN ('topic', 'entry'));
    DELETE FROM memory_nodes WHERE kind IN ('topic', 'entry');
    DROP INDEX memory_nodes_by_thread;
    CREATE INDEX memory_nodes_by_parent ON memory_nodes(workspace_id, json_extract(data, '$.parentId'));
    DELETE FROM outbox WHERE kind IN ('memory.ingest', 'memory.summarize');
    -- A source can feed several nodes, and a node several sources.
    DROP TABLE memory_sources;
    CREATE TABLE memory_sources (
        workspace_id TEXT NOT NULL,
        source TEXT NOT NULL,
        node_id TEXT NOT NULL,
        PRIMARY KEY (workspace_id, source, node_id)
    );
    CREATE INDEX memory_sources_by_node ON memory_sources(node_id);
    -- Title, short and long description apart, so a title match ranks first.
    DROP TABLE memory_fts;
    CREATE VIRTUAL TABLE memory_fts USING fts5(
        node_id UNINDEXED, workspace_id UNINDEXED, kind UNINDEXED, title, short, body,
        tokenize = 'unicode61 remove_diacritics 2'
    );
    INSERT INTO memory_fts (node_id, workspace_id, kind, title, short, body)
        SELECT id, workspace_id, kind, json_extract(data, '$.title'), '',
            coalesce(json_extract(data, '$.body'), '') || ' ' || coalesce((SELECT group_concat(value, ' ') FROM json_each(data, '$.aliases')), '')
        FROM memory_nodes;
    DROP TABLE memory_ingests;
    CREATE TABLE memory_ingests (
        id TEXT PRIMARY KEY,
        workspace_id TEXT NOT NULL,
        status TEXT NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        error TEXT,
        request TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX memory_ingests_queued ON memory_ingests(workspace_id, status, created_at);
    -- Changes of tree nodes since the last consolidation.
    CREATE TABLE memory_history (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        workspace_id TEXT NOT NULL,
        node_id TEXT NOT NULL,
        at TEXT NOT NULL,
        data TEXT NOT NULL
    );
    CREATE INDEX memory_history_by_node ON memory_history(node_id);
    CREATE INDEX memory_history_by_workspace ON memory_history(workspace_id, seq);
    -- The ingestion agent's ongoing conversation, per workspace.
    CREATE TABLE memory_sessions (workspace_id TEXT PRIMARY KEY, data TEXT NOT NULL);
    "#,
    ),
    (
        10,
        "memory_consolidation",
        r#"
    -- The consolidation's own changes stay visible after it, marked as reviewed.
    ALTER TABLE memory_history ADD COLUMN reviewed INTEGER NOT NULL DEFAULT 0;
    UPDATE memory_history SET data = json_set(data, '$.by', 'consolidation') WHERE json_extract(data, '$.by') = 'cleanup';
    UPDATE memory_nodes SET data = json_set(data, '$.createdBy', 'consolidation') WHERE json_extract(data, '$.createdBy') = 'cleanup';
    UPDATE memory_edges SET data = json_set(data, '$.createdBy', 'consolidation') WHERE json_extract(data, '$.createdBy') = 'cleanup';
    CREATE TABLE memory_consolidations (
        id TEXT PRIMARY KEY,
        workspace_id TEXT NOT NULL,
        status TEXT NOT NULL,
        queued_at TEXT NOT NULL,
        data TEXT NOT NULL
    );
    CREATE INDEX memory_consolidations_by_workspace ON memory_consolidations(workspace_id, queued_at);
    "#,
    ),
    (
        11,
        "version_labels",
        r#"
    -- Displayed `major.minor` of each version; versions saved before read as `version.0`.
    ALTER TABLE view_versions ADD COLUMN major INTEGER;
    ALTER TABLE view_versions ADD COLUMN minor INTEGER;
    UPDATE view_versions SET major = version, minor = 0 WHERE major IS NULL;
    "#,
    ),
];

/// One connection behind a mutex: every state change is a short synchronous
/// transaction, which also serializes "read state, then write" sequences.
pub struct Database {
    conn: Mutex<Connection>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        Self::init(Connection::open(path).with_context(|| format!("opening {}", path.display()))?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let db = Self { conn: Mutex::new(conn) };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        let mut conn = self.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL)",
        )?;
        for (version, name, sql) in MIGRATIONS {
            let applied: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = ?1)",
                [version],
                |r| r.get(0),
            )?;
            if applied {
                continue;
            }
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
                rusqlite::params![version, name, crate::util::now_iso()],
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    /// The connection. Never held across an `.await`.
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves SQLite consistent (transactions roll back).
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Monotonic counter (orders timeline items).
pub fn next_counter(conn: &Connection, name: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "INSERT INTO counters (name, value) VALUES (?1, 1) ON CONFLICT(name) DO UPDATE SET value = value + 1 RETURNING value",
        [name],
        |r| r.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_starts_from_zero_and_the_lexicon_stays() {
        let conn = Connection::open_in_memory().unwrap();
        for (version, _, sql) in MIGRATIONS.iter().filter(|m| m.0 < 9) {
            conn.execute_batch(sql).unwrap_or_else(|e| panic!("migration {version}: {e}"));
        }
        conn.execute_batch(
            r#"
            INSERT INTO memory_nodes VALUES ('t', 'w', 'topic', 'x', '{"title":"Litige"}');
            INSERT INTO memory_nodes VALUES ('e', 'w', 'entry', 'x', '{"title":"Mail","source":{"threadKey":"t1"}}');
            INSERT INTO memory_nodes VALUES ('p', 'w', 'entity', 'x', '{"title":"Arcadia","body":"Client","aliases":["ARC"]}');
            INSERT INTO memory_edges VALUES ('e1', 'w', 'e', 'p', 'involves', 'active', '{}');
            INSERT INTO memory_edges VALUES ('e2', 'w', 'p', 'p2', 'works_for', 'active', '{}');
            INSERT INTO memory_sources VALUES ('w', 'email:m1', 'e');
            INSERT INTO memory_ingests VALUES ('i', 'w', 'done', 'e', NULL, '{}', 'x', 'x');
            INSERT INTO outbox (lane, kind, payload, status, available_at, created_at) VALUES ('memory:w', 'memory.summarize', '{}', 'pending', 0, 'x');
            "#,
        )
        .unwrap();
        conn.execute_batch(MIGRATIONS.iter().find(|m| m.0 == 9).unwrap().2).unwrap();
        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM memory_nodes"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM memory_edges"), 1, "links between lexicon entries stay");
        assert_eq!(count("SELECT COUNT(*) FROM memory_ingests") + count("SELECT COUNT(*) FROM outbox"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM memory_fts WHERE memory_fts MATCH 'arc'"), 1, "aliases are searchable");
    }

    #[test]
    fn versions_saved_before_labels_read_as_n_dot_0() {
        use beseem_core::{next_version_label, ReadModel, VersionChange};
        let conn = Connection::open_in_memory().unwrap();
        for (version, _, sql) in MIGRATIONS.iter().filter(|m| m.0 < 11) {
            conn.execute_batch(sql).unwrap_or_else(|e| panic!("migration {version}: {e}"));
        }
        for n in 1..=3 {
            conn.execute(
                "INSERT INTO view_versions (view_id, version, html, summary, author, run_id, created_at) VALUES ('v', ?1, '<p></p>', '', 'ai', NULL, 'x')",
                [n],
            )
            .unwrap();
        }
        conn.execute_batch(MIGRATIONS.iter().find(|m| m.0 == 11).unwrap().2).unwrap();
        // A row written without a label (e.g. by an older build) reads the same way.
        conn.execute("INSERT INTO view_versions (view_id, version, html, summary, author, run_id, created_at) VALUES ('v', 4, '', '', 'user', NULL, 'x')", [])
            .unwrap();
        let store = crate::store::Store::new(&conn);
        let labels: Vec<String> = store.versions("v").iter().map(|v| v.label()).collect();
        assert_eq!(labels, ["1.0", "2.0", "3.0", "4.0"]);
        let last = store.version("v", 3).unwrap();
        assert_eq!(last.label(), "3.0");
        assert_eq!(next_version_label(Some(last.label_parts()), VersionChange::Minor), (3, 1), "the next change continues from 3.0");
    }
}
