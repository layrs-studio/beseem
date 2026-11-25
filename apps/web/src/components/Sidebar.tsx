import type { View, Workspace } from "@beseem/contracts";
import { useMemo, useState } from "react";
import { navigate, type Route } from "../router.ts";
import { newId, run, useStore } from "../state/store.ts";
import { Button, Dialog, ErrorNote, errorMessage } from "./ui.tsx";

const STATUS_HINT: Record<View["status"], string> = {
  idle: "",
  queued: "en attente",
  running: "l'IA travaille",
  error: "erreur",
};

function WorkspaceDialog({
  workspace,
  onClose,
  onCreated,
}: {
  workspace: Workspace | null;
  onClose: () => void;
  onCreated: (id: string) => void;
}) {
  const [name, setName] = useState(workspace?.name ?? "");
  const [error, setError] = useState<string | null>(null);
  const submit = async () => {
    setError(null);
    try {
      if (workspace) {
        await run({ type: "workspace.rename", commandId: newId("cmd"), workspaceId: workspace.id, name });
        onClose();
      } else {
        const workspaceId = newId("ws");
        await run({ type: "workspace.create", commandId: newId("cmd"), workspaceId, name });
        onCreated(workspaceId);
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <Dialog title={workspace ? "Renommer le workspace" : "Nouveau workspace"} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <p className="muted small">
          Un workspace regroupe les vues d'un grand sujet (« Travail », « Perso »…). Leurs données restent séparées.
        </p>
        <input className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder="Travail" />
        <ErrorNote error={error} />
        <div className="row end">
          <Button type="button" variant="ghost" onClick={onClose}>
            Annuler
          </Button>
          <Button type="submit" variant="primary" disabled={!name.trim()}>
            {workspace ? "Renommer" : "Créer"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

export function Sidebar({
  workspace,
  route,
  onSelectWorkspace,
  onOpenSettings,
}: {
  workspace: Workspace;
  route: Route;
  onSelectWorkspace: (id: string) => void;
  onOpenSettings: () => void;
}) {
  const workspaces = useStore((s) => s.workspaces);
  const views = useStore((s) => s.views);
  const accounts = useStore((s) => s.accounts);
  const connected = useStore((s) => s.connected);
  const [dialog, setDialog] = useState<"new" | "rename" | null>(null);

  const activeWorkspaces = useMemo(
    () => Object.values(workspaces).filter((w) => !w.archivedAt).sort((a, b) => a.createdAt.localeCompare(b.createdAt)),
    [workspaces],
  );
  const workspaceViews = useMemo(
    () =>
      Object.values(views)
        .filter((v) => v.workspaceId === workspace.id && !v.archivedAt)
        .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)),
    [views, workspace.id],
  );
  const usedAccounts = workspace.accountIds.map((id) => accounts[id]).filter((a) => a !== undefined);

  return (
    <aside className="sidebar">
      <div className="brand">
        <img src="/favicon.svg" alt="" width={20} height={20} />
        <span>Beseem</span>
        {!connected && <span className="offline" title="Connexion au serveur perdue">hors ligne</span>}
      </div>

      <div className="workspace-switch">
        <select
          value={workspace.id}
          aria-label="Workspace"
          onChange={(e) => {
            if (e.target.value === "__new") setDialog("new");
            else onSelectWorkspace(e.target.value);
          }}
        >
          {activeWorkspaces.map((w) => (
            <option key={w.id} value={w.id}>
              {w.name}
            </option>
          ))}
          <option value="__new">+ Nouveau workspace…</option>
        </select>
        <button className="icon-btn" title="Renommer le workspace" onClick={() => setDialog("rename")}>
          ✎
        </button>
      </div>

      <div className="side-section">
        <div className="side-title">Vues</div>
        <button
          className={`side-item new-view ${route.name === "new" ? "active" : ""}`}
          onClick={() => navigate({ name: "new" })}
        >
          + Nouvelle vue
        </button>
        {workspaceViews.length === 0 && <p className="muted small side-empty">Aucune vue pour l'instant.</p>}
        {workspaceViews.map((v) => (
          <button
            key={v.id}
            className={`side-item ${route.name === "view" && route.viewId === v.id ? "active" : ""}`}
            onClick={() => navigate({ name: "view", viewId: v.id })}
            title={v.need}
          >
            <span className={`dot dot-${v.status}`} />
            <span className="side-label">{v.title}</span>
            {STATUS_HINT[v.status] && <span className="side-hint">{STATUS_HINT[v.status]}</span>}
          </button>
        ))}
      </div>

      <div className="side-section">
        <div className="side-title">Tâches programmées</div>
        <p className="muted small side-empty">Bientôt : les vues pourront programmer des tâches.</p>
      </div>

      <div className="side-footer">
        <button className="side-item" onClick={onOpenSettings}>
          <span className="side-label">Comptes IA</span>
          <span className="side-hint">
            {usedAccounts.length === 0
              ? "aucun"
              : usedAccounts.every((a) => a.status === "ready")
                ? `${usedAccounts.length} connecté${usedAccounts.length > 1 ? "s" : ""}`
                : "à vérifier"}
          </span>
        </button>
      </div>

      {dialog && (
        <WorkspaceDialog
          workspace={dialog === "rename" ? workspace : null}
          onClose={() => setDialog(null)}
          onCreated={(id) => {
            setDialog(null);
            onSelectWorkspace(id);
          }}
        />
      )}
    </aside>
  );
}
