import { Command, type CommandResult } from "@beseem/contracts";
import type { Database } from "../persistence/Database.ts";
import { CommandRejection, decide, lockKeyFor, type Signal } from "./decide.ts";
import type { Commit, EventSink } from "./EventSink.ts";
import { KeyedLock } from "./KeyedLock.ts";
import type { ProjectionStore } from "./ProjectionStore.ts";

export type SignalHandler = (signal: Signal) => void;

/**
 * Entry point for every state change.
 * dispatch: validate → per-key lock → receipt check → decide (no I/O) → commit → signals.
 */
export class Orchestrator {
  private readonly lock = new KeyedLock();
  private signalHandler: SignalHandler = () => undefined;

  constructor(
    private readonly db: Database,
    readonly store: ProjectionStore,
    readonly sink: EventSink,
    private readonly now: () => Date = () => new Date(),
  ) {}

  onSignal(handler: SignalHandler): void {
    this.signalHandler = handler;
  }

  async dispatch(raw: unknown): Promise<CommandResult> {
    const parsed = Command.safeParse(raw);
    if (!parsed.success) {
      const commandId =
        typeof raw === "object" && raw && "commandId" in raw ? String(raw.commandId) : "";
      return {
        commandId,
        ok: false,
        code: "invalid_command",
        message: parsed.error.issues.map((i) => `${i.path.join(".")}: ${i.message}`).join("; "),
        replayed: false,
      };
    }
    const command = parsed.data;
    return this.lock.run(lockKeyFor(this.store, command), () => {
      const previous = this.db.get<{ result: string }>(
        "SELECT result FROM command_receipts WHERE command_id = ?",
        [command.commandId],
      );
      if (previous) return { ...(JSON.parse(previous.result) as CommandResult), replayed: true };

      const ctx = { now: this.now().toISOString() };
      let signals: Signal[] = [];
      let result: CommandResult;
      try {
        const decision = decide(this.store, command, ctx);
        result = { commandId: command.commandId, ok: true, code: null, message: null, replayed: false };
        this.sink.commit({ ...decision, receipt: result });
        signals = decision.signals ?? [];
      } catch (error) {
        if (!(error instanceof CommandRejection)) throw error;
        result = {
          commandId: command.commandId,
          ok: false,
          code: error.code,
          message: error.message,
          replayed: false,
        };
        // Rejections are recorded too, so a retry gets the same answer.
        this.sink.commit({ receipt: result, events: [] });
      }
      for (const signal of signals) this.signalHandler(signal);
      return result;
    });
  }

  /**
   * Internal writes (run execution, view tools) under the same per-key lock as
   * commands. `build` reads current state and returns the commit, or null to skip.
   */
  write(key: string, build: () => Commit | null): Promise<void> {
    return this.lock.run(key, () => {
      const commit = build();
      if (commit && (commit.events.length || commit.effects?.length || commit.writes)) {
        this.sink.commit(commit);
      }
    });
  }
}
