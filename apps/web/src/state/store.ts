import type {
  Account,
  Command,
  CommandResult,
  Connector,
  ConnectorConfirmation,
  ConnectorEvent,
  Source,
  DomainEvent,
  Item,
  ConsolidationActivity,
  ConsolidationState,
  LoginState,
  MemoryEdge,
  MemoryNode,
  Message,
  Run,
  RuntimeProgress,
  RunActivity,
  RunActivityUpdate,
  SiteLogin,
  View,
  ViewVersionInfo,
  Workspace,
} from "@beseem/contracts";
import { useSyncExternalStore } from "react";
import { RpcClient } from "./rpc.ts";

export interface ViewData {
  items: Record<string, Item>;
  versions: ViewVersionInfo[];
  /** HTML of `htmlVersion` (the view's current version once loaded). */
  html: string | null;
  htmlVersion: number;
  /** Latest run of each task, by task id. */
  taskRuns: Record<string, Run>;
}

/** The memory of one workspace, once its page was opened (kept live by events). */
export interface MemoryData {
  nodes: Record<string, MemoryNode>;
  edges: Record<string, MemoryEdge>;
  consolidation: ConsolidationState;
}

export interface State {
  connected: boolean;
  /** No session secret: Beseem must be opened from the app or the terminal link. */
  missingToken: boolean;
  ready: boolean;
  workspaces: Record<string, Workspace>;
  views: Record<string, View>;
  accounts: Record<string, Account>;
  runs: Record<string, Run>;
  viewData: Record<string, ViewData>;
  logins: Record<string, LoginState>;
  /** Logins to websites (records only: their secrets never leave the server). */
  siteLogins: Record<string, SiteLogin>;
  /** Website connectors (their scripts stay on the server). */
  connectors: Record<string, Connector>;
  /** Connector calls waiting for the user's confirmation. */
  confirmations: Record<string, ConnectorConfirmation>;
  /** Workspace sources, by "workspaceId/sourceId" (their data is read apart). */
  sources: Record<string, Source>;
  /** Provider CLIs being downloaded or updated. */
  runtimes: Partial<Record<RuntimeProgress["provider"], RuntimeProgress>>;
  memory: Record<string, MemoryData>;
}

const initial: State = {
  connected: false,
  missingToken: false,
  ready: false,
  workspaces: {},
  views: {},
  accounts: {},
  runs: {},
  viewData: {},
  logins: {},
  siteLogins: {},
  connectors: {},
  confirmations: {},
  sources: {},
  runtimes: {},
  memory: {},
};

/** A server that does not consolidate yet sends none. */
const noConsolidation: ConsolidationState = { current: null, last: null, lastDone: null, deletedChanges: {}, activity: null };

const byId = <T extends { id: string }>(list: T[]) => Object.fromEntries(list.map((x) => [x.id, x]));

export const sourceKey = (workspaceId: string, sourceId: string) => `${workspaceId}/${sourceId}`;

type StoreChangeListener = (viewId: string, key: string) => void;

const TOKEN_KEY = "beseem.token";

/**
 * The server requires the session secret it gave to whoever launched it (desktop
 * window or the link printed in the terminal). It arrives as `?token=`, is kept for
 * this tab, and removed from the address bar.
 */
function sessionToken(): string | null {
  const url = new URL(location.href);
  const fromUrl = url.searchParams.get("token");
  try {
    if (fromUrl) {
      sessionStorage.setItem(TOKEN_KEY, fromUrl);
      url.searchParams.delete("token");
      history.replaceState(null, "", url.pathname + url.search + url.hash);
      return fromUrl;
    }
    return sessionStorage.getItem(TOKEN_KEY);
  } catch {
    return fromUrl;
  }
}

class AppStore {
  private state: State = initial;
  private readonly listeners = new Set<() => void>();
  private readonly storeChangeListeners = new Set<StoreChangeListener>();
  private readonly connectorEventListeners = new Set<(events: ConnectorEvent[]) => void>();
  private readonly sourceListeners = new Set<(source: Source) => void>();
  private readonly runListeners = new Set<(run: Run) => void>();
  /** What running task runs are doing (pushed by the server, outside the event log). */
  private readonly activities = new Map<string, RunActivity>();
  private readonly openViews = new Set<string>();
  readonly rpc: RpcClient;

  constructor() {
    const protocol = location.protocol === "https:" ? "wss:" : "ws:";
    const token = sessionToken();
    this.rpc = new RpcClient(`${protocol}//${location.host}/ws?token=${encodeURIComponent(token ?? "")}`, () => void this.resync());
    if (!token) this.state = { ...this.state, missingToken: true };
    this.rpc.onStatus((connected) => this.set({ connected }));
    this.rpc.onPush((push) => {
      if (push.kind === "event") this.apply(push.envelope.event);
      else if (push.kind === "login") this.set({ logins: { ...this.state.logins, [push.state.loginId]: push.state } });
      else if (push.kind === "activity") this.applyActivity(push.update);
      else if (push.kind === "consolidation_activity") this.applyConsolidationActivity(push.activity);
      else this.set({ runtimes: { ...this.state.runtimes, [push.progress.provider]: push.progress } });
    });
    this.rpc.connect();
  }

  getState = (): State => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  /** A source got new data (for open canvases). */
  onSourceChange(listener: (source: Source) => void): () => void {
    this.sourceListeners.add(listener);
    return () => this.sourceListeners.delete(listener);
  }

  /** A running task run's activity, if the server reported one. */
  runActivity(runId: string): RunActivity | null {
    return this.activities.get(runId) ?? null;
  }

  private applyActivity(update: RunActivityUpdate): void {
    const run = this.state.runs[update.runId];
    if (run && !(run.status === "queued" || run.status === "running")) return;
    this.activities.set(update.runId, update.activity);
    if (run) this.runListeners.forEach((l) => l(run));
  }

  /** What a running consolidation is doing (only for the one the page shows as current). */
  private applyConsolidationActivity(activity: ConsolidationActivity): void {
    this.patchMemory(activity.workspaceId, (d) =>
      d.consolidation.current?.id === activity.consolidationId ? { ...d, consolidation: { ...d.consolidation, activity } } : d,
    );
  }

  /** A run was queued, started or ended, or its activity changed (for open canvases). */
  onRunChange(listener: (run: Run) => void): () => void {
    this.runListeners.add(listener);
    return () => this.runListeners.delete(listener);
  }

  /** New items a connector reported (for open canvases). */
  onConnectorEvents(listener: (events: ConnectorEvent[]) => void): () => void {
    this.connectorEventListeners.add(listener);
    return () => this.connectorEventListeners.delete(listener);
  }

  onStoreChange(listener: StoreChangeListener): () => void {
    this.storeChangeListeners.add(listener);
    return () => this.storeChangeListeners.delete(listener);
  }

  private set(patch: Partial<State>): void {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach((l) => l());
  }

  private async resync(): Promise<void> {
    const snapshot = await this.rpc.call("shell.snapshot", {});
    const runs = { ...this.state.runs, ...byId(snapshot.activeRuns) };
    this.set({
      ready: true,
      workspaces: byId(snapshot.workspaces),
      views: byId(snapshot.views),
      accounts: byId(snapshot.accounts),
      siteLogins: byId(snapshot.logins),
      connectors: byId(snapshot.connectors),
      confirmations: byId(snapshot.pendingConfirmations),
      sources: Object.fromEntries(snapshot.sources.map((x) => [sourceKey(x.workspaceId, x.id), x])),
      runs,
    });
    await this.rpc.call("events.subscribe", { afterSequence: snapshot.sequence });
    for (const viewId of this.openViews) void this.loadView(viewId);
    for (const workspaceId of Object.keys(this.state.memory)) void this.loadMemory(workspaceId);
  }

  /** Loads a view's timeline, versions and canvas; keeps it live while open. */
  async loadView(viewId: string): Promise<void> {
    this.openViews.add(viewId);
    const snap = await this.rpc.call("view.snapshot", { viewId });
    this.set({
      views: { ...this.state.views, [viewId]: snap.view },
      runs: { ...this.state.runs, ...byId(snap.runs) },
      viewData: {
        ...this.state.viewData,
        [viewId]: {
          items: byId(snap.items),
          versions: snap.versions,
          html: snap.currentHtml,
          htmlVersion: snap.view.currentVersion,
          taskRuns: Object.fromEntries(snap.taskRuns.map((r) => [r.taskId ?? "", r])),
        },
      },
    });
  }

  /** Loads a workspace's memory; events keep it live afterwards. */
  async loadMemory(workspaceId: string): Promise<void> {
    const snap = await this.rpc.call("memory.snapshot", { workspaceId });
    this.set({
      memory: { ...this.state.memory, [workspaceId]: { nodes: byId(snap.nodes), edges: byId(snap.edges), consolidation: snap.consolidation ? { ...snap.consolidation, activity: snap.consolidation.activity ?? null } : noConsolidation } },
    });
  }

  private patchMemory(workspaceId: string, patch: (data: MemoryData) => MemoryData): void {
    const data = this.state.memory[workspaceId];
    if (data) this.set({ memory: { ...this.state.memory, [workspaceId]: patch(data) } });
  }

  closeView(viewId: string): void {
    this.openViews.delete(viewId);
  }

  private async refreshHtml(view: View): Promise<void> {
    if (view.currentVersion === 0) return;
    const version = await this.rpc.call("view.version", { viewId: view.id, version: view.currentVersion });
    const data = this.state.viewData[view.id];
    if (!data || this.state.views[view.id]?.currentVersion !== version.version) return;
    this.set({
      viewData: { ...this.state.viewData, [view.id]: { ...data, html: version.html, htmlVersion: version.version } },
    });
  }

  private apply(event: DomainEvent): void {
    const s = this.state;
    switch (event.type) {
      case "workspace.upserted":
        this.set({ workspaces: { ...s.workspaces, [event.workspace.id]: event.workspace } });
        return;
      case "account.upserted":
        this.set({ accounts: { ...s.accounts, [event.account.id]: event.account } });
        return;
      case "account.removed": {
        const { [event.accountId]: _removed, ...accounts } = s.accounts;
        this.set({ accounts });
        return;
      }
      case "view.upserted": {
        this.set({ views: { ...s.views, [event.view.id]: event.view } });
        const data = s.viewData[event.view.id];
        if (data && event.view.currentVersion !== data.htmlVersion) void this.refreshHtml(event.view);
        return;
      }
      case "view.version.added": {
        const data = s.viewData[event.version.viewId];
        if (!data || data.versions.some((v) => v.version === event.version.version)) return;
        this.set({
          viewData: {
            ...s.viewData,
            [event.version.viewId]: { ...data, versions: [...data.versions, event.version] },
          },
        });
        return;
      }
      case "run.upserted": {
        if (event.run.status !== "queued" && event.run.status !== "running") this.activities.delete(event.run.id);
        const runs = { ...s.runs, [event.run.id]: event.run };
        const data = s.viewData[event.run.viewId];
        if (event.run.kind === "task" && event.run.taskId && data) {
          const taskRuns = { ...data.taskRuns, [event.run.taskId]: event.run };
          this.set({ runs, viewData: { ...s.viewData, [event.run.viewId]: { ...data, taskRuns } } });
        } else {
          this.set({ runs });
        }
        this.runListeners.forEach((l) => l(event.run));
        return;
      }
      case "item.upserted": {
        const data = s.viewData[event.item.viewId];
        if (!data) return;
        this.set({
          viewData: {
            ...s.viewData,
            [event.item.viewId]: { ...data, items: { ...data.items, [event.item.id]: event.item } },
          },
        });
        return;
      }
      case "view.store.changed":
        this.storeChangeListeners.forEach((l) => l(event.viewId, event.key));
        return;
      case "memory.node.upserted":
        this.patchMemory(event.node.workspaceId, (d) => {
          // A deleted node of the tree is kept on the server for its consolidation, not
          // shown; its changes still wait for the consolidation.
          const { [event.node.id]: _was, ...deletedChanges } = d.consolidation.deletedChanges;
          if (event.node.deletedAt) {
            const { [event.node.id]: _gone, ...nodes } = d.nodes;
            return { ...d, nodes, consolidation: { ...d.consolidation, deletedChanges: { ...deletedChanges, [event.node.id]: event.node.changes } } };
          }
          return { ...d, nodes: { ...d.nodes, [event.node.id]: event.node }, consolidation: { ...d.consolidation, deletedChanges } };
        });
        return;
      case "memory.cleared":
        this.patchMemory(event.workspaceId, (d) => {
          const nodes = Object.fromEntries(Object.entries(d.nodes).filter(([, n]) => !event.kinds.includes(n.kind)));
          const edges = Object.fromEntries(Object.entries(d.edges).filter(([, e]) => nodes[e.from] && nodes[e.to]));
          const deletedChanges = event.kinds.includes("topic") ? {} : d.consolidation.deletedChanges;
          return { nodes, edges, consolidation: { ...d.consolidation, deletedChanges } };
        });
        return;
      case "memory.node.removed":
        this.patchMemory(event.workspaceId, (d) => {
          const { [event.nodeId]: _gone, ...nodes } = d.nodes;
          const { [event.nodeId]: _waiting, ...deletedChanges } = d.consolidation.deletedChanges;
          return { ...d, nodes, consolidation: { ...d.consolidation, deletedChanges } };
        });
        return;
      case "memory.consolidation.upserted": {
        const c = event.consolidation;
        this.patchMemory(c.workspaceId, (d) => {
          const active = c.status === "queued" || c.status === "running";
          const current = active ? c : d.consolidation.current?.id === c.id ? null : d.consolidation.current;
          const last = active ? d.consolidation.last : c;
          const lastDone = c.status === "done" ? c : d.consolidation.lastDone;
          const activity = current && d.consolidation.activity?.consolidationId === current.id ? d.consolidation.activity : null;
          return { ...d, consolidation: { ...d.consolidation, current, last, lastDone, activity } };
        });
        return;
      }
      case "memory.edge.upserted":
        this.patchMemory(event.edge.workspaceId, (d) => ({ ...d, edges: { ...d.edges, [event.edge.id]: event.edge } }));
        return;
      case "connector.upserted":
        this.set({ connectors: { ...s.connectors, [event.connector.id]: event.connector } });
        return;
      case "connector.removed": {
        const { [event.connectorId]: _gone, ...connectors } = s.connectors;
        this.set({ connectors });
        return;
      }
      case "connector.run.recorded":
        return;
      case "source.upserted": {
        const key = sourceKey(event.source.workspaceId, event.source.id);
        const before = s.sources[key];
        this.set({ sources: { ...s.sources, [key]: event.source } });
        if (event.source.syncedAt && event.source.syncedAt !== before?.syncedAt) this.sourceListeners.forEach((l) => l(event.source));
        return;
      }
      case "source.removed": {
        const { [sourceKey(event.workspaceId, event.sourceId)]: _gone, ...sources } = s.sources;
        this.set({ sources });
        return;
      }
      case "connector.events.detected":
        if (event.events.length > 0) this.connectorEventListeners.forEach((l) => l(event.events));
        return;
      case "connector.confirmation.upserted": {
        const { [event.confirmation.id]: _gone, ...rest } = s.confirmations;
        this.set({ confirmations: event.confirmation.status === "pending" ? { ...rest, [event.confirmation.id]: event.confirmation } : rest });
        return;
      }
      case "login.upserted":
        this.set({ siteLogins: { ...s.siteLogins, [event.login.id]: event.login } });
        return;
      case "login.removed": {
        const { [event.loginId]: _gone, ...siteLogins } = s.siteLogins;
        this.set({ siteLogins });
        return;
      }
      case "memory.edge.removed":
        this.patchMemory(event.workspaceId, (d) => {
          const { [event.edgeId]: _gone, ...edges } = d.edges;
          return { ...d, edges };
        });
        return;
    }
  }

  async dispatch(command: Command): Promise<CommandResult> {
    return this.rpc.call("dispatch", { command });
  }
}

export const store = new AppStore();

export function useStore<T>(selector: (state: State) => T): T {
  return useSyncExternalStore(store.subscribe, () => selector(store.getState()));
}

export const newId = (prefix: string) => `${prefix}_${crypto.randomUUID()}`;

/** A command refused by the server; its message is translated where it is shown. */
export class RejectedError extends Error {
  constructor(readonly reason: Message) {
    super(reason.key);
  }
}

/** Dispatches a command and throws a RejectedError when it is refused. */
export async function run(command: Command): Promise<void> {
  const result = await store.dispatch(command);
  if (!result.ok) throw new RejectedError(result.message ?? { key: "rejection.unknown", params: {} });
}
