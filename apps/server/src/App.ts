import type { ProviderKind } from "@beseem/contracts";
import { join } from "node:path";
import { McpGateway } from "./mcp/McpGateway.ts";
import { EffectWorker } from "./orchestrator/EffectWorker.ts";
import { EventSink } from "./orchestrator/EventSink.ts";
import { Orchestrator } from "./orchestrator/Orchestrator.ts";
import { ProjectionStore } from "./orchestrator/ProjectionStore.ts";
import { Database } from "./persistence/Database.ts";
import { AccountService } from "./providers/AccountService.ts";
import { ClaudeAdapter } from "./providers/claude/ClaudeAdapter.ts";
import { CodexAdapter } from "./providers/codex/CodexAdapter.ts";
import { FakeAdapter } from "./providers/fake/FakeAdapter.ts";
import type { ProviderAdapter } from "./providers/types.ts";
import { RunExecutor } from "./runs/RunExecutor.ts";

export interface AppOptions {
  dataDir: string;
  /** In-memory database (tests). */
  inMemory?: boolean;
  /** Simulated AI provider instead of Claude/Codex. */
  fakeProviders?: boolean;
  adapters?: Partial<Record<ProviderKind, ProviderAdapter>>;
  baseUrl?: () => string;
  workerPollMs?: number;
}

/** Wires the orchestrator, the outbox worker, providers and accounts together. */
export class App {
  readonly db: Database;
  readonly store: ProjectionStore;
  readonly sink: EventSink;
  readonly orchestrator: Orchestrator;
  readonly gateway = new McpGateway();
  readonly accounts: AccountService;
  readonly executor: RunExecutor;
  readonly worker: EffectWorker;
  private baseUrl: () => string;
  private maintenance: NodeJS.Timeout | null = null;

  constructor(readonly options: AppOptions) {
    this.db = new Database(options.inMemory ? ":memory:" : join(options.dataDir, "beseem.sqlite"));
    this.store = new ProjectionStore(this.db);
    this.sink = new EventSink(this.db, this.store);
    this.orchestrator = new Orchestrator(this.db, this.store, this.sink);
    this.baseUrl = options.baseUrl ?? (() => "http://127.0.0.1:0");

    const adapters: Record<ProviderKind, ProviderAdapter> = options.fakeProviders
      ? { claude: new FakeAdapter("claude"), codex: new FakeAdapter("codex") }
      : { claude: new ClaudeAdapter(), codex: new CodexAdapter() };
    Object.assign(adapters, options.adapters ?? {});

    this.accounts = new AccountService(this.orchestrator, {
      dataDir: options.dataDir,
      adapters,
      fake: options.fakeProviders ?? false,
    });
    this.executor = new RunExecutor(this.orchestrator, this.accounts, adapters, this.gateway, {
      dataDir: options.dataDir,
      baseUrl: () => this.baseUrl(),
    });
    this.worker = new EffectWorker(
      this.db,
      this.sink,
      { "run.start": this.executor },
      { pollMs: options.workerPollMs ?? 1000 },
    );
    this.orchestrator.onSignal((signal) => {
      if (signal.type === "interrupt-run") this.executor.interrupt(signal.runId);
    });
  }

  setBaseUrl(fn: () => string): void {
    this.baseUrl = fn;
  }

  async start(): Promise<void> {
    await this.worker.recover();
    await this.executor.reconcile((key) => this.worker.statusOf(key));
    this.worker.start();
    let ticks = 0;
    this.maintenance = setInterval(() => {
      // Runs that nothing will ever move again (e.g. a failed settle) are settled.
      void this.executor.reconcile((key) => this.worker.statusOf(key)).catch(() => undefined);
      // The event log is a replay buffer: keep a week of it.
      if (++ticks % 60 === 0) this.sink.prune(7 * 24 * 3600_000);
    }, 60_000);
    this.maintenance.unref();
  }

  async stop(): Promise<void> {
    if (this.maintenance) clearInterval(this.maintenance);
    await this.worker.stop();
    this.accounts.dispose();
    // Give aborted turns a moment to settle their state.
    const deadline = Date.now() + 3000;
    while (this.worker.activeCount > 0 && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 25));
    }
    this.db.close();
  }
}
