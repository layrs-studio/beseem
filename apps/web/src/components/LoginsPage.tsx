import type { SiteLogin, SiteLoginStatus } from "@beseem/contracts";
import { useMemo, useState } from "react";
import { t, type Key } from "../i18n/index.ts";
import { navigate } from "../router.ts";
import { store, useStore } from "../state/store.ts";
import { ConnectorsSection, ServicesSection } from "./ConnectorsSection.tsx";
import { SourcesSection } from "./SourcesSection.tsx";
import { Icon } from "./icons.tsx";
import { Button, Dialog, ErrorNote, errorMessage } from "./ui.tsx";

/** What the form sends. A secret left empty keeps the stored one; "" removes it. */
interface Draft {
  label: string;
  domain: string;
  workspaceIds: string[];
  username: string;
  password: string;
  totp: string;
  removeUsername: boolean;
  removeTotp: boolean;
}

async function saveLogin(login: SiteLogin | null, draft: Draft): Promise<SiteLogin> {
  return store.rpc.call("logins.save", {
    loginId: login?.id ?? null,
    label: draft.label,
    domain: draft.domain,
    workspaceIds: draft.workspaceIds,
    username: draft.removeUsername ? "" : draft.username || null,
    password: draft.password || null,
    totp: draft.removeTotp ? "" : draft.totp || null,
  });
}

export function LoginStatusPill({ status }: { status: SiteLoginStatus }) {
  return <span className={`status-pill status-${status}`}>{t(`logins.status.${status}` as Key)}</span>;
}

/**
 * The fields of a login. What is typed goes straight to Beseem's vault: it is never
 * shown again, never sent to the AI, and stored secrets are only marked as "kept".
 */
function LoginFields({
  login,
  draft,
  setDraft,
  siteEditable,
  showWorkspaces,
}: {
  login: SiteLogin | null;
  draft: Draft;
  setDraft: (d: Draft) => void;
  siteEditable: boolean;
  showWorkspaces: boolean;
}) {
  const workspaces = useStore((s) => s.workspaces);
  const [totpOpen, setTotpOpen] = useState(Boolean(login?.secrets.totp));
  const kept = login?.secrets;
  const update = (patch: Partial<Draft>) => setDraft({ ...draft, ...patch });
  return (
    <div className="stack">
      {siteEditable && (
        <div className="row wrap gap">
          <label className="field grow">
            <span className="field-label">{t("logins.label")}</span>
            <input className="input" value={draft.label} onChange={(e) => update({ label: e.target.value })} placeholder={t("logins.labelPlaceholder")} />
          </label>
          <label className="field grow">
            <span className="field-label">{t("logins.site")}</span>
            <input className="input" value={draft.domain} onChange={(e) => update({ domain: e.target.value })} placeholder="portail.exemple.fr" />
          </label>
        </div>
      )}
      <div className="row wrap gap">
        <label className="field grow">
          <span className="field-label">
            {t("logins.username")}
            {kept?.username && !draft.removeUsername && (
              <button type="button" className="link-btn small" onClick={() => update({ removeUsername: true, username: "" })}>
                {t("logins.forget")}
              </button>
            )}
          </span>
          <input
            className="input"
            autoComplete="off"
            value={draft.username}
            onChange={(e) => update({ username: e.target.value, removeUsername: false })}
            placeholder={kept?.username && !draft.removeUsername ? t("logins.kept") : t("logins.usernamePlaceholder")}
          />
        </label>
        <label className="field grow">
          <span className="field-label">{t("logins.password")}</span>
          <input
            className="input"
            type="password"
            autoComplete="new-password"
            value={draft.password}
            onChange={(e) => update({ password: e.target.value })}
            placeholder={kept?.password ? t("logins.kept") : ""}
          />
        </label>
      </div>
      {totpOpen ? (
        <label className="field">
          <span className="field-label">
            {t("logins.totp")}
            {kept?.totp && !draft.removeTotp && (
              <button type="button" className="link-btn small" onClick={() => update({ removeTotp: true, totp: "" })}>
                {t("logins.forget")}
              </button>
            )}
          </span>
          <input
            className="input"
            autoComplete="off"
            value={draft.totp}
            onChange={(e) => update({ totp: e.target.value, removeTotp: false })}
            placeholder={kept?.totp && !draft.removeTotp ? t("logins.kept") : "JBSW Y3DP EHPK 3PXP"}
          />
          <span className="muted small">{t("logins.totpHint")}</span>
        </label>
      ) : (
        <button type="button" className="link-btn small align-start" onClick={() => setTotpOpen(true)}>
          <Icon name="plus" size={13} /> {t("logins.totpAdd")}
        </button>
      )}
      {showWorkspaces && (
        <div className="field">
          <span className="field-label">{t("logins.workspaces")}</span>
          <div className="check-list">
            {Object.values(workspaces)
              .filter((w) => !w.archivedAt)
              .map((w) => (
                <label key={w.id}>
                  <input
                    type="checkbox"
                    checked={draft.workspaceIds.includes(w.id)}
                    onChange={(e) =>
                      update({ workspaceIds: e.target.checked ? [...draft.workspaceIds, w.id] : draft.workspaceIds.filter((id) => id !== w.id) })
                    }
                  />
                  {w.name}
                </label>
              ))}
          </div>
        </div>
      )}
      <p className="vault-note">
        <Icon name="lock" size={13} />
        {t("logins.privacy")}
      </p>
    </div>
  );
}

function emptyDraft(login: SiteLogin | null, workspaceId?: string): Draft {
  return {
    label: login?.label ?? "",
    domain: login?.domain ?? "",
    workspaceIds: login?.workspaceIds ?? (workspaceId ? [workspaceId] : []),
    username: "",
    password: "",
    totp: "",
    removeUsername: false,
    removeTotp: false,
  };
}

function LoginDialog({ login, workspaceId, onClose }: { login: SiteLogin | null; workspaceId: string; onClose: () => void }) {
  const [draft, setDraft] = useState(() => emptyDraft(login, workspaceId));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      await saveLogin(login, draft);
      onClose();
    } catch (e) {
      setError(errorMessage(e));
      setBusy(false);
    }
  };
  return (
    <Dialog title={login ? t("logins.editTitle", { label: login.label }) : t("logins.newTitle")} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <LoginFields login={login} draft={draft} setDraft={setDraft} siteEditable showWorkspaces />
        <ErrorNote error={error} />
        <div className="row end">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button type="submit" variant="primary" icon="lock" disabled={busy || !draft.domain.trim()}>
            {t("logins.save")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function RemoveDialog({ login, onClose }: { login: SiteLogin; onClose: () => void }) {
  const [error, setError] = useState<string | null>(null);
  return (
    <Dialog title={t("logins.deleteTitle", { label: login.label })} onClose={onClose}>
      <div className="stack">
        <p className="muted">{t("logins.deleteConfirm")}</p>
        <ErrorNote error={error} />
        <div className="row end">
          <Button variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="danger"
            icon="trash"
            onClick={() => store.rpc.call("logins.remove", { loginId: login.id }).then(onClose, (e) => setError(errorMessage(e)))}
          >
            {t("logins.delete")}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

function LoginCard({ login, index, onEdit, onRemove }: { login: SiteLogin; index: number; onEdit: () => void; onRemove: () => void }) {
  const workspaces = useStore((s) => s.workspaces);
  return (
    <article className="login-card" style={{ animationDelay: `${index * 50}ms` }}>
      <span className="login-mark">
        <Icon name="globe" size={18} />
      </span>
      <div className="stack tight grow">
        <div className="row gap wrap">
          <strong className="login-label">{login.label}</strong>
          <LoginStatusPill status={login.status} />
        </div>
        <span className="muted small">{login.domain}</span>
        <div className="row gap wrap small">
          {login.secrets.password && <span className="secret-chip">{t("logins.secret.password")}</span>}
          {login.secrets.totp && <span className="secret-chip">{t("logins.secret.totp")}</span>}
          {login.secrets.session && <span className="secret-chip">{t("logins.secret.session")}</span>}
          {login.workspaceIds.map((id) => workspaces[id] && <span key={id} className="workspace-chip">{workspaces[id].name}</span>)}
        </div>
      </div>
      <div className="row gap">
        <Button size="sm" icon={login.status === "ready" ? "pencil" : "lock"} onClick={onEdit}>
          {t(login.status === "ready" ? "logins.edit" : "logins.complete")}
        </Button>
        <button className="icon-btn" onClick={onRemove} title={t("logins.delete")} aria-label={t("logins.delete")}>
          <Icon name="trash" size={15} />
        </button>
      </div>
    </article>
  );
}

/** Logins to websites: kept in Beseem's vault, never shown to the AI. */
export function LoginsPage({ workspaceId }: { workspaceId: string }) {
  const logins = useStore((s) => s.siteLogins);
  const [editing, setEditing] = useState<SiteLogin | "new" | null>(null);
  const [removing, setRemoving] = useState<SiteLogin | null>(null);
  const list = useMemo(() => Object.values(logins).sort((a, b) => a.label.localeCompare(b.label)), [logins]);
  return (
    <div className="memory-page page">
      <div className="memory-inner">
        <div className="page-head">
          <span className="page-icon logins-icon">
            <Icon name="lock" size={22} />
          </span>
          <div className="stack tight grow">
            <h1>{t("logins.title")}</h1>
            <span className="muted">{t("logins.intro")}</span>
          </div>
          <Button variant="primary" icon="plus" onClick={() => setEditing("new")}>
            {t("logins.add")}
          </Button>
        </div>
        {list.length === 0 ? (
          <div className="empty-block">
            <Icon name="lock" size={26} />
            <strong>{t("logins.empty")}</strong>
            <span className="muted small">{t("logins.emptyHint")}</span>
          </div>
        ) : (
          <div className="stack">
            {list.map((login, index) => (
              <LoginCard key={login.id} login={login} index={index} onEdit={() => setEditing(login)} onRemove={() => setRemoving(login)} />
            ))}
          </div>
        )}
      </div>
      <div className="memory-inner connectors-block">
        <ServicesSection workspaceId={workspaceId} />
        <ConnectorsSection workspaceId={workspaceId} />
        <SourcesSection workspaceId={workspaceId} />
      </div>
      {editing && <LoginDialog login={editing === "new" ? null : editing} workspaceId={workspaceId} onClose={() => setEditing(null)} />}
      {removing && <RemoveDialog login={removing} onClose={() => setRemoving(null)} />}
    </div>
  );
}

/** In a conversation: the AI asked for a login. Filled here, it goes to the vault. */
export function LoginRequestCard({ loginId }: { loginId: string }) {
  const login = useStore((s) => s.siteLogins[loginId]);
  const [draft, setDraft] = useState(() => emptyDraft(login ?? null));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [reopened, setReopened] = useState(false);

  if (!login) {
    return (
      <div className="login-request done">
        <Icon name="lock" size={15} />
        <span className="muted">{t("logins.request.gone")}</span>
      </div>
    );
  }
  const asking = login.status === "requested" || login.status === "needs_attention" || reopened;
  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      await saveLogin(login, draft);
      setDraft(emptyDraft(login));
      setReopened(false);
    } catch (e) {
      setError(errorMessage(e));
    }
    setBusy(false);
  };
  return (
    <div className={`login-request ${asking ? "" : "done"}`}>
      <div className="row gap">
        <span className="login-mark small">
          <Icon name="lock" size={15} />
        </span>
        <div className="stack tight grow">
          <strong>{t("logins.request.title", { label: login.label })}</strong>
          <span className="muted small">{login.domain}</span>
        </div>
        <LoginStatusPill status={login.status} />
      </div>
      {login.reason && <p className="login-reason">{login.reason}</p>}
      {asking ? (
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <LoginFields login={login} draft={draft} setDraft={setDraft} siteEditable={false} showWorkspaces={false} />
          <ErrorNote error={error} />
          <div className="row end gap">
            {login.status === "requested" && (
              <Button type="button" variant="ghost" size="sm" onClick={() => store.rpc.call("logins.decline", { loginId }).catch((e) => setError(errorMessage(e)))}>
                {t("logins.decline")}
              </Button>
            )}
            <Button type="submit" variant="primary" size="sm" icon="lock" disabled={busy || (!draft.password && !login.secrets.password)}>
              {t("logins.save")}
            </Button>
          </div>
        </form>
      ) : (
        <div className="row gap between small">
          <span className="muted">{t(login.status === "ready" ? "logins.request.ready" : "logins.request.declined")}</span>
          {login.status === "declined" ? (
            <button className="link-btn small" onClick={() => setReopened(true)}>
              {t("logins.request.reconsider")}
            </button>
          ) : (
            <button className="link-btn small" onClick={() => navigate({ name: "logins" })}>
              {t("logins.manage")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
