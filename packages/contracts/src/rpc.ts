// Method map of the JSON-RPC socket, over types generated from Rust.
import type {
  Account,
  CallReply,
  Command,
  CommandResult,
  LoginState,
  ModelOption,
  ProviderKind,
  ServerPush,
  ShellSnapshot,
  StoreEntry,
  ViewSnapshot,
  ViewVersion,
} from "./generated/index";

/** Request/response methods. Params and results are JSON. */
export interface RpcMethods {
  "shell.snapshot": { params: Record<string, never>; result: ShellSnapshot };
  "view.snapshot": { params: { viewId: string }; result: ViewSnapshot };
  "view.version": { params: { viewId: string; version: number }; result: ViewVersion };
  dispatch: { params: { command: Command }; result: CommandResult };
  "events.subscribe": { params: { afterSequence: number }; result: { sequence: number } };
  "accounts.detect": { params: Record<string, never>; result: Account[] };
  "accounts.add": { params: { accountId: string; provider: ProviderKind; label: string }; result: Account };
  "accounts.refresh": { params: { accountId: string }; result: Account };
  "accounts.remove": { params: { accountId: string }; result: { removed: boolean } };
  "accounts.models": { params: { accountId: string }; result: ModelOption[] };
  "accounts.login.start": { params: { accountId: string }; result: LoginState };
  "accounts.login.input": { params: { loginId: string; text: string }; result: LoginState };
  "accounts.login.cancel": { params: { loginId: string }; result: LoginState };
  "store.list": { params: { viewId: string }; result: StoreEntry[] };
  "store.set": { params: { viewId: string; key: string; value: unknown }; result: StoreEntry };
  /** Runs a task of a view (or joins the identical run in progress) and waits for it, up to 5 minutes. */
  "tasks.run": { params: { viewId: string; taskId: string; input?: unknown }; result: CallReply };
  /** Calls an action another view exposes, on behalf of `callerViewId`. */
  "actions.call": {
    params: { callerViewId: string; viewId: string; actionId: string; input?: unknown };
    result: CallReply;
  };
  /** Opens an https link in the system browser (works in the desktop window too). */
  "system.openExternal": { params: { url: string }; result: { opened: boolean } };
}
export type RpcMethod = keyof RpcMethods;

export type RpcResponse =
  | { id: number; ok: true; result: unknown }
  | { id: number; ok: false; error: { code: string; message: string } };

/** Every frame the server sends over the socket. */
export type ServerFrame = ({ type: "response" } & RpcResponse) | ({ type: "push" } & ServerPush);
