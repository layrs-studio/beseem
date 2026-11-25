import type { Account, LoginState, ProviderKind, RuntimeProgress, Workspace } from "@beseem/contracts";
import { useState } from "react";
import { newId, run, store, useStore } from "../state/store.ts";
import { ModelPicker } from "./ModelPicker.tsx";
import { Button, Dialog, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

const PROVIDER_NAME: Record<ProviderKind, string> = { claude: "Claude", codex: "ChatGPT" };

const STATUS_LABEL: Record<Account["status"], string> = {
  unknown: "À vérifier",
  checking: "Vérification…",
  ready: "Connecté",
  needs_login: "À connecter",
  missing_cli: "Outil introuvable",
  error: "Erreur",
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
          <span className={`status-pill status-${account.status}`}>{STATUS_LABEL[account.status]}</span>
        </div>
        <div className="muted small">
          {[
            account.email,
            account.plan,
            account.kind === "system" ? "connexion du PC (partagée avec le terminal)" : "compte isolé",
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
        {account.statusDetail && <div className="muted small">{account.statusDetail}</div>}
        <ErrorNote error={error} />
      </div>
      <div className="account-actions">
        {busy && <Spinner />}
        {account.status !== "ready" && account.status !== "missing_cli" && (
          <Button variant="primary" disabled={busy} onClick={() => onLogin(account)}>
            Se connecter
          </Button>
        )}
        <Button
          variant="ghost"
          disabled={busy}
          onClick={() => act(() => store.rpc.call("accounts.refresh", { accountId: account.id }))}
        >
          Vérifier
        </Button>
        <Button
          variant="ghost"
          disabled={busy}
          onClick={() => {
            if (confirm(`Retirer « ${account.label} » de Beseem ?`)) {
              void act(() => store.rpc.call("accounts.remove", { accountId: account.id }));
            }
          }}
        >
          Retirer
        </Button>
      </div>
    </li>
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
          <p>
            Une page de connexion {PROVIDER_NAME[account.provider]} va s'ouvrir dans votre navigateur. Connectez-vous,
            puis revenez ici.
          </p>
          <Button variant="primary" onClick={start}>
            Ouvrir la connexion {PROVIDER_NAME[account.provider]}
          </Button>
        </>
      )}
      {state && (
        <>
          {state.status === "running" && (
            <p className="row">
              <Spinner /> En attente de la connexion dans le navigateur…
            </p>
          )}
          {state.url && state.status === "running" && (
            <p className="small">
              La page ne s'est pas ouverte ?{" "}
              <a
                href={state.url}
                onClick={(e) => {
                  e.preventDefault();
                  void store.rpc.call("system.openExternal", { url: state.url! }).catch(() => window.open(state.url!, "_blank"));
                }}
              >
                Ouvrir la page de connexion
              </a>
            </p>
          )}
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
                placeholder="Collez le code affiché par la page"
                value={code}
                onChange={(e) => setCode(e.target.value)}
                autoFocus
              />
              <Button variant="primary" type="submit" disabled={!code.trim()}>
                Valider
              </Button>
            </form>
          )}
          {state.status === "succeeded" && (
            <div>
              <p className="success-note">{state.message}</p>
              <Button variant="primary" onClick={onDone}>
                Continuer
              </Button>
            </div>
          )}
          {(state.status === "failed" || state.status === "cancelled") && (
            <div>
              <ErrorNote error={state.message} />
              <Button onClick={start}>Réessayer</Button>
            </div>
          )}
          {state.status === "running" && (
            <Button variant="ghost" onClick={() => store.rpc.call("accounts.login.cancel", { loginId: state.loginId })}>
              Annuler
            </Button>
          )}
          {state.output.length > 0 && (
            <details className="small muted">
              <summary>Détails techniques</summary>
              <pre className="login-output">{state.output.join("\n")}</pre>
            </details>
          )}
        </>
      )}
      <ErrorNote error={error} />
    </div>
  );
}

const PHASE_LABEL: Record<RuntimeProgress["phase"], string> = {
  metadata: "recherche de la dernière version",
  downloading: "téléchargement",
  unpacking: "installation",
  done: "prêt",
  failed: "échec du téléchargement",
};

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
          Préparation de {PROVIDER_NAME[r!.provider]} : {PHASE_LABEL[r!.phase]}
          {r!.percent !== null && r!.phase === "downloading" ? ` ${r!.percent} %` : "…"}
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
        <h3>Connecter « {login.label} »</h3>
        <LoginFlow account={login} onDone={() => setLogin(null)} />
        <Button variant="ghost" onClick={() => setLogin(null)}>
          Retour aux comptes
        </Button>
      </div>
    );
  }

  return (
    <div className="accounts-panel">
      <div className="row wrap">
        <Button variant="primary" onClick={detect} disabled={detecting}>
          {detecting ? <Spinner /> : null} Rechercher mes comptes IA
        </Button>
        <Button onClick={() => add("claude")}>+ Compte Claude</Button>
        <Button onClick={() => add("codex")}>+ Compte ChatGPT</Button>
      </div>
      <p className="muted small">
        Beseem utilise vos abonnements Claude et ChatGPT. Chaque compte ajouté ici est isolé : ses identifiants restent
        séparés de ceux des autres comptes.
      </p>
      <RuntimeBanner />
      <ErrorNote error={error} />
      {list.length === 0 ? (
        <p className="empty">Aucun compte pour l'instant.</p>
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
      <h3>Comptes utilisés par « {workspace.name} »</h3>
      {list.length === 0 && <p className="muted small">Ajoutez d'abord un compte ci-dessus.</p>}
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
          <span>Modèle par défaut</span>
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
    <Dialog title="Comptes IA" onClose={onClose} wide>
      <AccountsPanel />
      {workspace && <WorkspaceAccounts workspace={workspace} />}
    </Dialog>
  );
}
