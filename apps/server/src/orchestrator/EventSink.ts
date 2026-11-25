import type { CommandResult, DomainEvent, EventEnvelope } from "@beseem/contracts";
import type { Database } from "../persistence/Database.ts";
import type { ProjectionStore } from "./ProjectionStore.ts";

/** A side effect to run after commit (transactional outbox). */
export interface EffectRequest {
  /** Effects on the same lane run one at a time, in order (one lane per view). */
  lane: string;
  kind: EffectKind;
  payload: Record<string, unknown>;
  /** Enqueuing the same dedupeKey twice is a no-op. */
  dedupeKey?: string;
  /** Delay before the effect may run. */
  delayMs?: number;
}

export type EffectKind = "run.start";

export interface Commit {
  receipt?: CommandResult;
  events: DomainEvent[];
  effects?: EffectRequest[];
  /** Extra writes (version bodies, store values) inside the same transaction. */
  writes?: () => void;
}

export type EventListener = (envelope: EventEnvelope) => void;

/**
 * Writes a commit in ONE transaction (receipt, extra writes, events, projections,
 * outbox), then publishes events in order. Nothing is published if the transaction fails.
 */
export class EventSink {
  private readonly listeners = new Set<EventListener>();
  private readonly effectListeners = new Set<() => void>();

  constructor(
    private readonly db: Database,
    private readonly store: ProjectionStore,
    private readonly now: () => Date = () => new Date(),
  ) {}

  subscribe(listener: EventListener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  onEffectsEnqueued(listener: () => void): () => void {
    this.effectListeners.add(listener);
    return () => this.effectListeners.delete(listener);
  }

  commit(commit: Commit): EventEnvelope[] {
    const at = this.now().toISOString();
    const envelopes = this.db.transaction(() => {
      if (commit.receipt) {
        this.db.run("INSERT INTO command_receipts (command_id, result, created_at) VALUES (?, ?, ?)", [
          commit.receipt.commandId,
          JSON.stringify(commit.receipt),
          at,
        ]);
      }
      commit.writes?.();
      const out: EventEnvelope[] = [];
      for (const event of commit.events) {
        const row = this.db.get<{ sequence: number }>(
          "INSERT INTO events (at, type, payload) VALUES (?, ?, ?) RETURNING sequence",
          [at, event.type, JSON.stringify(event)],
        );
        this.store.apply(event);
        out.push({ sequence: row!.sequence, at, event });
      }
      const nowMs = this.now().getTime();
      for (const effect of commit.effects ?? []) {
        this.db.run(
          "INSERT INTO outbox (lane, kind, payload, dedupe_key, status, attempts, available_at, created_at) VALUES (?, ?, ?, ?, 'pending', 0, ?, ?) ON CONFLICT(dedupe_key) DO NOTHING",
          [
            effect.lane,
            effect.kind,
            JSON.stringify(effect.payload),
            effect.dedupeKey ?? null,
            nowMs + (effect.delayMs ?? 0),
            at,
          ],
        );
      }
      return out;
    });
    for (const envelope of envelopes) {
      for (const listener of this.listeners) {
        try {
          listener(envelope);
        } catch (error) {
          console.error("[event-sink] listener failed", error);
        }
      }
    }
    if (commit.effects?.length) for (const l of this.effectListeners) l();
    return envelopes;
  }

  /** Last committed sequence (0 when empty). */
  lastSequence(): number {
    return this.db.get<{ s: number | null }>("SELECT MAX(sequence) AS s FROM events")?.s ?? 0;
  }

  /** Oldest retained sequence (events are pruned). */
  firstSequence(): number {
    return this.db.get<{ s: number | null }>("SELECT MIN(sequence) AS s FROM events")?.s ?? 0;
  }

  eventsAfter(sequence: number, limit = 5000): EventEnvelope[] {
    return this.db
      .all<{ sequence: number; at: string; payload: string }>(
        "SELECT sequence, at, payload FROM events WHERE sequence > ? ORDER BY sequence LIMIT ?",
        [sequence, limit],
      )
      .map((r) => ({ sequence: r.sequence, at: r.at, event: JSON.parse(r.payload) as DomainEvent }));
  }

  /** Keeps the event log short: it is a replay buffer, not the source of truth. */
  prune(maxAgeMs: number, keepAtLeast = 1000): number {
    const cutoff = new Date(this.now().getTime() - maxAgeMs).toISOString();
    const result = this.db.run(
      "DELETE FROM events WHERE at < ? AND sequence <= (SELECT MAX(sequence) - ? FROM events)",
      [cutoff, keepAtLeast],
    );
    return Number(result.changes);
  }
}
