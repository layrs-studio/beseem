import { useEffect, useMemo, useState } from "react";
import { SettingsDialog } from "./components/Accounts.tsx";
import { CatalogPage } from "./components/CatalogPage.tsx";
import { PendingConfirmations } from "./components/Confirmations.tsx";
import { LoginsPage } from "./components/LoginsPage.tsx";
import { MemoryPage } from "./components/MemoryPage.tsx";
import { NewView } from "./components/NewView.tsx";
import { Sidebar } from "./components/Sidebar.tsx";
import { Logo } from "./components/icons.tsx";
import { ViewScreen } from "./components/ViewScreen.tsx";
import { Welcome } from "./components/Welcome.tsx";
import { t } from "./i18n/index.ts";
import { navigate, useRoute } from "./router.ts";
import { useStore } from "./state/store.ts";

const WORKSPACE_KEY = "beseem.workspace";

function readSavedWorkspace(): string | null {
  try {
    return localStorage.getItem(WORKSPACE_KEY);
  } catch {
    return null;
  }
}

export function App() {
  const ready = useStore((s) => s.ready);
  const missingToken = useStore((s) => s.missingToken);
  const workspaces = useStore((s) => s.workspaces);
  const views = useStore((s) => s.views);
  const route = useRoute();
  const [selected, setSelected] = useState<string | null>(readSavedWorkspace);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const active = useMemo(
    () => Object.values(workspaces).filter((w) => !w.archivedAt).sort((a, b) => a.createdAt.localeCompare(b.createdAt)),
    [workspaces],
  );
  const routeView = route.name === "view" ? views[route.viewId] : undefined;
  const routeDeleted = !!routeView?.archivedAt;
  // The open view decides the workspace; otherwise the last one used.
  const workspace =
    (routeView && workspaces[routeView.workspaceId]) ??
    active.find((w) => w.id === selected) ??
    active[0] ??
    null;

  useEffect(() => {
    if (!workspace) return;
    try {
      localStorage.setItem(WORKSPACE_KEY, workspace.id);
    } catch {
      // storage unavailable: the choice is just not remembered
    }
  }, [workspace?.id]);

  useEffect(() => {
    // Home, or a view deleted (here or in another window): the workspace's start page.
    if (ready && workspace && (route.name === "home" || routeDeleted)) navigate({ name: "new" });
  }, [ready, workspace, route.name, routeDeleted]);

  if (missingToken && !ready) {
    return (
      <div className="center fill">
        <span className="muted">{t("app.missingToken")}</span>
      </div>
    );
  }

  if (!ready) {
    return (
      <div className="center fill splash">
        <Logo size={44} />
        <span className="muted">{t("app.connecting")}</span>
      </div>
    );
  }

  if (!workspace) return <Welcome onWorkspaceCreated={(id) => setSelected(id)} />;

  return (
    <div className="shell">
      <Sidebar
        workspace={workspace}
        route={route}
        onSelectWorkspace={(id) => {
          setSelected(id);
          navigate({ name: "new" });
        }}
        onOpenSettings={() => setSettingsOpen(true)}
      />
      <main className="main">
        {route.name === "view" && routeView && !routeDeleted ? (
          <ViewScreen key={route.viewId} viewId={route.viewId} />
        ) : route.name === "memory" ? (
          <MemoryPage key={workspace.id} workspace={workspace} />
        ) : route.name === "logins" ? (
          <LoginsPage workspaceId={workspace.id} />
        ) : route.name === "catalog" ? (
          <CatalogPage workspace={workspace} />
        ) : (
          <NewView key={workspace.id} workspace={workspace} onOpenSettings={() => setSettingsOpen(true)} />
        )}
      </main>
      {settingsOpen && <SettingsDialog workspace={workspace} onClose={() => setSettingsOpen(false)} />}
      <PendingConfirmations />
    </div>
  );
}
