import { buildCanvasDocument, type CatalogEntry, type ViewExport, type Workspace } from "@beseem/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { t, type Key } from "../i18n/index.ts";
import { navigate } from "../router.ts";
import { newId, run, store } from "../state/store.ts";
import { FONT_FACES } from "./Canvas.tsx";
import { Icon, type IconName } from "./icons.tsx";
import { Button, ErrorNote, Spinner, Tabs, errorMessage } from "./ui.tsx";

const CATEGORIES: { id: string; icon: IconName; color: string }[] = [
  { id: "hr", icon: "users", color: "sage" },
  { id: "finance", icon: "receipt", color: "honey" },
  { id: "management", icon: "layout", color: "sky" },
  { id: "assistant", icon: "calendar", color: "rose" },
  { id: "other", icon: "panes", color: "teal" },
];

/**
 * A live, scaled-down rendering of an exported view. Its canvas reads the exported data
 * through a bridge that answers from the file; nothing it does is saved.
 */
export function ViewThumbnail({ exported }: { exported: ViewExport }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const nonce = useMemo(() => crypto.randomUUID(), []);
  const doc = useMemo(() => buildCanvasDocument(exported.view.html, nonce, FONT_FACES), [exported, nonce]);
  const [ready, setReady] = useState(false);
  useEffect(() => {
    const data = new Map((exported.store ?? []).map((e) => [e.key, e.value]));
    const onMessage = (event: MessageEvent) => {
      if (event.source !== frame.current?.contentWindow) return;
      const message = event.data as { beseem?: number; nonce?: string; id?: number; method?: string; params?: { key?: string } };
      if (message?.beseem !== 1 || message.nonce !== nonce || typeof message.id !== "number") return;
      let result: unknown = null;
      if (message.method === "store.get") result = data.get(String(message.params?.key)) ?? null;
      if (message.method === "store.list") result = [...data].map(([key, value]) => ({ key, value, updatedAt: exported.exportedAt }));
      frame.current?.contentWindow?.postMessage({ beseem: 1, nonce, id: message.id, ok: true, result }, "*");
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [exported, nonce]);
  return (
    <div className="thumb" aria-hidden="true">
      <iframe
        ref={frame}
        className={`thumb-frame ${ready ? "ready" : ""}`}
        sandbox="allow-scripts"
        srcDoc={doc}
        tabIndex={-1}
        title=""
        onLoad={() => setReady(true)}
      />
    </div>
  );
}

/** Reads a dropped or chosen `.json` file as a view export. */
async function readExport(file: File): Promise<ViewExport> {
  const parsed = JSON.parse(await file.text()) as ViewExport;
  if (parsed?.format !== "beseem.view" || !parsed.view?.html) throw new Error(t("catalog.notAView"));
  return parsed;
}

export async function importView(workspace: Workspace, exported: ViewExport, withData: boolean): Promise<void> {
  const viewId = newId("view");
  await run({ type: "view.import", commandId: newId("cmd"), viewId, workspaceId: workspace.id, export: exported, withData });
  navigate({ name: "view", viewId });
}

function PresetCard({ entry, workspace, index }: { entry: CatalogEntry; workspace: Workspace; index: number }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const category = CATEGORIES.find((c) => c.id === entry.export.meta?.category) ?? CATEGORIES.at(-1)!;
  const use = async () => {
    setBusy(true);
    setError(null);
    try {
      await importView(workspace, entry.export, true);
    } catch (e) {
      setError(errorMessage(e));
      setBusy(false);
    }
  };
  return (
    <article className="preset" style={{ animationDelay: `${index * 60}ms`, ["--c" as string]: `var(--${category.color})`, ["--c-soft" as string]: `var(--${category.color}-soft)` }}>
      <button className="preset-preview" onClick={use} disabled={busy} aria-label={t("catalog.use", { title: entry.export.view.title })}>
        <ViewThumbnail exported={entry.export} />
      </button>
      <div className="preset-body">
        <span className="preset-category">
          <Icon name={category.icon} size={13} /> {t(`catalog.category.${category.id}` as Key)}
        </span>
        <h3>{entry.export.view.title}</h3>
        <p className="muted small">{entry.export.meta?.description || entry.export.view.need}</p>
        <div className="row between">
          <span className="muted small">
            {entry.export.view.tasks.length > 0 ? t("catalog.tasks", { count: entry.export.view.tasks.length }) : ""}
          </span>
          <Button variant="primary" size="sm" onClick={use} disabled={busy}>
            {busy ? <Spinner /> : <Icon name="plus" size={14} />}
            {t("catalog.useShort")}
          </Button>
        </div>
        <ErrorNote error={error} />
      </div>
    </article>
  );
}

/** Ready-made views to start from, and importing a view from a file. */
export function CatalogPage({ workspace }: { workspace: Workspace }) {
  const [entries, setEntries] = useState<CatalogEntry[] | null>(null);
  const [filter, setFilter] = useState("all");
  const [error, setError] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    store.rpc.call("catalog.list", {}).then(setEntries, (e) => setError(errorMessage(e)));
  }, []);

  const importFile = async (file: File | undefined) => {
    if (!file) return;
    setError(null);
    try {
      const exported = await readExport(file);
      await importView(workspace, exported, true);
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  const present = new Set((entries ?? []).map((e) => e.export.meta?.category ?? "other"));
  const tabs = [{ id: "all", label: t("catalog.category.all") }, ...CATEGORIES.filter((c) => present.has(c.id)).map((c) => ({ id: c.id, label: t(`catalog.category.${c.id}` as Key) }))];
  const shown = (entries ?? []).filter((e) => filter === "all" || (e.export.meta?.category ?? "other") === filter);

  return (
    <div
      className={`memory-page page ${dragging ? "dropping" : ""}`}
      onDragOver={(e) => {
        e.preventDefault();
        setDragging(true);
      }}
      onDragLeave={() => setDragging(false)}
      onDrop={(e) => {
        e.preventDefault();
        setDragging(false);
        void importFile(e.dataTransfer.files[0]);
      }}
    >
      <div className="memory-inner">
        <div className="page-head">
          <span className="page-icon catalog-icon">
            <Icon name="book" size={22} />
          </span>
          <div className="stack tight grow">
            <h1>{t("catalog.title")}</h1>
            <span className="muted">{t("catalog.intro")}</span>
          </div>
          <input ref={input} type="file" accept=".json,application/json" hidden onChange={(e) => void importFile(e.target.files?.[0])} />
          <Button icon="upload" onClick={() => input.current?.click()}>
            {t("catalog.import")}
          </Button>
        </div>
        <ErrorNote error={error} />
        {entries === null ? (
          <div className="center">
            <Spinner />
          </div>
        ) : (
          <>
            <Tabs tabs={tabs} value={filter} onChange={setFilter} />
            <div className="preset-grid" key={filter}>
              {shown.map((entry, index) => (
                <PresetCard key={entry.id} entry={entry} workspace={workspace} index={index} />
              ))}
            </div>
            <p className="muted small drop-hint">
              <Icon name="upload" size={13} /> {t("catalog.dropHint")}
            </p>
          </>
        )}
      </div>
    </div>
  );
}
