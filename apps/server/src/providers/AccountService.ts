import type { Account, LoginState, ModelOption, ProviderKind } from "@beseem/contracts";
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import type { Orchestrator } from "../orchestrator/Orchestrator.ts";
import { findDevExecutable, findSystemExecutable, run, type ResolvedExecutable } from "./executables.ts";
import type { RuntimeManager } from "./runtimes/RuntimeManager.ts";
import { providerEnv } from "./providerEnv.ts";
import type { ProviderAdapter } from "./types.ts";

const ACCOUNTS_LOCK = "accounts";
const URL_RE = /https?:\/\/[^\s"'<>]+/;
const CODE_PROMPT_RE = /(paste|enter|coller|saisir).{0,40}code|code.{0,20}(here|ici)/i;

export interface AccountServiceOptions {
  dataDir: string;
  adapters: Record<ProviderKind, ProviderAdapter>;
  runtimes: RuntimeManager;
  /** Use the SDK's npm copy of the CLIs before downloading (development checkouts). */
  allowDevExecutables?: boolean;
  /** Skip real CLIs (tests, demo mode): accounts are always ready. */
  fake?: boolean;
}

interface LoginSession {
  state: LoginState;
  child: ChildProcessWithoutNullStreams;
}

/**
 * AI accounts: detection of the CLIs, isolated homes, status checks and
 * sign-in driven in the background (the user never sees a terminal).
 */
export class AccountService {
  private readonly executables = new Map<ProviderKind, Promise<ResolvedExecutable | null>>();
  private readonly logins = new Map<string, LoginSession>();
  private loginListener: (state: LoginState) => void = () => undefined;

  constructor(
    private readonly orchestrator: Orchestrator,
    private readonly options: AccountServiceOptions,
  ) {}

  onLogin(listener: (state: LoginState) => void): void {
    this.loginListener = listener;
  }

  /**
   * The CLI to run for a provider, in order: the one on the PC (if recent enough),
   * the one Beseem downloaded, the SDK's dev copy, else download it now.
   */
  executable(provider: ProviderKind): Promise<ResolvedExecutable | null> {
    if (this.options.fake) return Promise.resolve(null);
    let pending = this.executables.get(provider);
    if (!pending) {
      pending = this.resolveExecutable(provider).catch((error: unknown) => {
        this.executables.delete(provider); // retry next time
        console.error(`[accounts] ${provider} CLI unavailable:`, error);
        return null;
      });
      this.executables.set(provider, pending);
    }
    return pending;
  }

  /** Forget the resolved CLIs (after an update). */
  invalidateExecutables(): void {
    this.executables.clear();
  }

  private async resolveExecutable(provider: ProviderKind): Promise<ResolvedExecutable | null> {
    const { runtimes } = this.options;
    const system = await findSystemExecutable(provider, runtimes.spec(provider).minCliVersion);
    if (system) return system;
    const managed = runtimes.active(provider);
    if (managed) return { path: managed.path, version: managed.cliVersion, source: "managed" };
    if (this.options.allowDevExecutables) {
      const dev = await findDevExecutable(provider);
      if (dev) return dev;
    }
    const installed = await runtimes.ensure(provider);
    return { path: installed.path, version: installed.cliVersion, source: "managed" };
  }

  list(): Account[] {
    return this.orchestrator.store.listAccounts();
  }

  get(accountId: string): Account {
    const account = this.orchestrator.store.getAccount(accountId);
    if (!account) throw new Error("Compte introuvable.");
    return account;
  }

  env(account: Account): Record<string, string> {
    return providerEnv(account);
  }

  models(accountId: string): ModelOption[] {
    const account = this.get(accountId);
    return this.options.adapters[account.provider].models(account);
  }

  private async save(account: Account): Promise<Account> {
    await this.orchestrator.write(ACCOUNTS_LOCK, () => ({
      events: [{ type: "account.upserted", account }],
    }));
    return account;
  }

  /**
   * One-button setup: finds the CLIs (on the PC or bundled), and adopts the
   * logins already present on this PC as "system" accounts.
   */
  async detect(): Promise<Account[]> {
    for (const provider of ["claude", "codex"] as const) {
      const existing = this.list().find((a) => a.provider === provider && a.kind === "system");
      if (existing) {
        await this.refresh(existing.id);
        continue;
      }
      const now = new Date().toISOString();
      const candidate: Account = {
        id: `system-${provider}`,
        provider,
        kind: "system",
        label: provider === "claude" ? "Claude (ce PC)" : "ChatGPT (ce PC)",
        homePath: null,
        status: "checking",
        statusDetail: null,
        email: null,
        plan: null,
        cliVersion: null,
        createdAt: now,
        updatedAt: now,
      };
      const checked = await this.check(candidate);
      // Only adopt a PC login that actually works; otherwise the user adds an account.
      if (checked.status === "ready") await this.save(checked);
    }
    return this.list();
  }

  /** Adds an isolated account with its own home under the data directory. */
  async add(accountId: string, provider: ProviderKind, label: string): Promise<Account> {
    if (this.orchestrator.store.getAccount(accountId)) return this.refresh(accountId);
    const homePath = join(this.options.dataDir, "profiles", provider, accountId);
    mkdirSync(homePath, { recursive: true });
    const now = new Date().toISOString();
    const account: Account = {
      id: accountId,
      provider,
      kind: "managed",
      label: label.trim() || (provider === "claude" ? "Claude" : "ChatGPT"),
      homePath,
      status: "checking",
      statusDetail: null,
      email: null,
      plan: null,
      cliVersion: null,
      createdAt: now,
      updatedAt: now,
    };
    await this.save(account);
    return this.save(await this.check(account));
  }

  async refresh(accountId: string): Promise<Account> {
    return this.save(await this.check(this.get(accountId)));
  }

  async remove(accountId: string): Promise<boolean> {
    const account = this.orchestrator.store.getAccount(accountId);
    if (!account) return false;
    await this.orchestrator.write(ACCOUNTS_LOCK, () => {
      const now = new Date().toISOString();
      const workspaces = this.orchestrator.store
        .listWorkspaces()
        .filter((w) => w.accountIds.includes(accountId))
        .map((w) => {
          const accountIds = w.accountIds.filter((id) => id !== accountId);
          const defaultModel =
            w.defaultModel?.accountId === accountId
              ? accountIds[0]
                ? { accountId: accountIds[0], model: "" }
                : null
              : w.defaultModel;
          return { ...w, accountIds, defaultModel, updatedAt: now };
        });
      return {
        events: [
          { type: "account.removed", accountId },
          ...workspaces.map((workspace) => ({ type: "workspace.upserted" as const, workspace })),
        ],
      };
    });
    return true;
  }

  /** Reads the account's login state from its CLI, without starting any login. */
  private async check(account: Account): Promise<Account> {
    const now = new Date().toISOString();
    if (this.options.fake) {
      return { ...account, status: "ready", statusDetail: "Mode démo", cliVersion: "demo", updatedAt: now };
    }
    const exe = await this.executable(account.provider);
    if (!exe) {
      return {
        ...account,
        status: "missing_cli",
        statusDetail: "Impossible de trouver ou de préparer l'outil de ce fournisseur.",
        updatedAt: now,
      };
    }
    if (account.homePath) mkdirSync(account.homePath, { recursive: true });
    const env = providerEnv(account);
    const base = { ...account, cliVersion: exe.version, updatedAt: now };
    if (account.provider === "claude") {
      const result = await run(exe.path, ["auth", "status", "--json"], { env });
      try {
        const status = JSON.parse(result.stdout) as {
          loggedIn?: boolean;
          email?: string;
          subscriptionType?: string;
        };
        return status.loggedIn
          ? {
              ...base,
              status: "ready",
              statusDetail: null,
              email: status.email ?? null,
              plan: status.subscriptionType ?? null,
            }
          : { ...base, status: "needs_login", statusDetail: null, email: null, plan: null };
      } catch {
        return { ...base, status: "error", statusDetail: (result.stderr || result.stdout).slice(0, 300) };
      }
    }
    const result = await run(exe.path, ["login", "status"], { env });
    const text = `${result.stdout}\n${result.stderr}`;
    if (result.code === 0 && /logged in/i.test(text) && !/not logged in/i.test(text)) {
      return {
        ...base,
        status: "ready",
        statusDetail: null,
        plan: /chatgpt/i.test(text) ? "ChatGPT" : /api key/i.test(text) ? "Clé API" : null,
      };
    }
    if (/not logged in/i.test(text)) return { ...base, status: "needs_login", statusDetail: null };
    return { ...base, status: "error", statusDetail: text.trim().slice(0, 300) };
  }

  // ---- sign-in -----------------------------------------------------------

  private publish(session: LoginSession): LoginState {
    const state = { ...session.state, output: session.state.output.slice(-40) };
    this.loginListener(state);
    return state;
  }

  /**
   * Starts the provider's own sign-in in the background. The CLI opens the browser;
   * its URL is also surfaced to the UI, and a code can be typed if the CLI asks for one.
   */
  async startLogin(accountId: string): Promise<LoginState> {
    const account = this.get(accountId);
    for (const s of this.logins.values()) {
      if (s.state.accountId === accountId && s.state.status === "running") return this.publish(s);
    }
    const exe = await this.executable(account.provider);
    if (!exe) throw new Error("Impossible de trouver l'outil de ce fournisseur.");
    if (account.homePath) mkdirSync(account.homePath, { recursive: true });
    const args = account.provider === "claude" ? ["auth", "login", "--claudeai"] : ["login"];
    const child = spawn(exe.path, args, { env: providerEnv(account), windowsHide: true });
    const session: LoginSession = {
      child,
      state: {
        loginId: randomUUID(),
        accountId,
        status: "running",
        url: null,
        awaitingCode: false,
        output: [],
        message: null,
      },
    };
    this.logins.set(session.state.loginId, session);

    let buffer = "";
    const onData = (chunk: Buffer) => {
      buffer += chunk.toString("utf8");
      const lines = buffer.split(/\r?\n/);
      buffer = lines.pop() ?? "";
      // A prompt without a trailing newline still counts.
      const visible = buffer.trim() ? [...lines, buffer] : lines;
      for (const raw of lines) {
        const line = raw.replace(/\u001b\[[0-9;?]*[A-Za-z]/g, "").trim();
        if (line) session.state.output.push(line);
      }
      for (const raw of visible) {
        const url = URL_RE.exec(raw)?.[0];
        if (url && !session.state.url) session.state.url = url;
        if (CODE_PROMPT_RE.test(raw)) session.state.awaitingCode = true;
      }
      this.publish(session);
    };
    child.stdout.on("data", onData);
    child.stderr.on("data", onData);
    child.on("error", (error) => {
      session.state.status = "failed";
      session.state.message = error.message;
      this.publish(session);
    });
    child.on("close", (code) => {
      void (async () => {
        if (session.state.status === "running") {
          const refreshed = await this.refresh(accountId).catch(() => null);
          const ok = code === 0 && refreshed?.status === "ready";
          session.state.status = ok ? "succeeded" : "failed";
          session.state.awaitingCode = false;
          session.state.message = ok
            ? "Compte connecté."
            : "La connexion n'a pas abouti. Réessayez.";
        }
        this.publish(session);
        setTimeout(() => this.logins.delete(session.state.loginId), 60_000);
      })();
    });
    return this.publish(session);
  }

  loginInput(loginId: string, text: string): LoginState {
    const session = this.logins.get(loginId);
    if (!session) throw new Error("Connexion introuvable.");
    if (session.state.status === "running") {
      session.child.stdin.write(`${text.trim()}\n`);
      session.state.awaitingCode = false;
    }
    return this.publish(session);
  }

  cancelLogin(loginId: string): LoginState {
    const session = this.logins.get(loginId);
    if (!session) throw new Error("Connexion introuvable.");
    if (session.state.status === "running") {
      session.state.status = "cancelled";
      session.state.message = "Connexion annulée.";
      session.child.kill();
    }
    return this.publish(session);
  }

  dispose(): void {
    for (const s of this.logins.values()) if (s.state.status === "running") s.child.kill();
  }
}
