import type { Database } from "../persistence/Database.ts";
import type { EffectKind, EventSink } from "./EventSink.ts";

export interface EffectRow {
  id: number;
  lane: string;
  kind: EffectKind;
  payload: Record<string, unknown>;
  attempts: number;
}

export interface EffectHandler {
  run(effect: EffectRow, signal: AbortSignal): Promise<void>;
  /**
   * Called at startup for effects that were leased when the process died.
   * Process-bound effects (an AI turn) cannot be resumed: the handler settles them.
   */
  recover(effect: EffectRow): Promise<"requeue" | "settled">;
  /** Called once when the effect will not be retried any more. */
  giveUp(effect: EffectRow, error: string): Promise<void>;
}

export class PermanentEffectError extends Error {}

const MAX_ATTEMPTS = 5;
const LEASE_MS = 60_000;

/**
 * Runs outbox effects. One effect at a time per lane (FIFO), several lanes in
 * parallel, leases renewed while running, retry with backoff up to MAX_ATTEMPTS.
 */
export class EffectWorker {
  private readonly owner = `worker-${process.pid}-${Date.now()}`;
  private readonly busyLanes = new Set<string>();
  private readonly running = new Map<number, AbortController>();
  private timer: NodeJS.Timeout | null = null;
  private stopped = true;
  private pumping = false;
  private repump = false;

  constructor(
    private readonly db: Database,
    sink: EventSink,
    private readonly handlers: Record<EffectKind, EffectHandler>,
    private readonly options: { concurrency?: number; pollMs?: number; now?: () => number } = {},
  ) {
    sink.onEffectsEnqueued(() => this.pump());
  }

  private nowMs(): number {
    return this.options.now?.() ?? Date.now();
  }

  /** Settles effects that were running when the process stopped. */
  async recover(): Promise<void> {
    const leased = this.db.all<{
      id: number;
      lane: string;
      kind: EffectKind;
      payload: string;
      attempts: number;
    }>("SELECT id, lane, kind, payload, attempts FROM outbox WHERE status = 'leased'");
    for (const row of leased) {
      const effect = { ...row, payload: JSON.parse(row.payload) as Record<string, unknown> };
      const outcome = await this.handlers[effect.kind].recover(effect);
      if (outcome === "requeue") {
        this.db.run(
          "UPDATE outbox SET status = 'pending', lease_owner = NULL, lease_until = NULL WHERE id = ?",
          [row.id],
        );
      } else {
        this.db.run("UPDATE outbox SET status = 'done', lease_owner = NULL WHERE id = ?", [row.id]);
      }
    }
  }

  start(): void {
    this.stopped = false;
    const poll = () => {
      if (this.stopped) return;
      this.pump();
      this.timer = setTimeout(poll, this.options.pollMs ?? 1000);
    };
    poll();
  }

  async stop(): Promise<void> {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
    for (const controller of this.running.values()) controller.abort();
  }

  /** Number of effects currently running. */
  get activeCount(): number {
    return this.running.size;
  }

  pump(): void {
    if (this.stopped) return;
    if (this.pumping) {
      this.repump = true;
      return;
    }
    this.pumping = true;
    try {
      do {
        this.repump = false;
        try {
          this.claimReady();
        } catch (error) {
          // A busy or closing database must not crash the poll loop; the next tick retries.
          console.error("[effects] claim failed", error);
          return;
        }
      } while (this.repump);
    } finally {
      this.pumping = false;
    }
  }

  private claimReady(): void {
    const concurrency = this.options.concurrency ?? 4;
    if (this.running.size >= concurrency) return;
    const now = this.nowMs();
    const candidates = this.db.all<{
      id: number;
      lane: string;
      kind: EffectKind;
      payload: string;
      attempts: number;
    }>(
      // Oldest pending effect of each lane that has nothing leased.
      `SELECT o.id, o.lane, o.kind, o.payload, o.attempts FROM outbox o
       WHERE o.status = 'pending'
         AND o.id = (SELECT MIN(id) FROM outbox p WHERE p.lane = o.lane AND p.status IN ('pending', 'leased'))
         AND o.available_at <= ?
       ORDER BY o.id LIMIT 50`,
      [now],
    );
    for (const row of candidates) {
      if (this.running.size >= concurrency) return;
      if (this.busyLanes.has(row.lane)) continue;
      const claimed = this.db.run(
        "UPDATE outbox SET status = 'leased', lease_owner = ?, lease_until = ?, attempts = attempts + 1 WHERE id = ? AND status = 'pending'",
        [this.owner, now + LEASE_MS, row.id],
      );
      if (Number(claimed.changes) !== 1) continue;
      const effect: EffectRow = {
        ...row,
        attempts: row.attempts + 1,
        payload: JSON.parse(row.payload) as Record<string, unknown>,
      };
      this.execute(effect);
    }
  }

  private execute(effect: EffectRow): void {
    const controller = new AbortController();
    this.busyLanes.add(effect.lane);
    this.running.set(effect.id, controller);
    const renew = setInterval(() => {
      this.db.run("UPDATE outbox SET lease_until = ? WHERE id = ? AND lease_owner = ?", [
        this.nowMs() + LEASE_MS,
        effect.id,
        this.owner,
      ]);
    }, LEASE_MS / 3);
    void this.handlers[effect.kind]
      .run(effect, controller.signal)
      .then(
        () => {
          this.db.run(
            "UPDATE outbox SET status = 'done', lease_owner = NULL, lease_until = NULL WHERE id = ?",
            [effect.id],
          );
        },
        (error: unknown) => {
          const message = error instanceof Error ? error.message : String(error);
          const permanent = error instanceof PermanentEffectError;
          if (!this.stopped && !permanent && effect.attempts < MAX_ATTEMPTS) {
            const backoff = Math.min(30_000, 500 * 2 ** effect.attempts);
            this.db.run(
              "UPDATE outbox SET status = 'pending', lease_owner = NULL, lease_until = NULL, last_error = ?, available_at = ? WHERE id = ?",
              [message, this.nowMs() + backoff, effect.id],
            );
          } else if (!this.stopped) {
            this.db.run(
              "UPDATE outbox SET status = 'failed', lease_owner = NULL, lease_until = NULL, last_error = ? WHERE id = ?",
              [message, effect.id],
            );
            void this.handlers[effect.kind]
              .giveUp(effect, message)
              .catch((e) => console.error(`[effects] giveUp failed for #${effect.id}`, e));
          }
          if (!this.stopped) console.error(`[effects] ${effect.kind} #${effect.id} failed: ${message}`);
        },
      )
      .finally(() => {
        clearInterval(renew);
        this.busyLanes.delete(effect.lane);
        this.running.delete(effect.id);
        this.pump();
      });
  }

  /** Status of the effect enqueued with this dedupe key, or null if there is none. */
  statusOf(dedupeKey: string): string | null {
    return (
      this.db.get<{ status: string }>("SELECT status FROM outbox WHERE dedupe_key = ?", [dedupeKey])?.status ?? null
    );
  }

  /** Waits until no effect is pending or running (tests). */
  async drain(timeoutMs = 10_000): Promise<void> {
    const start = Date.now();
    while (Date.now() - start < timeoutMs) {
      const pending = this.db.get<{ n: number }>(
        "SELECT COUNT(*) AS n FROM outbox WHERE status IN ('pending', 'leased')",
      )!.n;
      if (pending === 0 && this.running.size === 0) return;
      this.pump();
      await new Promise((r) => setTimeout(r, 10));
    }
    throw new Error("EffectWorker.drain timed out");
  }
}
