import type {
  Command,
  CommandOf,
  DomainEvent,
  Item,
  ModelSelection,
  Run,
  View,
  Workspace,
} from "@beseem/contracts";
import type { Commit, EffectRequest } from "./EventSink.ts";
import type { ProjectionStore } from "./ProjectionStore.ts";

export class CommandRejection extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

/** Out-of-band signals the orchestrator acts on after commit (no state of their own). */
export type Signal = { type: "interrupt-run"; runId: string };

export interface Decision extends Commit {
  signals?: Signal[];
}

export interface DecideContext {
  now: string;
}

const reject = (code: string, message: string): never => {
  throw new CommandRejection(code, message);
};

export const runLane = (viewId: string) => `view:${viewId}`;

export function titleFromNeed(need: string): string {
  const firstLine = need.split(/\r?\n/)[0]!.trim();
  return firstLine.length <= 60 ? firstLine : `${firstLine.slice(0, 57).trimEnd()}…`;
}

function requireWorkspace(store: ProjectionStore, id: string): Workspace {
  const ws = store.getWorkspace(id) ?? reject("workspace_not_found", "Workspace introuvable.");
  if (ws.archivedAt) reject("workspace_archived", "Ce workspace est archivé.");
  return ws;
}

function requireView(store: ProjectionStore, id: string): View {
  const view = store.getView(id) ?? reject("view_not_found", "Vue introuvable.");
  if (view.archivedAt) reject("view_archived", "Cette vue est archivée.");
  return view;
}

/** Picks the model for a run: explicit > view > workspace default > first attributed account. */
function resolveModel(
  store: ProjectionStore,
  ws: Workspace,
  explicit: ModelSelection | null | undefined,
  viewModel: ModelSelection | null,
): ModelSelection {
  // A remembered choice (the view's model) that is no longer usable falls back to the
  // workspace default; only an explicit choice is refused.
  const usable = (m: ModelSelection | null | undefined): m is ModelSelection =>
    !!m && ws.accountIds.includes(m.accountId) && !!store.getAccount(m.accountId);
  const candidate =
    explicit ??
    (usable(viewModel) ? viewModel : null) ??
    (usable(ws.defaultModel) ? ws.defaultModel : null) ??
    (ws.accountIds[0] ? { accountId: ws.accountIds[0], model: "" } : null);
  if (!candidate) {
    return reject(
      "no_account",
      "Aucun compte IA n'est attribué à ce workspace. Connectez Claude ou ChatGPT dans les réglages.",
    );
  }
  if (!ws.accountIds.includes(candidate.accountId)) {
    reject("account_not_in_workspace", "Ce compte IA n'est pas attribué à ce workspace.");
  }
  if (!store.getAccount(candidate.accountId)) reject("account_not_found", "Compte IA introuvable.");
  return candidate;
}

function queueRun(
  view: View,
  runId: string,
  prompt: string,
  model: ModelSelection,
  ctx: DecideContext,
): { events: DomainEvent[]; effects: EffectRequest[] } {
  const run: Run = {
    id: runId,
    viewId: view.id,
    workspaceId: view.workspaceId,
    kind: "user",
    parentRunId: null,
    status: "queued",
    prompt,
    modelSelection: model,
    error: null,
    createdAt: ctx.now,
    startedAt: null,
    completedAt: null,
  };
  const item: Item = {
    id: `${runId}:prompt`,
    viewId: view.id,
    runId,
    kind: "user_message",
    text: prompt,
    toolName: null,
    toolStatus: null,
    version: null,
    streaming: false,
    createdAt: ctx.now,
    updatedAt: ctx.now,
  };
  return {
    events: [
      { type: "run.upserted", run },
      { type: "item.upserted", item },
    ],
    effects: [
      {
        lane: runLane(view.id),
        kind: "run.start",
        payload: { runId },
        dedupeKey: `run.start:${runId}`,
      },
    ],
  };
}

type Handler<T extends Command["type"]> = (
  store: ProjectionStore,
  command: CommandOf<T>,
  ctx: DecideContext,
) => Decision;

const handlers: { [T in Command["type"]]: Handler<T> } = {
  "workspace.create": (store, c, ctx) => {
    if (store.getWorkspace(c.workspaceId)) reject("already_exists", "Ce workspace existe déjà.");
    // New workspaces get every existing account; the user can narrow it in the settings.
    const accounts = store.listAccounts();
    const ready = accounts.find((a) => a.status === "ready") ?? accounts[0];
    const workspace: Workspace = {
      id: c.workspaceId,
      name: c.name,
      accountIds: accounts.map((a) => a.id),
      defaultModel: ready ? { accountId: ready.id, model: "" } : null,
      createdAt: ctx.now,
      updatedAt: ctx.now,
      archivedAt: null,
    };
    return { events: [{ type: "workspace.upserted", workspace }] };
  },

  "workspace.rename": (store, c, ctx) => {
    const ws = requireWorkspace(store, c.workspaceId);
    return {
      events: [{ type: "workspace.upserted", workspace: { ...ws, name: c.name, updatedAt: ctx.now } }],
    };
  },

  "workspace.archive": (store, c, ctx) => {
    const ws = requireWorkspace(store, c.workspaceId);
    return {
      events: [
        { type: "workspace.upserted", workspace: { ...ws, archivedAt: ctx.now, updatedAt: ctx.now } },
      ],
    };
  },

  "workspace.setAccounts": (store, c, ctx) => {
    const ws = requireWorkspace(store, c.workspaceId);
    const ids = [...new Set(c.accountIds)];
    for (const id of ids) if (!store.getAccount(id)) reject("account_not_found", "Compte IA introuvable.");
    if (c.defaultModel && !ids.includes(c.defaultModel.accountId)) {
      reject("account_not_in_workspace", "Le modèle par défaut doit utiliser un compte attribué.");
    }
    const defaultModel =
      c.defaultModel ?? (ids[0] ? { accountId: ids[0], model: "" } : null);
    return {
      events: [
        {
          type: "workspace.upserted",
          workspace: { ...ws, accountIds: ids, defaultModel, updatedAt: ctx.now },
        },
      ],
    };
  },

  "view.create": (store, c, ctx) => {
    const ws = requireWorkspace(store, c.workspaceId);
    if (store.getView(c.viewId)) reject("already_exists", "Cette vue existe déjà.");
    if (store.getRun(c.runId)) reject("already_exists", "Cette exécution existe déjà.");
    const model = resolveModel(store, ws, c.modelSelection, null);
    const view: View = {
      id: c.viewId,
      workspaceId: ws.id,
      title: titleFromNeed(c.need),
      need: c.need,
      currentVersion: 0,
      latestVersion: 0,
      layout: { promptDock: "bottom" },
      modelSelection: model,
      status: "queued",
      providerSessions: {},
      createdAt: ctx.now,
      updatedAt: ctx.now,
      archivedAt: null,
    };
    const queued = queueRun(view, c.runId, c.need, model, ctx);
    return {
      events: [{ type: "view.upserted", view }, ...queued.events],
      effects: queued.effects,
    };
  },

  "view.rename": (store, c, ctx) => {
    const view = requireView(store, c.viewId);
    return { events: [{ type: "view.upserted", view: { ...view, title: c.title, updatedAt: ctx.now } }] };
  },

  "view.archive": (store, c, ctx) => {
    const view = requireView(store, c.viewId);
    const signals: Signal[] = store
      .listActiveRuns()
      .filter((r) => r.viewId === view.id)
      .map((r) => ({ type: "interrupt-run", runId: r.id }));
    return {
      events: [
        { type: "view.upserted", view: { ...view, archivedAt: ctx.now, updatedAt: ctx.now } },
      ],
      signals,
    };
  },

  "view.setModel": (store, c, ctx) => {
    const view = requireView(store, c.viewId);
    const ws = requireWorkspace(store, view.workspaceId);
    const model = resolveModel(store, ws, c.modelSelection, null);
    return {
      events: [
        { type: "view.upserted", view: { ...view, modelSelection: model, updatedAt: ctx.now } },
      ],
    };
  },

  "view.sendMessage": (store, c, ctx) => {
    const view = requireView(store, c.viewId);
    const ws = requireWorkspace(store, view.workspaceId);
    if (store.getRun(c.runId)) reject("already_exists", "Cette exécution existe déjà.");
    const model = resolveModel(store, ws, c.modelSelection, view.modelSelection);
    const queued = queueRun(view, c.runId, c.text, model, ctx);
    const nextView: View = {
      ...view,
      modelSelection: model,
      status: view.status === "running" ? "running" : "queued",
      updatedAt: ctx.now,
    };
    return {
      events: [{ type: "view.upserted", view: nextView }, ...queued.events],
      effects: queued.effects,
    };
  },

  "view.restoreVersion": (store, c, ctx) => {
    const view = requireView(store, c.viewId);
    const source =
      store.getVersion(view.id, c.version) ?? reject("version_not_found", "Version introuvable.");
    if (c.version === view.currentVersion) reject("already_current", "C'est déjà la version affichée.");
    const version = view.latestVersion + 1;
    const restored = {
      viewId: view.id,
      version,
      html: source.html,
      summary: `Retour à la version ${c.version}`,
      author: "user" as const,
      runId: null,
      createdAt: ctx.now,
    };
    const { html: _html, ...info } = restored;
    const item: Item = {
      id: `${c.commandId}:restore`,
      viewId: view.id,
      runId: "",
      kind: "view_change",
      text: restored.summary,
      toolName: null,
      toolStatus: null,
      version,
      streaming: false,
      createdAt: ctx.now,
      updatedAt: ctx.now,
    };
    return {
      writes: () => store.insertVersionBody(restored),
      events: [
        { type: "view.version.added", version: info },
        {
          type: "view.upserted",
          view: { ...view, currentVersion: version, latestVersion: version, updatedAt: ctx.now },
        },
        { type: "item.upserted", item },
      ],
    };
  },

  "run.interrupt": (store, c, ctx) => {
    const run = store.getRun(c.runId) ?? reject("run_not_found", "Exécution introuvable.");
    if (run.status === "queued") {
      const cancelled: Run = { ...run, status: "cancelled", completedAt: ctx.now };
      const view = store.getView(run.viewId);
      const stillQueued = store
        .listActiveRuns()
        .some((r) => r.viewId === run.viewId && r.id !== run.id);
      const events: DomainEvent[] = [{ type: "run.upserted", run: cancelled }];
      if (view && !stillQueued) {
        events.push({ type: "view.upserted", view: { ...view, status: "idle", updatedAt: ctx.now } });
      }
      return { events };
    }
    if (run.status === "running") {
      return { events: [], signals: [{ type: "interrupt-run", runId: run.id }] };
    }
    return reject("run_finished", "Cette exécution est déjà terminée.");
  },
};

export function decide(store: ProjectionStore, command: Command, ctx: DecideContext): Decision {
  const handler = handlers[command.type] as Handler<typeof command.type>;
  return handler(store, command as never, ctx);
}

/** Lock key: commands touching one view are serialized with that view's runs. */
export function lockKeyFor(store: ProjectionStore, command: Command): string {
  switch (command.type) {
    case "workspace.create":
    case "workspace.rename":
    case "workspace.archive":
    case "workspace.setAccounts":
      return `workspace:${command.workspaceId}`;
    case "run.interrupt": {
      const run = store.getRun(command.runId);
      return run ? runLane(run.viewId) : `run:${command.runId}`;
    }
    default:
      return runLane(command.viewId);
  }
}
