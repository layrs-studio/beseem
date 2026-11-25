import { z } from "zod";

/** ISO-8601 timestamp string. */
export const IsoDate = z.string();

export const ProviderKind = z.enum(["claude", "codex"]);
export type ProviderKind = z.infer<typeof ProviderKind>;

/**
 * Where an account's credentials live.
 * - `system`: the CLI's default home (the user's own terminal login), shared with their terminal.
 * - `managed`: an app-owned, isolated home under the Beseem data directory.
 */
export const AccountKind = z.enum(["system", "managed"]);
export type AccountKind = z.infer<typeof AccountKind>;

export const AccountStatus = z.enum([
  "unknown",
  "checking",
  "ready",
  "needs_login",
  "missing_cli",
  "error",
]);
export type AccountStatus = z.infer<typeof AccountStatus>;

/** An AI account (a Claude or ChatGPT login). Belongs to the user, shared across workspaces. */
export const Account = z.object({
  id: z.string(),
  provider: ProviderKind,
  kind: AccountKind,
  label: z.string(),
  /** Config home for this account (CLAUDE_CONFIG_DIR / CODEX_HOME). Null = the CLI's default home. */
  homePath: z.string().nullable(),
  status: AccountStatus,
  statusDetail: z.string().nullable(),
  email: z.string().nullable(),
  plan: z.string().nullable(),
  cliVersion: z.string().nullable(),
  createdAt: IsoDate,
  updatedAt: IsoDate,
});
export type Account = z.infer<typeof Account>;

export const ModelSelection = z.object({
  accountId: z.string(),
  /** Provider model id; empty string = the provider's default model. */
  model: z.string(),
});
export type ModelSelection = z.infer<typeof ModelSelection>;

/** A workspace groups views, sources and automations, and is the unit of isolation. */
export const Workspace = z.object({
  id: z.string(),
  name: z.string(),
  /** Accounts this workspace may use. Accounts are attributed explicitly. */
  accountIds: z.array(z.string()),
  defaultModel: ModelSelection.nullable(),
  createdAt: IsoDate,
  updatedAt: IsoDate,
  archivedAt: IsoDate.nullable(),
});
export type Workspace = z.infer<typeof Workspace>;

/** Where the view wants the prompt box. The view (the AI) decides, among fixed anchors. */
export const PromptDock = z.enum(["bottom", "right", "top", "collapsed"]);
export type PromptDock = z.infer<typeof PromptDock>;

export const ViewLayout = z.object({
  promptDock: PromptDock,
});
export type ViewLayout = z.infer<typeof ViewLayout>;

export const ViewStatus = z.enum(["idle", "queued", "running", "error"]);
export type ViewStatus = z.infer<typeof ViewStatus>;

/** A view: a custom canvas born from a need, built and kept up to date by the AI. */
export const View = z.object({
  id: z.string(),
  workspaceId: z.string(),
  title: z.string(),
  /** The need the user typed when creating the view. */
  need: z.string(),
  /** Version currently shown. 0 = nothing built yet. */
  currentVersion: z.number().int().nonnegative(),
  latestVersion: z.number().int().nonnegative(),
  layout: ViewLayout,
  modelSelection: ModelSelection.nullable(),
  status: ViewStatus,
  /** Provider conversation ids per account, so a view keeps its conversation across runs. */
  providerSessions: z.record(z.string(), z.string()),
  createdAt: IsoDate,
  updatedAt: IsoDate,
  archivedAt: IsoDate.nullable(),
});
export type View = z.infer<typeof View>;

export const VersionAuthor = z.enum(["ai", "user", "system"]);
export type VersionAuthor = z.infer<typeof VersionAuthor>;

/** One immutable version of a view's canvas. Restoring = making an older version current. */
export const ViewVersion = z.object({
  viewId: z.string(),
  version: z.number().int().positive(),
  /** Self-contained HTML document rendered in a sandboxed iframe. */
  html: z.string(),
  summary: z.string(),
  author: VersionAuthor,
  runId: z.string().nullable(),
  createdAt: IsoDate,
});
export type ViewVersion = z.infer<typeof ViewVersion>;

/** Version metadata without the (potentially large) HTML body. */
export const ViewVersionInfo = ViewVersion.omit({ html: true });
export type ViewVersionInfo = z.infer<typeof ViewVersionInfo>;

export const RunKind = z.enum(["user", "automation", "system"]);
export type RunKind = z.infer<typeof RunKind>;

export const RunStatus = z.enum([
  "queued",
  "running",
  "completed",
  "failed",
  "interrupted",
  "cancelled",
]);
export type RunStatus = z.infer<typeof RunStatus>;

export const TERMINAL_RUN_STATUSES: ReadonlySet<RunStatus> = new Set([
  "completed",
  "failed",
  "interrupted",
  "cancelled",
]);

/** One AI turn on a view. */
export const Run = z.object({
  id: z.string(),
  viewId: z.string(),
  workspaceId: z.string(),
  kind: RunKind,
  /** Reserved for future delegation; always null in v1. */
  parentRunId: z.string().nullable(),
  status: RunStatus,
  prompt: z.string(),
  modelSelection: ModelSelection,
  error: z.string().nullable(),
  createdAt: IsoDate,
  startedAt: IsoDate.nullable(),
  completedAt: IsoDate.nullable(),
});
export type Run = z.infer<typeof Run>;

export const ItemKind = z.enum([
  "user_message",
  "assistant_message",
  "tool_call",
  "view_change",
  "error",
]);
export type ItemKind = z.infer<typeof ItemKind>;

export const ToolCallStatus = z.enum(["running", "completed", "failed"]);
export type ToolCallStatus = z.infer<typeof ToolCallStatus>;

/** One entry in a view's conversation timeline. */
export const Item = z.object({
  id: z.string(),
  viewId: z.string(),
  runId: z.string(),
  kind: ItemKind,
  text: z.string(),
  /** For tool_call items. */
  toolName: z.string().nullable(),
  toolStatus: ToolCallStatus.nullable(),
  /** For view_change items: the version created. */
  version: z.number().int().nullable(),
  /** Still being streamed. */
  streaming: z.boolean(),
  createdAt: IsoDate,
  updatedAt: IsoDate,
});
export type Item = z.infer<typeof Item>;
