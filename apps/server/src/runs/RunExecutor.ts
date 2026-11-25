import type { DomainEvent, Item, ProviderKind, Run, RunStatus, View } from "@beseem/contracts";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import type { McpGateway } from "../mcp/McpGateway.ts";
import { runLane } from "../orchestrator/decide.ts";
import type { EffectHandler, EffectRow } from "../orchestrator/EffectWorker.ts";
import type { Orchestrator } from "../orchestrator/Orchestrator.ts";
import type { AccountService } from "../providers/AccountService.ts";
import type { ProviderAdapter, ProviderEvent } from "../providers/types.ts";
import { buildSystemPrompt } from "../views/systemPrompt.ts";
import { createViewToolkit } from "../views/ViewToolkit.ts";

const TEXT_FLUSH_MS = 120;

const TOOL_LABELS: Record<string, string> = {
  view_read: "Lecture de la vue",
  view_write: "Construction de la vue",
  view_edit: "Modification de la vue",
  view_set_title: "Choix du titre",
  view_set_layout: "Placement de la boîte de demande",
  store_list: "Lecture des données",
  store_set: "Enregistrement des données",
};

export interface RunExecutorOptions {
  dataDir: string;
  /** Public base URL of this server, for the MCP endpoint. */
  baseUrl: () => string;
}

/**
 * Runs one AI turn (outbox effect `run.start`). Turns on the same view run one at a
 * time (outbox lane per view), so messages sent while a turn runs are queued.
 */
export class RunExecutor implements EffectHandler {
  private readonly controllers = new Map<string, { controller: AbortController; interrupted: boolean }>();

  constructor(
    private readonly orchestrator: Orchestrator,
    private readonly accounts: AccountService,
    private readonly adapters: Record<ProviderKind, ProviderAdapter>,
    private readonly gateway: McpGateway,
    private readonly options: RunExecutorOptions,
  ) {}

  private get store() {
    return this.orchestrator.store;
  }

  interrupt(runId: string): void {
    const entry = this.controllers.get(runId);
    if (!entry) return;
    entry.interrupted = true;
    entry.controller.abort();
  }

  async recover(effect: EffectRow): Promise<"requeue" | "settled"> {
    const runId = String(effect.payload.runId);
    const run = this.store.getRun(runId);
    if (run && (run.status === "running" || run.status === "queued")) {
      await this.finish(run.id, "interrupted", "Interrompu par le redémarrage de Beseem.");
    }
    return "settled";
  }

  async run(effect: EffectRow, signal: AbortSignal): Promise<void> {
    const runId = String(effect.payload.runId);
    const run = this.store.getRun(runId);
    if (!run || run.status !== "queued") return; // cancelled before it started

    const view = this.store.getView(run.viewId);
    const workspace = view ? this.store.getWorkspace(view.workspaceId) : undefined;
    const account = this.store.getAccount(run.modelSelection.accountId);
    if (!view || view.archivedAt || !workspace) {
      await this.finish(runId, "cancelled", null);
      return;
    }
    if (!account) {
      await this.finish(runId, "failed", "Le compte IA de cette vue n'existe plus.");
      return;
    }

    const entry = { controller: new AbortController(), interrupted: false };
    this.controllers.set(runId, entry);
    const onShutdown = () => entry.controller.abort();
    signal.addEventListener("abort", onShutdown, { once: true });

    const isFirstRun = view.currentVersion === 0;
    await this.markRunning(runId);

    const tools = createViewToolkit(this.orchestrator, runId);
    const token = this.gateway.issue(tools);
    const workingDirectory = join(this.options.dataDir, "views", view.id);
    mkdirSync(workingDirectory, { recursive: true });

    const texts = new Map<string, { text: string; done: boolean }>();
    let flushTimer: NodeJS.Timeout | null = null;
    const flushTexts = async () => {
      if (flushTimer) clearTimeout(flushTimer);
      flushTimer = null;
      if (texts.size === 0) return;
      const batch = [...texts.entries()];
      texts.clear();
      await this.writeRunItems(runId, () =>
        batch.map(([key, t]) => this.textItem(run, key, t.text, !t.done)),
      );
    };
    const scheduleFlush = () => {
      flushTimer ??= setTimeout(() => void flushTexts(), TEXT_FLUSH_MS);
    };

    let outcome: { status: RunStatus; error: string | null } = { status: "completed", error: null };
    const resumeSessionId = view.providerSessions[account.id] ?? null;
    try {
      const exe = await this.accounts.executable(account.provider);
      const attempt = async (resume: string | null): Promise<{ failed: string | null; producedOutput: boolean }> => {
        let producedOutput = false;
        let failed: string | null = null;
        let completed = false;
        const events = this.adapters[account.provider].runTurn({
          account,
          executablePath: exe?.path ?? null,
          model: run.modelSelection.model,
          systemPrompt: buildSystemPrompt({ view, workspace, isFirstRun }),
          prompt: run.prompt,
          resumeSessionId: resume,
          tools,
          mcp: { url: `${this.options.baseUrl()}/mcp`, token },
          workingDirectory,
          env: this.accounts.env(account),
          signal: entry.controller.signal,
        });
        for await (const event of events) {
          if (entry.controller.signal.aborted) break;
          await this.handleEvent(run, event, texts, scheduleFlush, flushTexts);
          if (event.type === "text" || event.type === "tool") producedOutput = true;
          if (event.type === "failed") failed = event.message;
          if (event.type === "completed") completed = true;
        }
        if (!failed && !completed && !entry.controller.signal.aborted) {
          failed = "Le fournisseur s'est arrêté sans terminer.";
        }
        return { failed, producedOutput };
      };

      let result = await attempt(resumeSessionId);
      // A lost provider conversation must not block the view: start a fresh one.
      if (result.failed && resumeSessionId && !result.producedOutput && !entry.controller.signal.aborted) {
        await this.forgetSession(view.id, account.id);
        result = await attempt(null);
      }
      if (entry.controller.signal.aborted) {
        outcome = entry.interrupted
          ? { status: "interrupted", error: null }
          : { status: "interrupted", error: "Interrompu par l'arrêt de Beseem." };
      } else if (result.failed) {
        outcome = { status: "failed", error: result.failed };
      }
    } catch (error) {
      outcome = entry.controller.signal.aborted
        ? { status: "interrupted", error: entry.interrupted ? null : "Interrompu par l'arrêt de Beseem." }
        : { status: "failed", error: error instanceof Error ? error.message : String(error) };
    } finally {
      await flushTexts().catch(() => undefined);
      this.gateway.revoke(token);
      signal.removeEventListener("abort", onShutdown);
      this.controllers.delete(runId);
      await this.finish(runId, outcome.status, outcome.error);
    }
  }

  private textItem(run: Run, key: string, text: string, streaming: boolean): Item {
    const id = `${run.id}:text:${key}`;
    const now = new Date().toISOString();
    const existing = this.store.getItem(id);
    return {
      id,
      viewId: run.viewId,
      runId: run.id,
      kind: "assistant_message",
      text,
      toolName: null,
      toolStatus: null,
      version: null,
      streaming,
      createdAt: existing?.createdAt ?? now,
      updatedAt: now,
    };
  }

  private async handleEvent(
    run: Run,
    event: ProviderEvent,
    texts: Map<string, { text: string; done: boolean }>,
    scheduleFlush: () => void,
    flushTexts: () => Promise<void>,
  ): Promise<void> {
    switch (event.type) {
      case "session":
        await this.rememberSession(run, event.sessionId);
        return;
      case "text":
        texts.set(event.key, { text: event.text, done: event.done });
        if (event.done) await flushTexts();
        else scheduleFlush();
        return;
      case "tool": {
        await flushTexts();
        const id = `${run.id}:tool:${event.key}`;
        await this.writeRunItems(run.id, () => {
          const now = new Date().toISOString();
          const existing = this.store.getItem(id);
          return [
            {
              id,
              viewId: run.viewId,
              runId: run.id,
              kind: "tool_call",
              text: TOOL_LABELS[event.name] ?? event.name,
              toolName: event.name,
              toolStatus: event.status,
              version: null,
              streaming: event.status === "running",
              createdAt: existing?.createdAt ?? now,
              updatedAt: now,
            },
          ];
        });
        return;
      }
      default:
        return;
    }
  }

  /** Writes timeline items only while the run is still running (late events are dropped). */
  private writeRunItems(runId: string, build: () => Item[]): Promise<void> {
    const run = this.store.getRun(runId);
    if (!run) return Promise.resolve();
    return this.orchestrator.write(runLane(run.viewId), () => {
      const current = this.store.getRun(runId);
      if (!current || current.status !== "running") return null;
      return { events: build().map((item) => ({ type: "item.upserted" as const, item })) };
    });
  }

  private rememberSession(run: Run, sessionId: string): Promise<void> {
    return this.orchestrator.write(runLane(run.viewId), () => {
      const view = this.store.getView(run.viewId);
      const accountId = run.modelSelection.accountId;
      if (!view || view.providerSessions[accountId] === sessionId) return null;
      return {
        events: [
          {
            type: "view.upserted",
            view: { ...view, providerSessions: { ...view.providerSessions, [accountId]: sessionId } },
          },
        ],
      };
    });
  }

  private forgetSession(viewId: string, accountId: string): Promise<void> {
    return this.orchestrator.write(runLane(viewId), () => {
      const view = this.store.getView(viewId);
      if (!view || !view.providerSessions[accountId]) return null;
      const { [accountId]: _dropped, ...rest } = view.providerSessions;
      return { events: [{ type: "view.upserted", view: { ...view, providerSessions: rest } }] };
    });
  }

  private markRunning(runId: string): Promise<void> {
    const run = this.store.getRun(runId)!;
    return this.orchestrator.write(runLane(run.viewId), () => {
      const current = this.store.getRun(runId);
      const view = this.store.getView(run.viewId);
      if (!current || current.status !== "queued" || !view) return null;
      const now = new Date().toISOString();
      return {
        events: [
          { type: "run.upserted", run: { ...current, status: "running", startedAt: now } },
          { type: "view.upserted", view: { ...view, status: "running", updatedAt: now } },
        ],
      };
    });
  }

  /** Settles a run and its view; closes any item still marked as streaming. */
  private finish(runId: string, status: RunStatus, error: string | null): Promise<void> {
    const run = this.store.getRun(runId);
    if (!run) return Promise.resolve();
    return this.orchestrator.write(runLane(run.viewId), () => {
      const current = this.store.getRun(runId);
      if (!current || ["completed", "failed", "interrupted", "cancelled"].includes(current.status)) {
        return null;
      }
      const now = new Date().toISOString();
      const events: DomainEvent[] = [
        { type: "run.upserted", run: { ...current, status, error, completedAt: now } },
      ];
      for (const item of this.store.listItems(run.viewId, 200)) {
        if (item.runId === runId && item.streaming) {
          events.push({
            type: "item.upserted",
            item: {
              ...item,
              streaming: false,
              toolStatus: item.toolStatus === "running" ? "failed" : item.toolStatus,
              updatedAt: now,
            },
          });
        }
      }
      if (status === "failed" && error) {
        events.push({
          type: "item.upserted",
          item: {
            id: `${runId}:error`,
            viewId: run.viewId,
            runId,
            kind: "error",
            text: error,
            toolName: null,
            toolStatus: null,
            version: null,
            streaming: false,
            createdAt: now,
            updatedAt: now,
          },
        });
      }
      const view = this.store.getView(run.viewId);
      if (view) {
        const othersQueued = this.store
          .listActiveRuns()
          .some((r) => r.viewId === view.id && r.id !== runId);
        const viewStatus: View["status"] = othersQueued ? "queued" : status === "failed" ? "error" : "idle";
        events.push({ type: "view.upserted", view: { ...view, status: viewStatus, updatedAt: now } });
      }
      return { events };
    });
  }
}
