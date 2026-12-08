import type { Account, LoginState, ProviderKind, RuntimeProgress, Workspace } from "@beseem/contracts";
import { useState } from "react";
import { isKey, LOCALES, locale, setLocale, t, tm, type Key } from "../i18n/index.ts";
import { newId, run, store, useStore } from "../state/store.ts";
import { openExternal } from "../state/external.ts";
import { ModelPicker } from "./ModelPicker.tsx";
import { Button, Dialog, ErrorNote, IconButton, Select, Spinner, errorMessage } from "./ui.tsx";

const PROVIDER_NAME: Record<ProviderKind, string> = { claude: "Claude", codex: "ChatGPT" };

const planLabel = (plan: string) => {
  const key = `plan.${plan}`;
  return isKey(key) ? t(key) : plan;
};

function AccountRow({ account, onLogin }: { account: Account; onLogin: (a: Account) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <li className="account-row">
      <div className={`provider-badge provider-${account.provider}`}>{PROVIDER_NAME[account.provider][0]}</div>
      <div className="account-main">
        <div className="account-title">
          {account.label}
          <span className={`status-pill status-${account.status}`}>{t(`accountStatus.${account.status}` as Key)}</span>
        </div>
        <div className="muted small">
          {[
            account.email,
            account.plan && planLabel(account.plan),
            t(account.kind === "system" ? "account.system" : "account.managed"),
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
        {account.statusDetail && <div className="muted small">{tm(account.statusDetail)}</div>}
        <ErrorNote error={error} />
      </div>
      <div className="account-actions">
        {busy && <Spinner />}
        {account.status !== "ready" && account.status !== "missing_cli" && (
          <Button variant="primary" size="sm" icon="key" disabled={busy} onClick={() => onLogin(account)}>
            {t("account.signIn")}
          </Button>
        )}
        <IconButton
          icon="refresh"
          label={t("account.check")}
          disabled={busy}
          onClick={() => act(() => store.rpc.call("accounts.refresh", { accountId: account.id }))}
        />
        <IconButton
          icon="trash"
          label={t("account.remove")}
          disabled={busy}
          onClick={() => {
            if (confirm(t("account.removeConfirm", { label: account.label }))) {
              void act(() => store.rpc.call("accounts.remove", { accountId: account.id }));
            }
          }}
        />
      </div>
    </li>
  );
}

/**
 * The sign-in page, opened in a new tab (in the desktop window, in the system browser). If that fails, the link can still be copied.
 */
function LoginLink({ url }: { url: string }) {
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const open = async () => {
    setError(null);
    try {
      await openExternal(url);
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(url);
      setCopied(true);
    } catch {
      setError(t("login.copyFailed"));
    }
  };
  return (
    <div className="stack tight small">
      <span>
        {t("login.notOpened")}{" "}
        <a
          href={url}
          onClick={(e) => {
            e.preventDefault();
            void open();
          }}
        >
          {t("login.openPage")}
        </a>{" "}
        ·{" "}
        <button type="button" className="link-btn small" onClick={() => void copy()}>
          {t(copied ? "login.copied" : "login.copy")}
        </button>
      </span>
      {error && (
        <>
          <ErrorNote error={error} />
          <input className="input" readOnly value={url} onFocus={(e) => e.target.select()} aria-label={t("login.openPage")} />
        </>
      )}
    </div>
  );
}

export function LoginFlow({ account, onDone }: { account: Account; onDone: () => void }) {
  const [loginId, setLoginId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const state: LoginState | undefined = useStore((s) => (loginId ? s.logins[loginId] : undefined));

  const start = async () => {
    setError(null);
    try {
      const s = await store.rpc.call("accounts.login.start", { accountId: account.id });
      setLoginId(s.loginId);
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  return (
    <div className="login-flow">
      {!loginId && (
        <>
          <p>{t("login.intro", { provider: PROVIDER_NAME[account.provider] })}</p>
          <Button variant="primary" onClick={start}>
            {t("login.open", { provider: PROVIDER_NAME[account.provider] })}
          </Button>
        </>
      )}
      {state && (
        <>
          {state.status === "running" && (
            <p className="row">
              <Spinner /> {t("login.waiting")}
            </p>
          )}
          {state.url && state.status === "running" && <LoginLink url={state.url} />}
          {state.awaitingCode && (
            <form
              className="row"
              onSubmit={(e) => {
                e.preventDefault();
                void store.rpc.call("accounts.login.input", { loginId: state.loginId, text: code });
                setCode("");
              }}
            >
              <input
                className="input"
                placeholder={t("login.codePlaceholder")}
                value={code}
                onChange={(e) => setCode(e.target.value)}
                autoFocus
              />
              <Button variant="primary" type="submit" disabled={!code.trim()}>
                {t("common.confirm")}
              </Button>
            </form>
          )}
          {state.status === "succeeded" && (
            <div>
              <p className="success-note">{tm(state.message)}</p>
              <Button variant="primary" onClick={onDone}>
                {t("common.continue")}
              </Button>
            </div>
          )}
          {(state.status === "failed" || state.status === "cancelled") && (
            <div>
              <ErrorNote error={tm(state.message)} />
              <Button onClick={start}>{t("common.retry")}</Button>
            </div>
          )}
          {state.status === "running" && (
            <Button variant="ghost" onClick={() => store.rpc.call("accounts.login.cancel", { loginId: state.loginId })}>
              {t("common.cancel")}
            </Button>
          )}
          {state.output.length > 0 && (
            <details className="small muted">
              <summary>{t("login.details")}</summary>
              <pre className="login-output">{state.output.join("\n")}</pre>
            </details>
          )}
        </>
      )}
      <ErrorNote error={error} />
    </div>
  );
}

/** Shows provider tools being downloaded or updated by Beseem. */
function RuntimeBanner() {
  const runtimes = useStore((s) => s.runtimes);
  const active = Object.values(runtimes).filter((r) => r && r.phase !== "done");
  if (active.length === 0) return null;
  return (
    <div className="runtime-banner">
      {active.map((r) => (
        <div key={r!.provider} className="row small">
          {r!.phase === "failed" ? null : <Spinner />}
          {t("runtime.preparing", { provider: PROVIDER_NAME[r!.provider], phase: t(`runtimePhase.${r!.phase}` as Key) })}
          {r!.percent !== null && r!.phase === "downloading" ? ` ${t("runtime.percent", { percent: r!.percent })}` : "…"}
        </div>
      ))}
    </div>
  );
}

/** The list of AI accounts with one-button detection and adding isolated accounts. */
export function AccountsPanel() {
  const accounts = useStore((s) => s.accounts);
  const [detecting, setDetecting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [login, setLogin] = useState<Account | null>(null);
  const list = Object.values(accounts).sort((a, b) => a.createdAt.localeCompare(b.createdAt));

  const detect = async () => {
    setDetecting(true);
    setError(null);
    try {
      await store.rpc.call("accounts.detect", {});
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setDetecting(false);
    }
  };

  const add = async (provider: ProviderKind) => {
    setError(null);
    try {
      const count = list.filter((a) => a.provider === provider).length;
      const account = await store.rpc.call("accounts.add", {
        accountId: newId("acc"),
        provider,
        label: count === 0 ? PROVIDER_NAME[provider] : `${PROVIDER_NAME[provider]} ${count + 1}`,
      });
      if (account.status !== "ready") setLogin(account);
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  if (login) {
    return (
      <div>
        <h3>{t("accounts.connectTitle", { label: login.label })}</h3>
        <LoginFlow account={login} onDone={() => setLogin(null)} />
        <Button variant="ghost" onClick={() => setLogin(null)}>
          {t("accounts.backToList")}
        </Button>
      </div>
    );
  }

  return (
    <div className="accounts-panel">
      <div className="row wrap">
        <Button variant="primary" icon={detecting ? undefined : "search"} onClick={detect} disabled={detecting}>
          {detecting ? <Spinner /> : null} {t("accounts.detect")}
        </Button>
        <Button icon="plus" onClick={() => add("claude")}>
          {t("accounts.addClaude")}
        </Button>
        <Button icon="plus" onClick={() => add("codex")}>
          {t("accounts.addChatgpt")}
        </Button>
      </div>
      <p className="muted small">{t("accounts.help")}</p>
      <RuntimeBanner />
      <ErrorNote error={error} />
      {list.length === 0 ? (
        <p className="empty">{t("accounts.empty")}</p>
      ) : (
        <ul className="account-list">
          {list.map((a) => (
            <AccountRow key={a.id} account={a} onLogin={setLogin} />
          ))}
        </ul>
      )}
    </div>
  );
}

/** Which accounts a workspace may use, and its default model. */
export function WorkspaceAccounts({ workspace }: { workspace: Workspace }) {
  const accounts = useStore((s) => s.accounts);
  const [error, setError] = useState<string | null>(null);
  const list = Object.values(accounts);
  const save = async (accountIds: string[], defaultModel = workspace.defaultModel) => {
    setError(null);
    try {
      await run({
        type: "workspace.setAccounts",
        commandId: newId("cmd"),
        workspaceId: workspace.id,
        accountIds,
        defaultModel: defaultModel && accountIds.includes(defaultModel.accountId) ? defaultModel : null,
      });
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <div className="workspace-accounts">
      <h3>{t("workspaceAccounts.title", { name: workspace.name })}</h3>
      {list.length === 0 && <p className="muted small">{t("workspaceAccounts.addFirst")}</p>}
      <ul className="check-list">
        {list.map((a) => (
          <li key={a.id}>
            <label>
              <input
                type="checkbox"
                checked={workspace.accountIds.includes(a.id)}
                onChange={(e) =>
                  save(
                    e.target.checked
                      ? [...workspace.accountIds, a.id]
                      : workspace.accountIds.filter((id) => id !== a.id),
                  )
                }
              />
              {a.label}
            </label>
          </li>
        ))}
      </ul>
      {workspace.accountIds.length > 0 && (
        <label className="field">
          <span>{t("workspaceAccounts.defaultModel")}</span>
          <ModelPicker
            workspace={workspace}
            value={workspace.defaultModel}
            onChange={(m) => void save(workspace.accountIds, m)}
          />
        </label>
      )}
      <ErrorNote error={error} />
    </div>
  );
}

export function SettingsDialog({ workspace, onClose }: { workspace: Workspace | null; onClose: () => void }) {
  return (
    <Dialog title={t("settings.title")} onClose={onClose} wide>
      <div className="settings-section">
        <div className="stack tight">
          <strong>{t("common.language")}</strong>
          <span className="muted small">{t("settings.languageHint")}</span>
        </div>
        <Select
          label={t("common.language")}
          icon="globe"
          value={locale}
          options={LOCALES.map((l) => ({ value: l.id, label: l.label }))}
          onChange={(value) => setLocale(value as typeof locale)}
        />
      </div>
      <h3>{t("sidebar.accounts")}</h3>
      <AccountsPanel />
      {workspace && <WorkspaceAccounts workspace={workspace} />}
    </Dialog>
  );
}
