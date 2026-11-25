import { z } from "zod";
import { ModelSelection } from "./entities.ts";

/**
 * Every command carries a client-chosen `commandId`. Dispatching the same id twice
 * replays the first result instead of running the command again (command receipts).
 * Ids of entities created by a command are chosen by the client too, so a retry
 * can never create a duplicate.
 */
const base = { commandId: z.string().min(1) };

export const WorkspaceCreate = z.object({
  ...base,
  type: z.literal("workspace.create"),
  workspaceId: z.string().min(1),
  name: z.string().trim().min(1).max(80),
});

export const WorkspaceRename = z.object({
  ...base,
  type: z.literal("workspace.rename"),
  workspaceId: z.string(),
  name: z.string().trim().min(1).max(80),
});

export const WorkspaceArchive = z.object({
  ...base,
  type: z.literal("workspace.archive"),
  workspaceId: z.string(),
});

export const WorkspaceSetAccounts = z.object({
  ...base,
  type: z.literal("workspace.setAccounts"),
  workspaceId: z.string(),
  accountIds: z.array(z.string()),
  defaultModel: ModelSelection.nullable(),
});

export const ViewCreate = z.object({
  ...base,
  type: z.literal("view.create"),
  viewId: z.string().min(1),
  workspaceId: z.string(),
  need: z.string().trim().min(1).max(4000),
  /** Defaults to the workspace's default model. */
  modelSelection: ModelSelection.nullable().optional(),
  /** Id of the first run (building the view). */
  runId: z.string().min(1),
});

export const ViewRename = z.object({
  ...base,
  type: z.literal("view.rename"),
  viewId: z.string(),
  title: z.string().trim().min(1).max(120),
});

export const ViewArchive = z.object({
  ...base,
  type: z.literal("view.archive"),
  viewId: z.string(),
});

export const ViewSetModel = z.object({
  ...base,
  type: z.literal("view.setModel"),
  viewId: z.string(),
  modelSelection: ModelSelection,
});

export const ViewSendMessage = z.object({
  ...base,
  type: z.literal("view.sendMessage"),
  viewId: z.string(),
  runId: z.string().min(1),
  text: z.string().trim().min(1).max(20000),
  /** Overrides the view's model for this run and becomes the view's model. */
  modelSelection: ModelSelection.nullable().optional(),
});

export const ViewRestoreVersion = z.object({
  ...base,
  type: z.literal("view.restoreVersion"),
  viewId: z.string(),
  version: z.number().int().positive(),
});

export const RunInterrupt = z.object({
  ...base,
  type: z.literal("run.interrupt"),
  runId: z.string(),
});

export const Command = z.discriminatedUnion("type", [
  WorkspaceCreate,
  WorkspaceRename,
  WorkspaceArchive,
  WorkspaceSetAccounts,
  ViewCreate,
  ViewRename,
  ViewArchive,
  ViewSetModel,
  ViewSendMessage,
  ViewRestoreVersion,
  RunInterrupt,
]);
export type Command = z.infer<typeof Command>;
export type CommandType = Command["type"];
export type CommandOf<T extends CommandType> = Extract<Command, { type: T }>;

export const CommandResult = z.object({
  commandId: z.string(),
  ok: z.boolean(),
  /** Machine-readable reason when ok = false. */
  code: z.string().nullable(),
  message: z.string().nullable(),
  /** True when this result was replayed from an earlier dispatch of the same commandId. */
  replayed: z.boolean(),
});
export type CommandResult = z.infer<typeof CommandResult>;
