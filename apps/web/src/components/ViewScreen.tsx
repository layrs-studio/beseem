import type { Item, ModelSelection, PromptDock, Run, View, Workspace } from "@beseem/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { newId, run, store, useStore, type ViewData } from "../state/store.ts";
import { Canvas } from "./Canvas.tsx";
import { ModelPicker } from "./ModelPicker.tsx";
import { Button, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

const timeFormat = new Intl.DateTimeFormat("fr-FR", { dateStyle: "short", timeStyle: "short" });

function useViewData(viewId: string): ViewData | undefined {
  useEffect(() => {
    void store.loadView(viewId).catch(() => undefined);
    return () => store.closeView(viewId);
  }, [viewId]);
  return useStore((s) => s.viewData[viewId]);
}

function VersionMenu({ view, data }: { view: View; data: ViewData }) {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const versions = [...data.versions].reverse();
  if (versions.length === 0) return null;
  const restore = async (version: number) => {
    setError(null);
    try {
      await run({ type: "view.restoreVersion", commandId: newId("cmd"), viewId: view.id, version });
      setOpen(false);
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <div className="version-menu">
      <button className="chip" onClick={() => setOpen((o) => !o)} aria-expanded={open}>
        v{view.currentVersion}
        {view.currentVersion > 1 && (
          <span
            className="chip-action"
            role="button"
            tabIndex={0}
            title="Revenir à la version précédente"
            onClick={(e) => {
              e.stopPropagation();
              const previous = versions.find((v) => v.version < view.currentVersion);
              if (previous) void restore(previous.version);
            }}
          >
            ↶
          </span>
        )}
      </button>
      {open && (
        <div className="popover">
          <div className="side-title">Historique de la vue</div>
          <ul className="version-list">
            {versions.map((v) => (
              <li key={v.version} className={v.version === view.currentVersion ? "current" : ""}>
                <div>
                  <strong>v{v.version}</strong> {v.summary}
                  <div className="muted small">
                    {v.author === "ai" ? "par l'IA" : "par vous"} · {timeFormat.format(new Date(v.createdAt))}
                  </div>
                </div>
                {v.version !== view.currentVersion && (
                  <Button variant="ghost" onClick={() => restore(v.version)}>
                    Restaurer
                  </Button>
                )}
              </li>
            ))}
          </ul>
          <ErrorNote error={error} />
        </div>
      )}
    </div>
  );
}

function TimelineItem({ item }: { item: Item }) {
  switch (item.kind) {
    case "user_message":
      return <div className="msg msg-user">{item.text}</div>;
    case "assistant_message":
      return (
        <div className="msg msg-ai">
          {item.text}
          {item.streaming && <span className="caret" />}
        </div>
      );
    case "tool_call":
      return (
        <div className={`activity activity-${item.toolStatus ?? "completed"}`}>
          {item.toolStatus === "running" ? <Spinner /> : <span className="activity-icon">{item.toolStatus === "failed" ? "!" : "✓"}</span>}
          {item.text}
        </div>
      );
    case "view_change":
      return (
        <div className="activity activity-version">
          <span className="activity-icon">✦</span> Version {item.version} : {item.text}
        </div>
      );
    case "error":
      return <div className="msg msg-error">{item.text}</div>;
  }
}

function Timeline({ items }: { items: Item[] }) {
  const end = useRef<HTMLDivElement>(null);
  const last = items.at(-1);
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [items.length, last?.text]);
  return (
    <div className="timeline">
      {items.map((item) => (
        <TimelineItem key={item.id} item={item} />
      ))}
      <div ref={end} />
    </div>
  );
}

function PromptBox({
  view,
  workspace,
  items,
  activeRun,
  dock,
}: {
  view: View;
  workspace: Workspace;
  items: Item[];
  activeRun: Run | undefined;
  dock: PromptDock;
}) {
  const [text, setText] = useState("");
  const [model, setModel] = useState<ModelSelection | null>(view.modelSelection);
  const [error, setError] = useState<string | null>(null);
  const [showHistory, setShowHistory] = useState(dock === "right");
  // Follow the view's model when it really changes (not on every view update).
  const viewAccount = view.modelSelection?.accountId;
  const viewModel = view.modelSelection?.model;
  useEffect(() => setModel(view.modelSelection), [viewAccount, viewModel]); // eslint-disable-line react-hooks/exhaustive-deps

  const send = async () => {
    const value = text.trim();
    if (!value) return;
    setError(null);
    setText("");
    try {
      await run({
        type: "view.sendMessage",
        commandId: newId("cmd"),
        viewId: view.id,
        runId: newId("run"),
        text: value,
        modelSelection: model,
      });
    } catch (e) {
      setText(value);
      setError(errorMessage(e));
    }
  };

  const stop = async () => {
    if (!activeRun) return;
    try {
      await run({ type: "run.interrupt", commandId: newId("cmd"), runId: activeRun.id });
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  const history = dock === "right" || showHistory;
  return (
    <div className={`prompt-box dock-${dock}`}>
      {dock === "right" && <div className="side-title">Discussion de la vue</div>}
      {history && <Timeline items={items} />}
      <form
        className="prompt-form"
        onSubmit={(e) => {
          e.preventDefault();
          void send();
        }}
      >
        <textarea
          className="prompt-input"
          rows={dock === "top" ? 1 : 2}
          value={text}
          placeholder="Demandez une modification de la vue ou une action…"
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void send();
            }
          }}
        />
        <div className="prompt-bar">
          <ModelPicker workspace={workspace} value={model} onChange={setModel} compact />
          {dock !== "right" && (
            <button type="button" className="link-btn small" onClick={() => setShowHistory((s) => !s)}>
              {showHistory ? "Masquer la discussion" : `Discussion (${items.length})`}
            </button>
          )}
          <span className="grow" />
          {activeRun && (
            <span className="muted small row">
              <Spinner /> {activeRun.status === "queued" ? "En attente…" : "L'IA travaille…"}
            </span>
          )}
          {activeRun ? (
            <button type="button" className="send-btn stop" onClick={stop} title="Arrêter">
              ■
            </button>
          ) : null}
          <button type="submit" className="send-btn" disabled={!text.trim()} title="Envoyer">
            ↑
          </button>
        </div>
      </form>
      <ErrorNote error={error} />
    </div>
  );
}

export function ViewScreen({ viewId }: { viewId: string }) {
  const view = useStore((s) => s.views[viewId]);
  const workspace = useStore((s) => (view ? s.workspaces[view.workspaceId] : undefined));
  const runs = useStore((s) => s.runs);
  const data = useViewData(viewId);
  const [expanded, setExpanded] = useState(false);

  const items = useMemo(
    () => (data ? Object.values(data.items).sort((a, b) => a.createdAt.localeCompare(b.createdAt)) : []),
    [data],
  );
  const activeRun = useMemo(
    () =>
      Object.values(runs)
        .filter((r) => r.viewId === viewId && (r.status === "running" || r.status === "queued"))
        .sort((a, b) => a.createdAt.localeCompare(b.createdAt))[0],
    [runs, viewId],
  );

  if (!view || !workspace) return <div className="center muted">Vue introuvable.</div>;
  if (!data) {
    return (
      <div className="center">
        <Spinner />
      </div>
    );
  }

  const dock: PromptDock = view.layout.promptDock === "collapsed" && expanded ? "bottom" : view.layout.promptDock;
  const lastError = [...items].reverse().find((i) => i.kind === "error");

  return (
    <div className={`view-screen dock-${dock}`}>
      <header className="view-head">
        <div className="view-titles">
          <h1>{view.title}</h1>
          <p className="muted small need" title={view.need}>
            Né de : « {view.need} »
          </p>
        </div>
        <VersionMenu view={view} data={data} />
      </header>
      <div className="view-body">
        <div className="canvas-wrap">
          {data.html ? (
            <Canvas viewId={view.id} html={data.html} />
          ) : (
            <div className="canvas-empty">
              {activeRun ? (
                <>
                  <Spinner />
                  <p>L'IA construit votre vue…</p>
                </>
              ) : lastError ? (
                <p className="error-note">{lastError.text}</p>
              ) : (
                <p className="muted">Cette vue est vide. Décrivez ce que vous voulez y voir.</p>
              )}
            </div>
          )}
          {dock === "collapsed" ? (
            <button className="prompt-fab" onClick={() => setExpanded(true)} title="Demander à l'IA">
              ✦
            </button>
          ) : (
            dock !== "right" && (
              <PromptBox view={view} workspace={workspace} items={items} activeRun={activeRun} dock={dock} />
            )
          )}
        </div>
        {dock === "right" && (
          <PromptBox view={view} workspace={workspace} items={items} activeRun={activeRun} dock="right" />
        )}
      </div>
    </div>
  );
}
