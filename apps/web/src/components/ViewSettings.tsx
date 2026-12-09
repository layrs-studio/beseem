import type { ActionImpl, Connector, Run, TaskDefinition, TaskTrigger, View, ViewTask, Workspace } from "@beseem/contracts";
import { useEffect, useState } from "react";
import { dateTimeFormat, isKey, t, tm, tn, type Key } from "../i18n/index.ts";
import { newId, run, store, useStore } from "../state/store.ts";
import { TaskModelPicker } from "./ModelPicker.tsx";
import { Button, Dialog, ErrorNote, Select, Spinner, Tabs, errorMessage } from "./ui.tsx";

type Tab = "tasks" | "actions" | "links" | "data";

export function triggerLabel(trigger: TaskTrigger): string {
  switch (trigger.kind) {
    case "manual":
      return t("trigger.manual");
    case "interval":
      return trigger.minutes % 60 === 0
        ? tn("trigger.everyHours", trigger.minutes / 60)
        : t("trigger.everyMinutes", { minutes: trigger.minutes });
    case "daily":
      return t("trigger.daily", { time: trigger.time });
    case "connector_event":
      return trigger.filter ? t("trigger.eventFiltered", { event: eventLabel(trigger.event), filter: trigger.filter }) : eventLabel(trigger.event);
  }
}

/** A built-in event's name in the user's language; a website event by its script's label. */
function eventLabel(event: string, connector?: Connector): string {
  const key = `event.${event}`;
  if (isKey(key)) return t(key);
  return connector?.manifest.events.find((e) => e.id === event)?.label || event;
}

/** Events built-in connectors report, and the product each one needs (as on the server). */
const CONNECTOR_EVENTS: [string, string][] = [
  ["mail.new", "mail"],
  ["calendar.changed", "calendar"],
  ["drive.changed", "drive"],
];

const eventsOf = (connector: Connector) =>
  connector.service
    ? CONNECTOR_EVENTS.filter(([, product]) => connector.service?.products.includes(product)).map(([kind]) => kind)
    : connector.manifest.events.map((e) => e.id);

/** The workspace's (connector, event) pairs a task can listen to. */
function useEventSources(workspaceId: string) {
  const connectors = useStore((s) => s.connectors);
  return Object.values(connectors)
    .filter((c) => c.workspaceId === workspaceId)
    .flatMap((c) => eventsOf(c).map((event) => ({ connector: c, event })));
}

const definitionOf = ({ updatedBy: _by, updatedAt: _at, ...definition }: ViewTask): TaskDefinition => definition;

const hasRequiredInput = (task: TaskDefinition) => Object.values(task.input).some((kind) => !kind.endsWith("?"));

async function saveTask(viewId: string, task: TaskDefinition): Promise<void> {
  await run({ type: "view.task.save", commandId: newId("cmd"), viewId, author: "user", task });
}

function LastRun({ last }: { last: Run | undefined }) {
  if (!last) return <span className="muted small">{t("task.neverRun")}</span>;
  const when = dateTimeFormat.format(new Date(last.completedAt ?? last.startedAt ?? last.createdAt));
  return (
    <span className={`small ${last.status === "failed" ? "error-text" : "muted"}`}>
      {last.status === "running" || last.status === "queued" ? <Spinner /> : null}
      {t(`runStatus.${last.status}` as Key)} · {when}
      {last.error ? ` — ${tm(last.error)}` : ""}
    </span>
  );
}

function TriggerFields({ value, onChange, workspaceId }: { value: TaskTrigger; onChange: (value: TaskTrigger) => void; workspaceId: string }) {
  const sources = useEventSources(workspaceId);
  const sourceKey = (connectorId: string, event: string) => `${connectorId}|${event}`;
  return (
    <div className="row wrap">
      <Select
        label={t("task.trigger")}
        icon="clock"
        value={value.kind}
        options={[
          { value: "manual", label: t("trigger.manual") },
          { value: "interval", label: t("trigger.interval") },
          { value: "daily", label: t("trigger.dailyOption") },
          ...(sources.length > 0 || value.kind === "connector_event" ? [{ value: "connector_event", label: t("trigger.eventOption") }] : []),
        ]}
        onChange={(next) => {
          const kind = next as TaskTrigger["kind"];
          const first = sources[0];
          onChange(
            kind === "manual"
              ? { kind }
              : kind === "interval"
                ? { kind, minutes: 60 }
                : kind === "daily"
                  ? { kind, time: "08:00" }
                  : { kind: "connector_event", connectorId: first?.connector.id ?? "", event: first?.event ?? "mail.new", filter: "" },
          );
        }}
      />
      {value.kind === "connector_event" && (
        <>
          <Select
            label={t("trigger.eventSource")}
            icon="bolt"
            value={sourceKey(value.connectorId, value.event)}
            options={[
              // An event of every connector reporting it, those connected later too.
              ...[...new Set(sources.filter(({ connector }) => connector.service).map(({ event }) => event))].map((event) => ({
                value: sourceKey("*", event),
                label: `${eventLabel(event)} · ${t("trigger.anyConnector")}`,
              })),
              ...sources.map(({ connector, event }) => ({
                value: sourceKey(connector.id, event),
                label: `${eventLabel(event, connector)} · ${connector.service?.account ?? connector.name}`,
              })),
            ]}
            onChange={(next) => {
              const [connectorId = "", event = ""] = next.split("|");
              onChange({ ...value, connectorId, event });
            }}
          />
          <input
            className="input"
            placeholder={t("trigger.filterPlaceholder")}
            value={value.filter}
            onChange={(e) => onChange({ ...value, filter: e.target.value })}
          />
        </>
      )}
      {value.kind === "interval" && (
        <label className="row small">
          <input
            className="input compact-input"
            type="number"
            min={15}
            step={15}
            value={value.minutes}
            onChange={(e) => onChange({ kind: "interval", minutes: Number(e.target.value) })}
          />
          {t("trigger.minutes")}
        </label>
      )}
      {value.kind === "daily" && (
        <input
          className="input compact-input"
          type="time"
          value={value.time}
          onChange={(e) => onChange({ kind: "daily", time: e.target.value })}
        />
      )}
    </div>
  );
}

/** Label, instructions and trigger of a task, edited by hand. */
function TaskForm({
  initial,
  workspaceId,
  onSave,
  onCancel,
}: {
  initial: TaskDefinition;
  workspaceId: string;
  onSave: (task: TaskDefinition) => Promise<void>;
  onCancel: () => void;
}) {
  const [task, setTask] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      await onSave(task);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      className="stack task-form"
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <label className="field">
        <span>{t("task.label")}</span>
        <input className="input" value={task.label} onChange={(e) => setTask({ ...task, label: e.target.value })} />
      </label>
      <label className="field">
        <span>{t("task.instructions")}</span>
        <textarea
          className="input"
          rows={4}
          value={task.instructions}
          onChange={(e) => setTask({ ...task, instructions: e.target.value })}
        />
      </label>
      <div className="field">
        <span>{t("task.trigger")}</span>
        <TriggerFields value={task.trigger} workspaceId={workspaceId} onChange={(trigger) => setTask({ ...task, trigger })} />
      </div>
      <ErrorNote error={error} />
      <div className="row end">
        <Button type="button" variant="ghost" onClick={onCancel}>
          {t("common.cancel")}
        </Button>
        <Button type="submit" variant="primary" disabled={busy || !task.label.trim() || !task.instructions.trim()}>
          {t("common.save")}
        </Button>
      </div>
    </form>
  );
}

function TaskCard({ view, workspace, task, last }: { view: View; workspace: Workspace; task: ViewTask; last: Run | undefined }) {
  const [editing, setEditing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const definition = definitionOf(task);
  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  const runNow = () =>
    act(async () => {
      const reply = await store.rpc.call("tasks.run", { viewId: view.id, taskId: task.id, input: {} });
      if (reply.error && !reply.runId) throw new Error(tm(reply.error));
    });
  const running = last?.status === "running" || last?.status === "queued";

  return (
    <li className="task-card">
      <div className="row between wrap">
        <div className="stack tight">
          <strong>{task.label}</strong>
          <span className="muted small">
            {triggerLabel(task.trigger)} · {t(task.updatedBy === "ai" ? "task.byAi" : "task.byYou")}
          </span>
        </div>
        <label className="row small">
          <input
            type="checkbox"
            checked={task.enabled}
            onChange={(e) => act(() => saveTask(view.id, { ...definition, enabled: e.target.checked }))}
          />
          {t("task.enabled")}
        </label>
      </div>
      <div className="field">
        <span>{t("task.model")}</span>
        <TaskModelPicker
          workspace={workspace}
          value={task.model}
          onChange={(model) => act(() => saveTask(view.id, { ...definition, model }))}
        />
      </div>
      <div className="row between wrap">
        <LastRun last={last} />
        <div className="row">
          {!hasRequiredInput(definition) && (
            <Button variant="ghost" disabled={!task.enabled || running} onClick={runNow}>
              {t("task.runNow")}
            </Button>
          )}
          <Button variant="ghost" onClick={() => setEditing((e) => !e)}>
            {t("task.edit")}
          </Button>
          <Button
            variant="ghost"
            onClick={() => {
              if (confirm(t("task.removeConfirm", { label: task.label }))) {
                void act(() => run({ type: "view.task.remove", commandId: newId("cmd"), viewId: view.id, taskId: task.id }));
              }
            }}
          >
            {t("common.remove")}
          </Button>
        </div>
      </div>
      {editing && (
        <TaskForm
          initial={definition}
          workspaceId={view.workspaceId}
          onCancel={() => setEditing(false)}
          onSave={async (next) => {
            await saveTask(view.id, next);
            setEditing(false);
          }}
        />
      )}
      <p className="muted small">
        {t("task.output", { key: task.outputKey })}
        {Object.keys(task.input).length > 0 && ` · ${t("task.inputs", { fields: Object.keys(task.input).join(", ") })}`}
      </p>
      <ErrorNote error={error} />
    </li>
  );
}

function TasksTab({ view, workspace }: { view: View; workspace: Workspace }) {
  const taskRuns = useStore((s) => s.viewData[view.id]?.taskRuns ?? {});
  const [adding, setAdding] = useState(false);
  const blank = (): TaskDefinition => {
    const id = `task_${Math.random().toString(36).slice(2, 8)}`;
    return {
      id,
      label: "",
      instructions: "",
      input: {},
      outputKey: `tasks/${id}`,
      trigger: { kind: "manual" },
      model: { mode: "fast" },
      enabled: true,
    };
  };
  return (
    <div className="stack">
      <p className="muted small">{t("task.help")}</p>
      {view.tasks.length === 0 && !adding && <p className="empty">{t("task.empty")}</p>}
      <ul className="task-list">
        {view.tasks.map((task) => (
          <TaskCard key={task.id} view={view} workspace={workspace} task={task} last={taskRuns[task.id]} />
        ))}
      </ul>
      {adding ? (
        <TaskForm
          initial={blank()}
          workspaceId={view.workspaceId}
          onCancel={() => setAdding(false)}
          onSave={async (task) => {
            await saveTask(view.id, task);
            setAdding(false);
          }}
        />
      ) : (
        <div>
          <Button icon="plus" onClick={() => setAdding(true)}>{t("task.add")}</Button>
        </div>
      )}
    </div>
  );
}

function implementationLabel(view: View, implementation: ActionImpl): string {
  switch (implementation.kind) {
    case "store_key":
      return t("action.readsKey", { key: implementation.key });
    case "store_prefix":
      return t("action.readsPrefix", { prefix: implementation.prefix });
    case "task": {
      const task = view.tasks.find((x) => x.id === implementation.taskId);
      return t("action.runsTask", { task: task?.label ?? implementation.taskId });
    }
  }
}

function ActionsTab({ view }: { view: View }) {
  const views = useStore((s) => s.views);
  const users = (actionId: string) =>
    Object.values(views).filter((v) => !v.archivedAt && v.uses.some((l) => l.viewId === view.id && l.actionId === actionId));
  return (
    <div className="stack">
      <p className="muted small">{t("action.help")}</p>
      {view.actions.length === 0 && <p className="empty">{t("action.empty")}</p>}
      <ul className="task-list">
        {view.actions.map((action) => {
          const usedBy = users(action.id);
          return (
            <li key={action.id} className="task-card">
              <strong>{action.label}</strong>
              {action.description && <span className="small">{action.description}</span>}
              <span className="muted small">{implementationLabel(view, action.implementation)}</span>
              <span className="muted small">
                {usedBy.length === 0 ? t("action.unused") : t("action.usedBy", { views: usedBy.map((v) => v.title).join(", ") })}
              </span>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function LinksTab({ view }: { view: View }) {
  const views = useStore((s) => s.views);
  const [error, setError] = useState<string | null>(null);
  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  const usedBy = Object.values(views).flatMap((v) =>
    v.archivedAt ? [] : v.uses.filter((l) => l.viewId === view.id).map((l) => ({ view: v, link: l })),
  );
  return (
    <div className="stack">
      <h3>{t("links.uses")}</h3>
      {view.uses.length === 0 && <p className="empty">{t("links.usesNone")}</p>}
      <ul className="task-list">
        {view.uses.map((link) => {
          const target = views[link.viewId];
          const action = target?.actions.find((a) => a.id === link.actionId);
          const needsApproval = action?.implementation.kind === "task";
          const command = { commandId: newId("cmd"), viewId: view.id, targetViewId: link.viewId, actionId: link.actionId };
          return (
            <li key={`${link.viewId}:${link.actionId}`} className="task-card">
              <div className="row between wrap">
                <div className="stack tight">
                  <strong>
                    {target?.title ?? t("links.missingView")} › {action?.label ?? link.actionId}
                  </strong>
                  <span className="muted small">
                    {!action
                      ? t("links.missingAction")
                      : needsApproval
                        ? t(link.approved ? "links.allowed" : "links.pending")
                        : t("links.readOnly")}
                  </span>
                </div>
                <div className="row">
                  {needsApproval && (
                    <Button
                      variant={link.approved ? "ghost" : "primary"}
                      onClick={() => act(() => run({ type: "view.link.approve", ...command, approved: !link.approved }))}
                    >
                      {t(link.approved ? "links.revoke" : "links.allow")}
                    </Button>
                  )}
                  <Button variant="ghost" onClick={() => act(() => run({ type: "view.link.remove", ...command }))}>
                    {t("common.remove")}
                  </Button>
                </div>
              </div>
            </li>
          );
        })}
      </ul>
      <h3>{t("links.usedBy")}</h3>
      {usedBy.length === 0 ? (
        <p className="empty">{t("links.usedByNone")}</p>
      ) : (
        <ul className="task-list">
          {usedBy.map(({ view: user, link }) => (
            <li key={`${user.id}:${link.actionId}`} className="task-card">
              <strong>{user.title}</strong>
              <span className="muted small">
                {view.actions.find((a) => a.id === link.actionId)?.label ?? link.actionId}
              </span>
            </li>
          ))}
        </ul>
      )}
      <ErrorNote error={error} />
    </div>
  );
}

/** What the page saved (its store), and a way to empty it. */
function DataTab({ view }: { view: View }) {
  const [count, setCount] = useState<number | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    store.rpc
      .call("store.list", { viewId: view.id })
      .then((entries) => setCount(entries.length))
      .catch((e) => setError(errorMessage(e)));
  }, [view.id, done]);
  const clear = async () => {
    setBusy(true);
    setError(null);
    try {
      await store.rpc.call("store.clear", { viewId: view.id });
      setDone(true);
      setConfirming(false);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="stack">
      <p className="muted">{count === null ? <Spinner /> : t("viewSettings.dataHelp", { count })}</p>
      {done && <p className="small">{t("viewSettings.clearDataDone")}</p>}
      <div className="row">
        <Button variant="danger" icon="trash" disabled={!count} onClick={() => setConfirming(true)}>
          {t("viewSettings.clearData")}
        </Button>
      </div>
      <ErrorNote error={error} />
      {confirming && (
        <Dialog title={t("viewSettings.clearDataTitle", { view: view.title })} onClose={() => setConfirming(false)}>
          <div className="stack">
            <p className="muted">{t("viewSettings.clearDataConfirm")}</p>
            <div className="row end">
              <Button variant="ghost" onClick={() => setConfirming(false)}>
                {t("common.cancel")}
              </Button>
              <Button variant="danger" icon="trash" disabled={busy} onClick={() => void clear()}>
                {t("viewSettings.clearData")}
              </Button>
            </div>
          </div>
        </Dialog>
      )}
    </div>
  );
}

/** Tasks, exposed actions, links and data of a view, editable by hand. */
export function ViewSettings({ view, workspace, onClose }: { view: View; workspace: Workspace; onClose: () => void }) {
  const [tab, setTab] = useState<Tab>("tasks");
  const tabs: { id: Tab; label: string }[] = [
    { id: "tasks", label: t("viewSettings.tasks", { count: view.tasks.length }) },
    { id: "actions", label: t("viewSettings.actions", { count: view.actions.length }) },
    { id: "links", label: t("viewSettings.links", { count: view.uses.length }) },
    { id: "data", label: t("viewSettings.data") },
  ];
  return (
    <Dialog title={t("viewSettings.title", { view: view.title })} onClose={onClose} wide>
      <Tabs tabs={tabs} value={tab} onChange={setTab} />
      {tab === "tasks" && <TasksTab view={view} workspace={workspace} />}
      {tab === "actions" && <ActionsTab view={view} />}
      {tab === "links" && <LinksTab view={view} />}
      {tab === "data" && <DataTab view={view} />}
    </Dialog>
  );
}
