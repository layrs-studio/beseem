import { z } from "zod";
import { Account, Item, Run, View, ViewVersionInfo, Workspace } from "./entities.ts";

/**
 * Events carry the whole entity (state-carrying upserts), not deltas, as in T3 Code's
 * orchestrator v2. A client that missed events can always catch up with a snapshot.
 */
export const DomainEvent = z.discriminatedUnion("type", [
  z.object({ type: z.literal("workspace.upserted"), workspace: Workspace }),
  z.object({ type: z.literal("account.upserted"), account: Account }),
  z.object({ type: z.literal("account.removed"), accountId: z.string() }),
  z.object({ type: z.literal("view.upserted"), view: View }),
  z.object({ type: z.literal("view.version.added"), version: ViewVersionInfo }),
  z.object({ type: z.literal("run.upserted"), run: Run }),
  z.object({ type: z.literal("item.upserted"), item: Item }),
  z.object({
    type: z.literal("view.store.changed"),
    viewId: z.string(),
    key: z.string(),
  }),
]);
export type DomainEvent = z.infer<typeof DomainEvent>;
export type DomainEventType = DomainEvent["type"];

export const EventEnvelope = z.object({
  sequence: z.number().int().positive(),
  at: z.string(),
  event: DomainEvent,
});
export type EventEnvelope = z.infer<typeof EventEnvelope>;
