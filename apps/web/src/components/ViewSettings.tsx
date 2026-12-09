import type { ActionImpl, Connector, ConnectorAccess, Run, TaskDefinition, TaskTrigger, View, ViewTask, Workspace } from "@beseem/contracts";
import { useEffect, useMemo, useState } from "react";
import { dateTimeFormat, isKey, t, tm, tn, type Key } from "../i18n/index.ts";
import { navigate } from "../router.ts";
import { newId, run, store, useStore } from "../state/store.ts";
import { connectionLabel, isGoogle, isMail, productsLabel } from "./GoogleConnect.tsx";
import { Icon } from "./icons.tsx";
import { isOutlook } from "./OutlookConnect.tsx";
import { TaskModelPicker } from "./ModelPicker.tsx";
import { Button, Dialog, ErrorNote, Select, Spinner, Tabs, errorMessage } from "./ui.tsx";

type Tab = "tasks" | "actions" | "links" | "connections" | "data";

/** Whether a view may use a connection (every one of its workspace by default). */
export function allows(access: ConnectorAccess, connectorId: string): boolean {
  return access.mode === "all" || access.connectorIds.includes(connectorId);
}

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

/** The (connector, event) pairs a task of this view can listen to: its allowed connections'. */
function useEventSources(view: View) {
  const connectors = useStore((s) => s.connectors);
  return Object.values(connectors)
    .filter((c) => c.workspaceId === view.workspaceId && allows(view.connectorAccess, c.id))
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

function TriggerFields({ value, onChange, view }: { value: TaskTrigger; onChange: (value: TaskTrigger) => void; view: View }) {
  const sources = useEventSources(view);
  const current = useStore((s) => (value.kind === "connector_event" ? s.connectors[value.connectorId] : undefined));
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
                label: `${eventLabel(event, connector)} · ${connectionLabel(connector)}`,
              })),
              // A connection the view may no longer use stays visible (it starts nothing).
              ...(current && !sources.some(({ connector }) => connector.id === current.id)
                ? [{ value: sourceKey(current.id, value.event), label: `${eventLabel(value.event, current)} · ${connectionLabel(current)} · ${t("connections.notAllowed")}` }]
                : []),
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
  view,
  onSave,
  onCancel,
}: {
  initial: TaskDefinition;
  view: View;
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
        <TriggerFields value={task.trigger} view={view} onChange={(trigger) => setTask({ ...task, trigger })} />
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
          view={view}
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
          view={view}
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

/** The kind of a connection, in the user's words. */
function kindLabel(connector: Connector): string {
  if (isOutlook(connector)) return t("outlook.name");
  if (isMail(connector)) return t("mail.name");
  if (isGoogle(connector)) return t("google.name");
  return t("connections.site");
}

/** Which connections of the workspace this view (its AI, tasks and canvas) may use. */
function ConnectionsTab({ view, onClose }: { view: View; onClose: () => void }) {
  const connectors = useStore((s) => s.connectors);
  const logins = useStore((s) => s.siteLogins);
  const list = useMemo(
    () =>
      Object.values(connectors)
        .filter((c) => c.workspaceId === view.workspaceId)
        .sort((a, b) => Number(!a.service) - Number(!b.service) || connectionLabel(a).localeCompare(connectionLabel(b))),
    [connectors, view.workspaceId],
  );
  const [error, setError] = useState<string | null>(null);
  const access = view.connectorAccess;
  const save = async (next: ConnectorAccess) => {
    setError(null);
    try {
      await run({ type: "view.connections.set", commandId: newId("cmd"), viewId: view.id, access: next });
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  // Switching to "only these" starts from what the view may use now: nothing is lost.
  const only = () => void save({ mode: "only", connectorIds: list.map((c) => c.id) });
  const toggle = (id: string, on: boolean) => {
    if (access.mode !== "only") return;
    const ids = access.connectorIds.filter((x) => x !== id && list.some((c) => c.id === x));
    void save({ mode: "only", connectorIds: on ? [...ids, id] : ids });
  };
  const detail = (c: Connector) => {
    if (c.service) return productsLabel(c.service.products);
    const login = c.loginId ? logins[c.loginId] : undefined;
    return login ? t("connectors.withLogin", { label: login.label, domain: login.domain }) : c.manifest.hosts.join(", ");
  };
  return (
    <div className="stack">
      <p className="muted small">{t("connections.help")}</p>
      <div className="stack tight">
        <label className="row small">
          <input type="radio" name="connector-access" checked={access.mode === "all"} onChange={() => void save({ mode: "all" })} />
          {t("connections.all")}
        </label>
        <label className="row small">
          <input type="radio" name="connector-access" checked={access.mode === "only"} onChange={only} />
          {t("connections.only")}
        </label>
      </div>
      {list.length === 0 ? (
        <p className="empty">{t("connections.none")}</p>
      ) : (
        <ul className="task-list">
          {list.map((c) => (
            <li key={c.id} className="task-card">
              <label className="row between wrap">
                <span className="row gap">
                  <input
                    type="checkbox"
                    disabled={access.mode === "all"}
                    checked={allows(access, c.id)}
                    onChange={(e) => toggle(c.id, e.target.checked)}
                  />
                  <span className="stack tight">
                    <strong>{connectionLabel(c)}</strong>
                    <span className="muted small">
                      {connectionLabel(c).startsWith(kindLabel(c)) ? detail(c) : `${kindLabel(c)} · ${detail(c)}`}
                    </span>
                  </span>
                </span>
              </label>
            </li>
          ))}
        </ul>
      )}
      <div>
        <button
          type="button"
          className="link-btn small"
          onClick={() => {
            onClose();
            navigate({ name: "logins" });
          }}
        >
          <Icon name="link" size={13} /> {t("connections.manage")}
        </button>
      </div>
      <ErrorNote error={error} />
    </div>
  );
}

/** What the page saved (its store), and a way to empty it; and deleting the whole view. */
function DataTab({ view, onClose }: { view: View; onClose: () => void }) {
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
      <DeleteView view={view} onClose={onClose} />
    </div>
  );
}

/** Deletes the view: it leaves the lists, its tasks stop, its data goes. */
function DeleteView({ view, onClose }: { view: View; onClose: () => void }) {
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const remove = async () => {
    setBusy(true);
    setError(null);
    try {
      await run({ type: "view.archive", commandId: newId("cmd"), viewId: view.id });
      onClose();
      navigate({ name: "new" });
    } catch (e) {
      setError(errorMessage(e));
      setBusy(false);
    }
  };
  return (
    <div className="stack danger-zone">
      <h3>{t("viewSettings.deleteView")}</h3>
      <p className="muted">{t("viewSettings.deleteViewHelp")}</p>
      <div className="row">
        <Button variant="danger" icon="trash" onClick={() => setConfirming(true)}>
          {t("viewSettings.deleteView")}
        </Button>
      </div>
      {confirming && (
        <Dialog title={t("viewSettings.deleteViewTitle", { view: view.title })} onClose={() => setConfirming(false)}>
          <div className="stack">
            <p className="muted">{t("viewSettings.deleteViewConfirm")}</p>
            <ErrorNote error={error} />
            <div className="row end">
              <Button variant="ghost" onClick={() => setConfirming(false)}>
                {t("common.cancel")}
              </Button>
              <Button variant="danger" icon="trash" disabled={busy} onClick={() => void remove()}>
                {t("viewSettings.deleteView")}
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
  const connectors = useStore((s) => s.connectors);
  const tabs: { id: Tab; label: string }[] = [
    { id: "tasks", label: t("viewSettings.tasks", { count: view.tasks.length }) },
    { id: "actions", label: t("viewSettings.actions", { count: view.actions.length }) },
    { id: "links", label: t("viewSettings.links", { count: view.uses.length }) },
    {
      id: "connections",
      label:
        view.connectorAccess.mode === "all"
          ? t("viewSettings.connectionsAll")
          : t("viewSettings.connections", { count: view.connectorAccess.connectorIds.filter((id) => connectors[id]).length }),
    },
    { id: "data", label: t("viewSettings.dataAndDelete") },
  ];
  return (
    <Dialog title={t("viewSettings.title", { view: view.title })} onClose={onClose} wide>
      <Tabs tabs={tabs} value={tab} onChange={setTab} />
      {tab === "tasks" && <TasksTab view={view} workspace={workspace} />}
      {tab === "actions" && <ActionsTab view={view} />}
      {tab === "links" && <LinksTab view={view} />}
      {tab === "connections" && <ConnectionsTab view={view} onClose={onClose} />}
      {tab === "data" && <DataTab view={view} onClose={onClose} />}
    </Dialog>
  );
}
