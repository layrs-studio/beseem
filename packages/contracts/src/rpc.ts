import { z } from "zod";
import type { Command, CommandResult } from "./commands.ts";
import type {
  Account,
  Item,
  ProviderKind,
  Run,
  View,
  ViewVersion,
  ViewVersionInfo,
  Workspace,
} from "./entities.ts";
import type { EventEnvelope } from "./events.ts";

export interface ShellSnapshot {
  /** Last event sequence included in this snapshot; subscribe after it. */
  sequence: number;
  workspaces: Workspace[];
  views: View[];
  accounts: Account[];
  /** Runs that are queued or running. */
  activeRuns: Run[];
}

export interface ViewSnapshot {
  sequence: number;
  view: View;
  versions: ViewVersionInfo[];
  /** HTML of the current version, or null when nothing is built yet. */
  currentHtml: string | null;
  items: Item[];
  runs: Run[];
}

export interface ModelOption {
  id: string;
  label: string;
  /** Short hint shown in the picker ("rapide", "le plus capable"…). */
  hint: string;
}

export interface LoginState {
  loginId: string;
  accountId: string;
  status: "running" | "succeeded" | "failed" | "cancelled";
  /** Sign-in page to open in the browser, once the CLI printed it. */
  url: string | null;
  /** True when the CLI waits for the user to paste a code. */
  awaitingCode: boolean;
  /** Last lines of CLI output, for troubleshooting. */
  output: string[];
  message: string | null;
}

export interface StoreEntry {
  key: string;
  value: unknown;
  updatedAt: string;
}

/** Request/response methods. Params and results are JSON. */
export interface RpcMethods {
  "shell.snapshot": { params: Record<string, never>; result: ShellSnapshot };
  "view.snapshot": { params: { viewId: string }; result: ViewSnapshot };
  "view.version": { params: { viewId: string; version: number }; result: ViewVersion };
  dispatch: { params: { command: Command }; result: CommandResult };
  "events.subscribe": { params: { afterSequence: number }; result: { sequence: number } };
  "accounts.detect": { params: Record<string, never>; result: Account[] };
  "accounts.add": {
    params: { accountId: string; provider: ProviderKind; label: string };
    result: Account;
  };
  "accounts.refresh": { params: { accountId: string }; result: Account };
  "accounts.remove": { params: { accountId: string }; result: { removed: boolean } };
  "accounts.models": { params: { accountId: string }; result: ModelOption[] };
  "accounts.login.start": { params: { accountId: string }; result: LoginState };
  "accounts.login.input": { params: { loginId: string; text: string }; result: LoginState };
  "accounts.login.cancel": { params: { loginId: string }; result: LoginState };
  "store.list": { params: { viewId: string }; result: StoreEntry[] };
  "store.set": { params: { viewId: string; key: string; value: unknown }; result: StoreEntry };
}
export type RpcMethod = keyof RpcMethods;

/** Progress of a provider CLI being downloaded or updated by Beseem. */
export interface RuntimeProgress {
  provider: ProviderKind;
  phase: "metadata" | "downloading" | "unpacking" | "done" | "failed";
  percent: number | null;
}

/** Server-pushed messages. */
export type ServerPush =
  | { kind: "event"; envelope: EventEnvelope }
  | { kind: "login"; state: LoginState }
  | { kind: "runtime"; progress: RuntimeProgress };

export const RpcRequest = z.object({
  id: z.number().int(),
  method: z.string(),
  params: z.unknown(),
});
export type RpcRequest = z.infer<typeof RpcRequest>;

export type RpcResponse =
  | { id: number; ok: true; result: unknown }
  | { id: number; ok: false; error: { code: string; message: string } };

/** Every frame the server sends over the socket. */
export type ServerFrame = ({ type: "response" } & RpcResponse) | ({ type: "push" } & ServerPush);

export type { CommandResult };
