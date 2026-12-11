// Method map of the JSON-RPC socket, over types generated from Rust.
import type {
  Account,
  CallReply,
  CatalogEntry,
  Connector,
  ConnectorRun,
  Source,
  Command,
  CommandResult,
  ConsolidationActivity,
  IngestRequest,
  SiteLogin,
  LoginState,
  MemoryConsolidation,
  MemoryEdge,
  MemoryHistoryEntry,
  MemoryNode,
  ModelOption,
  ProviderKind,
  ServerPush,
  ShellSnapshot,
  StoreEntry,
  TaskRunInfo,
  ViewSnapshot,
  ViewExport,
  ViewVersion,
} from "./generated/index";

/** The consolidations of a workspace's memory, as the memory page shows them. */
export interface ConsolidationState {
  /** The one queued or running. */
  current: MemoryConsolidation | null;
  /** The latest that ended (done or failed). */
  last: MemoryConsolidation | null;
  /** The latest that succeeded. */
  lastDone: MemoryConsolidation | null;
  /** Deleted nodes (not shown) and their changes waiting for the next consolidation. */
  deletedChanges: Record<string, number>;
  /** What the running consolidation is doing now (pushed live afterwards). */
  activity: ConsolidationActivity | null;
}

/** Everything the memory page shows for a workspace. */
export interface MemorySnapshot {
  workspaceId: string;
  nodes: MemoryNode[];
  edges: MemoryEdge[];
  consolidation: ConsolidationState;
}

/** Request/response methods. Params and results are JSON. */
export interface RpcMethods {
  "shell.snapshot": { params: Record<string, never>; result: ShellSnapshot };
  "view.snapshot": { params: { viewId: string }; result: ViewSnapshot };
  "view.version": { params: { viewId: string; version: number }; result: ViewVersion };
  dispatch: { params: { command: Command }; result: CommandResult };
  "events.subscribe": { params: { afterSequence: number }; result: { sequence: number } };
  "accounts.detect": { params: Record<string, never>; result: Account[] };
  "accounts.add": { params: { accountId: string; provider: ProviderKind; label: string }; result: Account };
  "accounts.refresh": { params: { accountId: string }; result: Account };
  "accounts.remove": { params: { accountId: string }; result: { removed: boolean } };
  "accounts.models": { params: { accountId: string }; result: ModelOption[] };
  "accounts.login.start": { params: { accountId: string }; result: LoginState };
  "accounts.login.input": { params: { loginId: string; text: string }; result: LoginState };
  "accounts.login.cancel": { params: { loginId: string }; result: LoginState };
  "store.list": { params: { viewId: string }; result: StoreEntry[] };
  "store.set": { params: { viewId: string; key: string; value: unknown }; result: StoreEntry };
  /** Empties a view's store (the view, its tasks and versions stay). */
  "store.clear": { params: { viewId: string }; result: { cleared: number } };
  /** Runs a task of a view (or joins the identical run in progress) and waits for it, up to 5 minutes. */
  "tasks.run": { params: { viewId: string; taskId: string; input?: unknown }; result: CallReply };
  /** A view's task runs queued or running, and those that ended in the last `withinMinutes` (10 by default). */
  "tasks.active": { params: { viewId: string; withinMinutes?: number }; result: TaskRunInfo[] };
  /** Calls an action another view exposes, on behalf of `callerViewId`. */
  "actions.call": {
    params: { callerViewId: string; viewId: string; actionId: string; input?: unknown };
    result: CallReply;
  };
  /** A view as a file (its data included if asked). */
  "view.export": { params: { viewId: string; withData: boolean }; result: ViewExport };
  /** The presets shipped with Beseem. */
  "catalog.list": { params: Record<string, never>; result: CatalogEntry[] };
  "memory.snapshot": { params: { workspaceId: string }; result: MemorySnapshot };
  /** Consolidates the workspace's memory now (or returns the consolidation already queued). */
  "memory.consolidate": { params: { workspaceId: string; full?: boolean }; result: MemoryConsolidation };
  /** A node's changes since the last consolidation (and that consolidation's own), oldest first. */
  "memory.history": { params: { workspaceId: string; nodeId: string }; result: MemoryHistoryEntry[] };
  /** Hands content to the workspace's memory: summarized and filed in the background. */
  /** Secrets go straight to the server's vault. Omitted: kept; "": removed. */
  "logins.save": {
    params: {
      loginId: string | null;
      label: string;
      domain: string;
      workspaceIds: string[];
      username: string | null;
      password: string | null;
      totp: string | null;
    };
    result: SiteLogin;
  };
  "connectors.call": {
    params: { viewId: string; connectorId: string; actionId: string; input: unknown; idempotencyKey: string | null };
    result: CallReply;
  };
  "connectors.approve": { params: { connectorId: string; hosts: string[]; writes: string[] }; result: Connector };
  "sources.get": { params: { viewId: string; sourceId: string }; result: { data: unknown; syncedAt: string | null; status: string; error: string | null } };
  "sources.sync": { params: { workspaceId: string; sourceId: string }; result: Source };
  "sources.remove": { params: { workspaceId: string; sourceId: string }; result: { removed: boolean } };
  "connectors.watch": { params: { viewId: string; connectorId: string; event: string }; result: { ok: boolean } };
  "connectors.confirm": { params: { confirmationId: string; accept: boolean }; result: { ok: boolean } };
  "connectors.confirmEach": { params: { connectorId: string; actionId: string; on: boolean }; result: Connector };
  "connectors.revoke": { params: { connectorId: string; actionId: string }; result: Connector };
  "connectors.pause": { params: { connectorId: string; paused: boolean }; result: Connector };
  "connectors.remove": { params: { connectorId: string }; result: { removed: boolean } };
  "google.status": { params: Record<string, never>; result: { configured: boolean; products: string[] } };
  /** Connects a mailbox (IMAP and SMTP with an app password); errors are `mail_*` codes. */
  "mail.connect": {
    params: {
      workspaceId: string;
      connectorId: string | null;
      /** The view whose request card asked for it: the mailbox is then allowed for it. */
      viewId?: string | null;
      mailbox: { address: string; password: string; imapHost: string | null; smtpHost: string | null };
    };
    result: Connector;
  };
  /** Watches the clipboard for the app password the user copies (`start` first), then connects with it. */
  "mail.clipboard": {
    params: {
      workspaceId: string;
      connectorId: string | null;
      viewId?: string | null;
      mailbox: { address: string; password: string; imapHost: string | null; smtpHost: string | null };
      start: boolean;
    };
    result: { connector: Connector | null };
  };
  "microsoft.status": { params: Record<string, never>; result: { configured: boolean } };
  /** Microsoft's sign-in page for an Outlook mailbox (Outlook.com, Hotmail, Microsoft 365). */
  "microsoft.connect": { params: { workspaceId: string; connectorId: string | null; viewId?: string | null }; result: { url: string } };
  "google.connect": { params: { workspaceId: string; products: string[]; connectorId: string | null; viewId?: string | null }; result: { url: string } };
  "connectors.repair": { params: { connectorId: string; viewId: string | null }; result: Connector };
  "connectors.journal": { params: { connectorId: string }; result: ConnectorRun[] };
  "logins.decline": { params: { loginId: string }; result: SiteLogin };
  "logins.remove": { params: { loginId: string }; result: { removed: boolean } };
  "memory.ingest": { params: { workspaceId: string; request: IngestRequest }; result: { ingestId: string } };
  /** Opens an https link in the system browser (works in the desktop window too). */
  "system.openExternal": { params: { url: string }; result: { opened: boolean } };
}
export type RpcMethod = keyof RpcMethods;

export type RpcResponse =
  | { id: number; ok: true; result: unknown }
  | { id: number; ok: false; error: { code: string; message: string } };

/** Every frame the server sends over the socket. */
export type ServerFrame = ({ type: "response" } & RpcResponse) | ({ type: "push" } & ServerPush);
