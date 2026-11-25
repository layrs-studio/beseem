import type {
  Account,
  DomainEvent,
  Item,
  Run,
  StoreEntry,
  View,
  ViewVersion,
  ViewVersionInfo,
  Workspace,
} from "@beseem/contracts";
import type { Database } from "../persistence/Database.ts";

const parse = <T>(row: { data: string } | undefined): T | undefined =>
  row ? (JSON.parse(row.data) as T) : undefined;

/**
 * Read model + projection writer. Projections are the source of truth; `apply`
 * is only ever called inside an EventSink transaction.
 */
export class ProjectionStore {
  constructor(private readonly db: Database) {}

  // ---- reads -------------------------------------------------------------

  getWorkspace(id: string): Workspace | undefined {
    return parse(this.db.get("SELECT data FROM workspaces WHERE id = ?", [id]));
  }

  listWorkspaces(): Workspace[] {
    return this.db
      .all<{ data: string }>("SELECT data FROM workspaces")
      .map((r) => JSON.parse(r.data) as Workspace)
      .sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  }

  getAccount(id: string): Account | undefined {
    return parse(this.db.get("SELECT data FROM accounts WHERE id = ?", [id]));
  }

  listAccounts(): Account[] {
    return this.db
      .all<{ data: string }>("SELECT data FROM accounts")
      .map((r) => JSON.parse(r.data) as Account)
      .sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  }

  getView(id: string): View | undefined {
    return parse(this.db.get("SELECT data FROM views WHERE id = ?", [id]));
  }

  listViews(): View[] {
    return this.db
      .all<{ data: string }>("SELECT data FROM views")
      .map((r) => JSON.parse(r.data) as View)
      .sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  }

  getVersion(viewId: string, version: number): ViewVersion | undefined {
    const row = this.db.get<{
      view_id: string;
      version: number;
      html: string;
      summary: string;
      author: ViewVersion["author"];
      run_id: string | null;
      created_at: string;
    }>("SELECT * FROM view_versions WHERE view_id = ? AND version = ?", [viewId, version]);
    if (!row) return undefined;
    return {
      viewId: row.view_id,
      version: row.version,
      html: row.html,
      summary: row.summary,
      author: row.author,
      runId: row.run_id,
      createdAt: row.created_at,
    };
  }

  listVersions(viewId: string): ViewVersionInfo[] {
    return this.db
      .all<{
        view_id: string;
        version: number;
        summary: string;
        author: ViewVersion["author"];
        run_id: string | null;
        created_at: string;
      }>(
        "SELECT view_id, version, summary, author, run_id, created_at FROM view_versions WHERE view_id = ? ORDER BY version",
        [viewId],
      )
      .map((r) => ({
        viewId: r.view_id,
        version: r.version,
        summary: r.summary,
        author: r.author,
        runId: r.run_id,
        createdAt: r.created_at,
      }));
  }

  getRun(id: string): Run | undefined {
    return parse(this.db.get("SELECT data FROM runs WHERE id = ?", [id]));
  }

  listRunsForView(viewId: string, limit = 50): Run[] {
    return this.db
      .all<{ data: string }>(
        "SELECT data FROM runs WHERE view_id = ? ORDER BY created_at DESC LIMIT ?",
        [viewId, limit],
      )
      .map((r) => JSON.parse(r.data) as Run)
      .reverse();
  }

  listActiveRuns(): Run[] {
    return this.db
      .all<{ data: string }>(
        "SELECT data FROM runs WHERE status IN ('queued', 'running') ORDER BY created_at",
      )
      .map((r) => JSON.parse(r.data) as Run);
  }

  getItem(id: string): Item | undefined {
    return parse(this.db.get("SELECT data FROM items WHERE id = ?", [id]));
  }

  listItems(viewId: string, limit = 500): Item[] {
    return this.db
      .all<{ data: string }>(
        "SELECT data FROM items WHERE view_id = ? ORDER BY seq DESC LIMIT ?",
        [viewId, limit],
      )
      .map((r) => JSON.parse(r.data) as Item)
      .reverse();
  }

  listStore(viewId: string): StoreEntry[] {
    return this.db
      .all<{ key: string; value: string; updated_at: string }>(
        "SELECT key, value, updated_at FROM view_store WHERE view_id = ? ORDER BY key",
        [viewId],
      )
      .map((r) => ({ key: r.key, value: JSON.parse(r.value), updatedAt: r.updated_at }));
  }

  getStoreEntry(viewId: string, key: string): StoreEntry | undefined {
    const r = this.db.get<{ key: string; value: string; updated_at: string }>(
      "SELECT key, value, updated_at FROM view_store WHERE view_id = ? AND key = ?",
      [viewId, key],
    );
    return r ? { key: r.key, value: JSON.parse(r.value), updatedAt: r.updated_at } : undefined;
  }

  // ---- writes that are not events (bulk payloads) -------------------------

  /** Version bodies are stored outside the event (events only carry metadata). */
  insertVersionBody(version: ViewVersion): void {
    this.db.run(
      "INSERT INTO view_versions (view_id, version, html, summary, author, run_id, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
      [
        version.viewId,
        version.version,
        version.html,
        version.summary,
        version.author,
        version.runId,
        version.createdAt,
      ],
    );
  }

  writeStoreValue(viewId: string, key: string, value: unknown, at: string): void {
    this.db.run(
      "INSERT INTO view_store (view_id, key, value, updated_at) VALUES (?, ?, ?, ?) ON CONFLICT(view_id, key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
      [viewId, key, JSON.stringify(value ?? null), at],
    );
  }

  deleteStoreValue(viewId: string, key: string): void {
    this.db.run("DELETE FROM view_store WHERE view_id = ? AND key = ?", [viewId, key]);
  }

  // ---- projection --------------------------------------------------------

  apply(event: DomainEvent): void {
    switch (event.type) {
      case "workspace.upserted":
        this.db.run(
          "INSERT INTO workspaces (id, data) VALUES (?, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
          [event.workspace.id, JSON.stringify(event.workspace)],
        );
        return;
      case "account.upserted":
        this.db.run(
          "INSERT INTO accounts (id, data) VALUES (?, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
          [event.account.id, JSON.stringify(event.account)],
        );
        return;
      case "account.removed":
        this.db.run("DELETE FROM accounts WHERE id = ?", [event.accountId]);
        return;
      case "view.upserted":
        this.db.run(
          "INSERT INTO views (id, workspace_id, data) VALUES (?, ?, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
          [event.view.id, event.view.workspaceId, JSON.stringify(event.view)],
        );
        return;
      case "view.version.added":
        // Body written by insertVersionBody in the same transaction.
        return;
      case "run.upserted":
        this.db.run(
          "INSERT INTO runs (id, view_id, status, created_at, data) VALUES (?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET status = excluded.status, data = excluded.data",
          [
            event.run.id,
            event.run.viewId,
            event.run.status,
            event.run.createdAt,
            JSON.stringify(event.run),
          ],
        );
        return;
      case "item.upserted": {
        const existing = this.db.get<{ seq: number }>("SELECT seq FROM items WHERE id = ?", [
          event.item.id,
        ]);
        const seq = existing?.seq ?? this.db.nextCounter("items");
        this.db.run(
          "INSERT INTO items (id, view_id, run_id, seq, data) VALUES (?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
          [event.item.id, event.item.viewId, event.item.runId, seq, JSON.stringify(event.item)],
        );
        return;
      }
      case "view.store.changed":
        return;
    }
  }
}
