import type { Item, ModelSelection, PromptDock, Run, View, ViewVersionInfo, Workspace } from "@beseem/contracts";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { dateTimeFormat, isKey, t, tm } from "../i18n/index.ts";
import { newId, run, store, useStore, type ViewData } from "../state/store.ts";
import { Canvas } from "./Canvas.tsx";
import { Avatar, Icon } from "./icons.tsx";
import { ServiceRequestCard } from "./GoogleConnect.tsx";
import { LoginRequestCard } from "./LoginsPage.tsx";
import { ModelPicker } from "./ModelPicker.tsx";
import { ViewSettings } from "./ViewSettings.tsx";
import { Button, Dialog, ErrorNote, IconButton, Spinner, Thinking, errorMessage } from "./ui.tsx";

/** "X.Y" of a version; versions saved before labels existed read as "N.0". */
function versionLabel(v: Pick<ViewVersionInfo, "version" | "major" | "minor">): string {
  return v.major > 0 ? `${v.major}.${v.minor}` : `${v.version}.0`;
}

/** The label of version `n` (the internal sequence number) among a view's versions. */
function labelOf(versions: ViewVersionInfo[] | undefined, n: number): string {
  const found = versions?.find((v) => v.version === n);
  return found ? versionLabel(found) : `${n}.0`;
}

function versionSummary(v: ViewVersionInfo, versions: ViewVersionInfo[]): string {
  if (v.restoredFrom !== null) return t("version.restored", { version: labelOf(versions, v.restoredFrom) });
  if (!v.summary && v.author === "system") return t("version.imported");
  return v.summary || t("version.updated");
}

/** Saves a JSON file in the user's downloads. */
function downloadJson(filename: string, data: unknown) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: "application/json" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function fileName(title: string) {
  const base = title.normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/[^a-zA-Z0-9]+/g, "-").replace(/^-|-$/g, "").toLowerCase();
  return `${base || "vue"}.beseem.json`;
}

/** Export as a file, with or without the view's data, or copy the JSON. */
function ExportDialog({ view, onClose }: { view: View; onClose: () => void }) {
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const act = async (withData: boolean, copy = false) => {
    setError(null);
    try {
      const exported = await store.rpc.call("view.export", { viewId: view.id, withData });
      if (copy) {
        await navigator.clipboard.writeText(JSON.stringify(exported, null, 2));
        setDone(t("export.copied"));
      } else {
        downloadJson(fileName(view.title), exported);
        setDone(t("export.saved"));
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <Dialog title={t("export.title", { view: view.title })} onClose={onClose}>
      <div className="stack">
        <p className="muted small">{t("export.help")}</p>
        <button className="export-choice" onClick={() => void act(false)}>
          <span className="example-icon"><Icon name="layout" size={16} /></span>
          <span className="stack tight">
            <strong>{t("export.template")}</strong>
            <span className="muted small">{t("export.templateHint")}</span>
          </span>
        </button>
        <button className="export-choice" onClick={() => void act(true)}>
          <span className="example-icon"><Icon name="download" size={16} /></span>
          <span className="stack tight">
            <strong>{t("export.withData")}</strong>
            <span className="muted small">{t("export.withDataHint")}</span>
          </span>
        </button>
        <div className="row between">
          <button className="link-btn small" onClick={() => void act(true, true)}>
            <Icon name="copy" size={14} /> {t("export.copy")}
          </button>
          {done && <span className="success-note small">{done}</span>}
        </div>
        <ErrorNote error={error} />
      </div>
    </Dialog>
  );
}

function toolLabel(name: string | null): string {
  const key = `tool.${name ?? ""}`;
  return isKey(key) ? t(key) : (name ?? "");
}

function useViewData(viewId: string): ViewData | undefined {
  useEffect(() => {
    void store.loadView(viewId).catch(() => undefined);
    return () => store.closeView(viewId);
  }, [viewId]);
  return useStore((s) => s.viewData[viewId]);
}

/** Grows a textarea with its text, up to the max-height set in CSS. */
export function useAutoGrow(value: string) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [value]);
  return ref;
}

function VersionMenu({ view, data }: { view: View; data: ViewData }) {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const versions = [...data.versions].reverse();
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [open]);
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
  const previous = versions.find((v) => v.version < view.currentVersion);
  return (
    <div className="version-menu" ref={root}>
      {previous && <IconButton icon="undo" label={t("version.previous")} onClick={() => void restore(previous.version)} />}
      <button className="chip" onClick={() => setOpen((o) => !o)} aria-expanded={open}>
        <Icon name="history" size={14} />
        {t("version.short", { version: labelOf(data.versions, view.currentVersion) })}
      </button>
      {open && (
        <div className="popover">
          <div className="side-title">{t("version.history")}</div>
          <ul className="version-list">
            {versions.map((v) => (
              <li key={v.version} className={v.version === view.currentVersion ? "current" : ""}>
                <div className="grow">
                  <span className="version-number">v{versionLabel(v)}</span> {versionSummary(v, data.versions)}
                  <div className="muted small">
                    {t(v.author === "ai" ? "version.byAi" : "version.byYou")} · {dateTimeFormat.format(new Date(v.createdAt))}
                  </div>
                </div>
                {v.version !== view.currentVersion && (
                  <Button variant="ghost" size="sm" onClick={() => restore(v.version)}>
                    {t("version.restore")}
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

/** Restores saved before labels existed name the version by its number: show its label. */
function restoredMessage(message: NonNullable<Item["message"]>, versions: ViewVersionInfo[] | undefined): NonNullable<Item["message"]> {
  const n = message.params.version;
  if (message.key !== "version.restored" || !n || !/^\d+$/.test(n)) return message;
  return { ...message, params: { ...message.params, version: labelOf(versions, Number(n)) } };
}

/** How a message sent during a turn will be read: by the running turn, or after it. */
type Pending = Record<string, "steer" | "queue">;

function TimelineItem({ item, pending, versions }: { item: Item; pending?: Pending[string]; versions?: ViewVersionInfo[] }) {
  switch (item.kind) {
    case "user_message":
      // A turn Beseem started by itself (repairing a connector): a note, not a bubble.
      if (item.message)
        return (
          <div className="activity activity-repair">
            <span className="activity-icon">
              <Icon name="refresh" size={11} />
            </span>
            {tm(item.message)}
          </div>
        );
      return (
        <div className={`msg msg-user ${pending ? "pending" : ""}`}>
          {item.text}
          {pending && <span className="msg-note">{t(pending === "steer" ? "prompt.willSteer" : "prompt.willQueue")}</span>}
        </div>
      );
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
          {item.toolStatus === "running" ? (
            <Spinner />
          ) : (
            <span className="activity-icon">
              <Icon name={item.toolStatus === "failed" ? "x" : "check"} size={12} />
            </span>
          )}
          {toolLabel(item.toolName)}
        </div>
      );
    case "view_change":
      return (
        <div className="activity activity-version">
          <span className="activity-icon">
            <Icon name="panes" size={11} />
          </span>
          {item.message
            ? tm(restoredMessage(item.message, versions))
            : t("timeline.version", { version: labelOf(versions, item.version ?? 0), summary: item.text || t("version.updated") })}
        </div>
      );
    case "error":
      return <div className="msg msg-error">{item.message ? tm(item.message) : item.text}</div>;
    case "login_request":
      return <LoginRequestCard loginId={item.message?.params.loginId ?? ""} />;
    case "service_request":
      return <ServiceRequestCard item={item} />;
  }
}

function Timeline({ items, pending = {} }: { items: Item[]; pending?: Pending }) {
  const viewId = items[0]?.viewId ?? "";
  const versions = useStore((s) => s.viewData[viewId]?.versions);
  const end = useRef<HTMLDivElement>(null);
  const last = items.at(-1);
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end", behavior: "smooth" });
  }, [items.length, last?.text]);
  return (
    <div className="timeline">
      {items.map((item) => (
        <TimelineItem
          key={item.id}
          item={item}
          versions={versions}
          pending={item.kind === "user_message" ? pending[item.runId] : undefined}
        />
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
  const input = useAutoGrow(text);
  const runs = useStore((s) => s.runs);
  // Messages sent during a turn join it (same model only); otherwise they wait for the
  // turn to end.
  const pending = useMemo(() => {
    const mine = Object.values(runs).filter((r) => r.viewId === view.id && r.kind !== "task");
    const running = mine.find((r) => r.status === "running");
    const out: Pending = {};
    for (const r of mine.filter((r) => r.status === "queued")) {
      const same =
        running &&
        running.modelSelection.accountId === r.modelSelection.accountId &&
        running.modelSelection.model === r.modelSelection.model;
      out[r.id] = same ? "steer" : "queue";
    }
    return out;
  }, [runs, view.id]);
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
  // The floating conversation closes with Escape, like any popover.
  useEffect(() => {
    if (dock === "right" || !showHistory) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setShowHistory(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dock, showHistory]);
  return (
    <div className={`prompt-box dock-${dock}`}>
      {dock === "right" && (
        <div className="side-title">
          <Icon name="chat" size={13} /> {t("view.conversation")}
        </div>
      )}
      {history &&
        (dock === "right" ? (
          <Timeline items={items} pending={pending} />
        ) : (
          <div className={`timeline-panel ${dock === "top" ? "below" : ""}`}>
            <Timeline items={items} pending={pending} />
          </div>
        ))}
      <form
        className="prompt-form"
        onSubmit={(e) => {
          e.preventDefault();
          void send();
        }}
      >
        <textarea
          ref={input}
          className="prompt-input"
          rows={1}
          value={text}
          placeholder={t("prompt.placeholder")}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void send();
            }
          }}
        />
        <div className="prompt-bar">
          <ModelPicker workspace={workspace} value={model} onChange={setModel} compact up={dock !== "top"} />
          {dock !== "right" && items.length > 0 && (
            <button type="button" className="link-btn small" onClick={() => setShowHistory((s) => !s)}>
              <Icon name="chat" size={14} />
              {showHistory ? t("prompt.hideConversation") : t("prompt.showConversation", { count: items.length })}
            </button>
          )}
          <span className="grow" />
          {activeRun && (
            <span className="working">
              <Thinking />
              <span>{t(activeRun.status === "queued" ? "prompt.queued" : "prompt.working")}</span>
            </span>
          )}
          {activeRun && (
            <button type="button" className="send-btn stop" onClick={stop} title={t("prompt.stop")} aria-label={t("prompt.stop")}>
              <Icon name="stop" size={14} />
            </button>
          )}
          <button type="submit" className="send-btn" disabled={!text.trim()} title={t("prompt.send")} aria-label={t("prompt.send")}>
            <Icon name="arrowUp" size={17} />
          </button>
        </div>
      </form>
      <ErrorNote error={error} />
    </div>
  );
}

/** While the first version is being built: a canvas sketching itself. */
function Building() {
  return (
    <div className="canvas-empty">
      <div className="building" aria-hidden="true">
        <i />
        <i />
        <i />
        <i />
        <i />
        <i />
        <i />
      </div>
      <p className="building-title">{t("view.building")}</p>
      <p className="muted small">{t("view.buildingHint")}</p>
    </div>
  );
}

export function ViewScreen({ viewId }: { viewId: string }) {
  const view = useStore((s) => s.views[viewId]);
  const workspace = useStore((s) => (view ? s.workspaces[view.workspaceId] : undefined));
  const runs = useStore((s) => s.runs);
  const data = useViewData(viewId);
  const [expanded, setExpanded] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);

  const items = useMemo(
    () => (data ? Object.values(data.items).sort((a, b) => a.createdAt.localeCompare(b.createdAt)) : []),
    [data],
  );
  const activeRun = useMemo(
    () =>
      Object.values(runs)
        .filter((r) => r.viewId === viewId && r.kind !== "task" && (r.status === "running" || r.status === "queued"))
        .sort((a, b) => a.createdAt.localeCompare(b.createdAt))[0],
    [runs, viewId],
  );

  if (!view || !workspace) return <div className="center muted">{t("view.notFound")}</div>;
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
    <div className={`view-screen dock-${dock} page`}>
      <header className="view-head">
        <div className="view-titles">
          <Avatar id={view.id} label={view.title} size={34} />
          <div className="stack tight grow">
            <h1>{view.title}</h1>
            <p className="muted small need" title={view.need}>
              {t("view.bornFrom", { need: view.need })}
            </p>
          </div>
        </div>
        <div className="view-actions">
          <VersionMenu view={view} data={data} />
          {view.currentVersion > 0 && <IconButton icon="download" label={t("export.open")} onClick={() => setExportOpen(true)} />}
          <button className="chip" onClick={() => setSettingsOpen(true)} title={t("viewSettings.open")}>
            <Icon name="sliders" size={14} />
            {t("viewSettings.button")}
            {view.tasks.length > 0 && <span className="badge ai">{view.tasks.length}</span>}
          </button>
        </div>
      </header>
      {settingsOpen && <ViewSettings view={view} workspace={workspace} onClose={() => setSettingsOpen(false)} />}
      {exportOpen && <ExportDialog view={view} onClose={() => setExportOpen(false)} />}
      <div className="view-body">
        <div className="canvas-wrap">
          <div className={`canvas-frame ${activeRun && data.html ? "updating" : ""}`}>
            {data.html ? (
              <Canvas viewId={view.id} html={data.html} />
            ) : activeRun ? (
              <Building />
            ) : (
              <div className="canvas-empty">
                {lastError ? (
                  <p className="error-note">{lastError.message ? tm(lastError.message) : lastError.text}</p>
                ) : (
                  <p className="muted">{t("view.empty")}</p>
                )}
              </div>
            )}
          </div>
          {dock === "collapsed" ? (
            <button className="prompt-fab" onClick={() => setExpanded(true)} title={t("view.askAi")} aria-label={t("view.askAi")}>
              <Icon name="chat" size={22} />
            </button>
          ) : (
            dock !== "right" && <PromptBox view={view} workspace={workspace} items={items} activeRun={activeRun} dock={dock} />
          )}
        </div>
        {dock === "right" && <PromptBox view={view} workspace={workspace} items={items} activeRun={activeRun} dock="right" />}
      </div>
    </div>
  );
}
