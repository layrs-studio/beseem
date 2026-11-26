import type { Workspace } from "@beseem/contracts";
import { useMemo, useState } from "react";
import { t, tn } from "../i18n/index.ts";
import { navigate, type Route } from "../router.ts";
import { newId, run, useStore } from "../state/store.ts";
import { Avatar, Icon, Logo } from "./icons.tsx";
import { Button, Dialog, ErrorNote, IconButton, Select, errorMessage } from "./ui.tsx";
import { pendingOf } from "./ConnectorsSection.tsx";
import { triggerLabel } from "./ViewSettings.tsx";

const NEW_WORKSPACE = "__new";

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
    <Dialog title={t(workspace ? "workspace.renameTitle" : "workspace.newTitle")} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <p className="muted small">{t("workspace.help")}</p>
        <input className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder={t("workspace.defaultName")} />
        <ErrorNote error={error} />
        <div className="row end">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button type="submit" variant="primary" disabled={!name.trim()}>
            {t(workspace ? "common.rename" : "common.create")}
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
  const siteLogins = useStore((s) => s.siteLogins);
  const connectors = useStore((s) => s.connectors);
  const waitingLogins =
    Object.values(siteLogins).filter((l) => l.workspaceIds.includes(workspace.id) && (l.status === "requested" || l.status === "needs_attention")).length +
    Object.values(connectors).filter((c) => {
      if (c.workspaceId !== workspace.id || c.paused) return false;
      if (c.service?.needsReconnect) return true;
      const domain = c.loginId ? siteLogins[c.loginId]?.domain : undefined;
      const { hosts, writes } = pendingOf(c, domain);
      return hosts.length + writes.length > 0;
    }).length;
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
  const scheduled = workspaceViews.flatMap((v) =>
    v.tasks.filter((task) => task.enabled && task.trigger.kind !== "manual").map((task) => ({ view: v, task })),
  );
  const usedAccounts = workspace.accountIds.map((id) => accounts[id]).filter((a) => a !== undefined);
  const accountsHint =
    usedAccounts.length === 0
      ? t("sidebar.accountsNone")
      : usedAccounts.every((a) => a.status === "ready")
        ? tn("sidebar.accountsConnected", usedAccounts.length)
        : t("sidebar.accountsToCheck");

  return (
    <aside className="sidebar">
      <div className="brand">
        <Logo size={28} />
        <span>Beseem</span>
        {!connected && (
          <span className="offline" title={t("sidebar.offlineHint")}>
            <Icon name="wifiOff" size={12} /> {t("sidebar.offline")}
          </span>
        )}
      </div>

      <div className="workspace-switch">
        <Select
          label={t("sidebar.workspace")}
          icon="folder"
          value={workspace.id}
          options={[
            ...activeWorkspaces.map((w) => ({ value: w.id, label: w.name, group: t("sidebar.workspaces") })),
            { value: NEW_WORKSPACE, label: t("sidebar.newWorkspace") },
          ]}
          onChange={(id) => (id === NEW_WORKSPACE ? setDialog("new") : onSelectWorkspace(id))}
        />
        <IconButton icon="pencil" label={t("workspace.renameTitle")} onClick={() => setDialog("rename")} />
      </div>

      <Button variant="primary" icon="plus" className="new-view-btn" onClick={() => navigate({ name: "new" })}>
        {t("sidebar.newView")}
      </Button>

      <div className="side-section">
        <div className="side-title">
          <Icon name="layout" size={12} /> {t("sidebar.views")}
        </div>
        {workspaceViews.length === 0 && <p className="muted small side-empty">{t("sidebar.noViews")}</p>}
        {workspaceViews.map((v) => (
          <button
            key={v.id}
            className={`side-item ${route.name === "view" && route.viewId === v.id ? "active" : ""}`}
            onClick={() => navigate({ name: "view", viewId: v.id })}
            title={v.need}
          >
            <span className="avatar-wrap">
              <Avatar id={v.id} label={v.title} />
            </span>
            <span className="side-label">{v.title}</span>
            {v.status !== "idle" && <span className={`dot-status status-${v.status}`} title={t(`viewStatus.${v.status}`)} />}
          </button>
        ))}
      </div>

      {scheduled.length > 0 && (
        <div className="side-section">
          <div className="side-title">
            <Icon name="clock" size={12} /> {t("sidebar.scheduled")}
          </div>
          {scheduled.map(({ view: v, task }) => (
            <button key={`${v.id}:${task.id}`} className="side-item" onClick={() => navigate({ name: "view", viewId: v.id })} title={`${v.title} · ${task.label}`}>
              <Icon name="clock" size={15} />
              <span className="side-label">{task.label}</span>
              <span className="side-hint">{triggerLabel(task.trigger)}</span>
            </button>
          ))}
        </div>
      )}

      <div className="side-footer">
        <button className={`side-item ${route.name === "catalog" ? "active" : ""}`} onClick={() => navigate({ name: "catalog" })}>
          <Icon name="book" size={17} />
          <span className="side-label">{t("sidebar.catalog")}</span>
        </button>
        <button className={`side-item ${route.name === "logins" ? "active" : ""}`} onClick={() => navigate({ name: "logins" })}>
          <Icon name="lock" size={17} />
          <span className="side-label">{t("sidebar.logins")}</span>
          {waitingLogins > 0 && <span className="side-hint">{tn("sidebar.loginsWaiting", waitingLogins)}</span>}
        </button>
        <button className={`side-item ${route.name === "memory" ? "active" : ""}`} onClick={() => navigate({ name: "memory" })}>
          <Icon name="memory" size={17} />
          <span className="side-label">{t("sidebar.memory")}</span>
        </button>
        <button className="side-item" onClick={onOpenSettings}>
          <Icon name="users" size={17} />
          <span className="side-label">{t("sidebar.accounts")}</span>
          <span className="side-hint">{accountsHint}</span>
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
