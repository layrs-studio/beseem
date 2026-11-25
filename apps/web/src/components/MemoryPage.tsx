import type { EdgeKind, EntityKind, MemoryEdge, MemoryNode, Workspace } from "@beseem/contracts";
import { useEffect, useMemo, useState } from "react";
import { dateTimeFormat, t, type Key } from "../i18n/index.ts";
import { newId, run, store, useStore, type MemoryData } from "../state/store.ts";
import { Icon } from "./icons.tsx";
import { Button, ErrorNote, Spinner, Tabs, errorMessage } from "./ui.tsx";

type Tab = "profile" | "lexicon" | "topics" | "review";
const ENTITY_KINDS: EntityKind[] = ["person", "organization", "project", "document", "term", "other"];
const INBOX = "__inbox";

const byDate = (a: MemoryNode, b: MemoryNode) =>
  (b.occurredAt ?? b.createdAt).localeCompare(a.occurredAt ?? a.createdAt);
const authorKey = (node: MemoryNode): Key =>
  node.createdBy === "user" ? "memory.byYou" : node.createdBy === "ai" ? "memory.byAi" : "memory.byIngest";
const relation = (kind: EdgeKind) => t(`edge.${kind}` as Key);

function useAct(): [string | null, (fn: () => Promise<unknown>) => Promise<void>] {
  const [error, setError] = useState<string | null>(null);
  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return [error, act];
}

function liveEdges(data: MemoryData, nodeId: string): MemoryEdge[] {
  return Object.values(data.edges).filter((e) => (e.from === nodeId || e.to === nodeId) && e.status === "active");
}

/** Links of an element, each removable (removed links are never proposed again). */
function Links({ workspace, data, nodeId, skip }: { workspace: Workspace; data: MemoryData; nodeId: string; skip?: EdgeKind[] }) {
  const [error, act] = useAct();
  const edges = liveEdges(data, nodeId).filter((e) => !skip?.includes(e.kind));
  if (edges.length === 0) return null;
  return (
    <div className="stack tight">
      <span className="muted small">{t("memory.links")}</span>
      <ul className="link-list">
        {edges.map((edge) => {
          const outgoing = edge.from === nodeId;
          const other = data.nodes[outgoing ? edge.to : edge.from];
          if (!other) return null;
          return (
            <li key={edge.id} className="row small">
              <span className="grow">
                {outgoing ? relation(edge.kind) : t("memory.linkedFrom", { relation: relation(edge.kind) })} <strong>{other.title}</strong>
                {edge.label ? ` (${edge.label})` : ""}
              </span>
              <button
                className="link-btn small"
                onClick={() =>
                  act(() => run({ type: "memory.edge.set", commandId: newId("cmd"), workspaceId: workspace.id, edgeId: edge.id, status: "rejected" }))
                }
              >
                {t("memory.unlink")}
              </button>
            </li>
          );
        })}
      </ul>
      <ErrorNote error={error} />
    </div>
  );
}

function ProfileTab({ workspace, data }: { workspace: Workspace; data: MemoryData }) {
  const facts = Object.values(data.nodes).filter((n) => n.kind === "fact").sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [error, act] = useAct();
  const save = (nodeId: string, value: string) =>
    run({ type: "memory.fact.save", commandId: newId("cmd"), workspaceId: workspace.id, nodeId, text: value });
  return (
    <div className="stack">
      <p className="muted small">{t("memory.profileHelp")}</p>
      <form
        className="row"
        onSubmit={(e) => {
          e.preventDefault();
          if (draft.trim()) void act(() => save(newId("mem"), draft)).then(() => setDraft(""));
        }}
      >
        <input className="input grow" value={draft} placeholder={t("memory.factPlaceholder")} onChange={(e) => setDraft(e.target.value)} />
        <Button type="submit" variant="primary" disabled={!draft.trim()}>
          {t("memory.add")}
        </Button>
      </form>
      {facts.length === 0 && <p className="empty">{t("memory.profileEmpty")}</p>}
      <ul className="task-list">
        {facts.map((fact) => (
          <li key={fact.id} className="task-card">
            {editing === fact.id ? (
              <form
                className="row"
                onSubmit={(e) => {
                  e.preventDefault();
                  void act(() => save(fact.id, text)).then(() => setEditing(null));
                }}
              >
                <input className="input grow" autoFocus value={text} onChange={(e) => setText(e.target.value)} />
                <Button type="submit" variant="primary" disabled={!text.trim()}>
                  {t("common.save")}
                </Button>
                <Button type="button" variant="ghost" onClick={() => setEditing(null)}>
                  {t("common.cancel")}
                </Button>
              </form>
            ) : (
              <div className="row between wrap">
                <span className="grow">{fact.title}</span>
                <span className="muted small">{t(authorKey(fact))}</span>
                <div className="row">
                  <Button
                    variant="ghost"
                    onClick={() => {
                      setEditing(fact.id);
                      setText(fact.title);
                    }}
                  >
                    {t("task.edit")}
                  </Button>
                  <Button
                    variant="ghost"
                    onClick={() => act(() => run({ type: "memory.node.remove", commandId: newId("cmd"), workspaceId: workspace.id, nodeId: fact.id }))}
                  >
                    {t("memory.forget")}
                  </Button>
                </div>
              </div>
            )}
          </li>
        ))}
      </ul>
      <ErrorNote error={error} />
    </div>
  );
}

interface EntityDraft {
  name: string;
  kind: EntityKind;
  aliases: string;
  note: string;
}

function EntityForm({ initial, onSave, onCancel }: { initial: EntityDraft; onSave: (d: EntityDraft) => Promise<void>; onCancel: () => void }) {
  const [draft, setDraft] = useState(initial);
  return (
    <form
      className="stack task-form"
      onSubmit={(e) => {
        e.preventDefault();
        void onSave(draft);
      }}
    >
      <div className="row wrap">
        <input className="input grow" placeholder={t("memory.entityName")} value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
        <select className="input compact-input" value={draft.kind} onChange={(e) => setDraft({ ...draft, kind: e.target.value as EntityKind })}>
          {ENTITY_KINDS.map((k) => (
            <option key={k} value={k}>
              {t(`entityKind.${k}` as Key)}
            </option>
          ))}
        </select>
      </div>
      <input className="input" placeholder={t("memory.aliasesPlaceholder")} value={draft.aliases} onChange={(e) => setDraft({ ...draft, aliases: e.target.value })} />
      <textarea className="input" rows={2} placeholder={t("memory.notePlaceholder")} value={draft.note} onChange={(e) => setDraft({ ...draft, note: e.target.value })} />
      <div className="row end">
        <Button type="button" variant="ghost" onClick={onCancel}>
          {t("common.cancel")}
        </Button>
        <Button type="submit" variant="primary" disabled={!draft.name.trim()}>
          {t("common.save")}
        </Button>
      </div>
    </form>
  );
}

function LexiconTab({ workspace, data }: { workspace: Workspace; data: MemoryData }) {
  const [filter, setFilter] = useState("");
  const [editing, setEditing] = useState<string | null>(null);
  const [error, act] = useAct();
  const needle = filter.trim().toLowerCase();
  const entities = Object.values(data.nodes)
    .filter((n) => n.kind === "entity")
    .filter((n) => !needle || [n.title, n.body, ...n.aliases].some((x) => x.toLowerCase().includes(needle)))
    .sort((a, b) => a.title.localeCompare(b.title));
  const save = (nodeId: string, d: EntityDraft) =>
    act(async () => {
      await run({
        type: "memory.entity.save",
        commandId: newId("cmd"),
        workspaceId: workspace.id,
        nodeId,
        name: d.name,
        entityKind: d.kind,
        aliases: d.aliases.split(",").map((a) => a.trim()).filter(Boolean),
        note: d.note,
      });
      setEditing(null);
    });
  const blank: EntityDraft = { name: "", kind: "person", aliases: "", note: "" };
  return (
    <div className="stack">
      <p className="muted small">{t("memory.lexiconHelp")}</p>
      <div className="row">
        <input className="input grow" placeholder={t("memory.search")} value={filter} onChange={(e) => setFilter(e.target.value)} />
        <Button icon="plus" onClick={() => setEditing("__new")}>{t("memory.addEntity")}</Button>
      </div>
      {editing === "__new" && <EntityForm initial={blank} onCancel={() => setEditing(null)} onSave={(d) => save(newId("mem"), d)} />}
      {entities.length === 0 && <p className="empty">{t("memory.lexiconEmpty")}</p>}
      <ul className="task-list">
        {entities.map((entity) => (
          <li key={entity.id} className="task-card">
            {editing === entity.id ? (
              <EntityForm
                initial={{ name: entity.title, kind: entity.entityKind ?? "other", aliases: entity.aliases.join(", "), note: entity.body }}
                onCancel={() => setEditing(null)}
                onSave={(d) => save(entity.id, d)}
              />
            ) : (
              <>
                <div className="row between wrap">
                  <div className="stack tight">
                    <strong>
                      {entity.title} <span className="muted small">· {t(`entityKind.${entity.entityKind ?? "other"}` as Key)}</span>
                    </strong>
                    {entity.aliases.length > 0 && <span className="muted small">{t("memory.aliases", { aliases: entity.aliases.join(", ") })}</span>}
                    {entity.body && <span className="small">{entity.body}</span>}
                  </div>
                  <div className="row">
                    <Button variant="ghost" onClick={() => setEditing(entity.id)}>
                      {t("task.edit")}
                    </Button>
                    <Button
                      variant="ghost"
                      onClick={() => {
                        if (confirm(t("memory.removeConfirm", { title: entity.title }))) {
                          void act(() => run({ type: "memory.node.remove", commandId: newId("cmd"), workspaceId: workspace.id, nodeId: entity.id }));
                        }
                      }}
                    >
                      {t("common.remove")}
                    </Button>
                  </div>
                </div>
                <Links workspace={workspace} data={data} nodeId={entity.id} skip={["involves", "refers_to"]} />
              </>
            )}
          </li>
        ))}
      </ul>
      <ErrorNote error={error} />
    </div>
  );
}

function RememberBox({ workspace }: { workspace: Workspace }) {
  const [text, setText] = useState("");
  const [done, setDone] = useState(false);
  const [error, act] = useAct();
  return (
    <form
      className="stack remember-box"
      onSubmit={(e) => {
        e.preventDefault();
        void act(async () => {
          await store.rpc.call("memory.ingest", { workspaceId: workspace.id, request: { content: text, source: null, occurredAt: null, topicId: null, entities: [] } });
          setText("");
          setDone(true);
        });
      }}
    >
      <textarea
        className="input"
        rows={3}
        value={text}
        placeholder={t("memory.rememberPlaceholder")}
        onChange={(e) => {
          setText(e.target.value);
          setDone(false);
        }}
      />
      <div className="row between wrap">
        <span className="muted small">{done ? t("memory.rememberQueued") : t("memory.rememberHelp")}</span>
        <Button type="submit" variant="primary" disabled={!text.trim()}>
          {t("memory.remember")}
        </Button>
      </div>
      <ErrorNote error={error} />
    </form>
  );
}

function TopicDetail({ workspace, data, topicId }: { workspace: Workspace; data: MemoryData; topicId: string }) {
  const topics = Object.values(data.nodes).filter((n) => n.kind === "topic").sort((a, b) => a.title.localeCompare(b.title));
  const topic = topicId === INBOX ? null : data.nodes[topicId];
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState(topic?.title ?? "");
  const [summary, setSummary] = useState(topic?.body ?? "");
  const [error, act] = useAct();
  const filedUnder = (entryId: string) =>
    Object.values(data.edges).find((e) => e.from === entryId && e.kind === "about" && e.status === "active")?.to;
  const entries = Object.values(data.nodes)
    .filter((n) => n.kind === "entry" && (topic ? filedUnder(n.id) === topic.id : !filedUnder(n.id)))
    .sort(byDate);

  return (
    <div className="stack">
      {topic ? (
        editing ? (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault();
              void act(async () => {
                await run({ type: "memory.node.edit", commandId: newId("cmd"), workspaceId: workspace.id, nodeId: topic.id, title, body: summary });
                setEditing(false);
              });
            }}
          >
            <input className="input" value={title} onChange={(e) => setTitle(e.target.value)} />
            <textarea className="input" rows={6} value={summary} onChange={(e) => setSummary(e.target.value)} />
            <div className="row end">
              <Button type="button" variant="ghost" onClick={() => setEditing(false)}>
                {t("common.cancel")}
              </Button>
              <Button type="submit" variant="primary" disabled={!title.trim()}>
                {t("common.save")}
              </Button>
            </div>
          </form>
        ) : (
          <div className="stack tight">
            <div className="row between wrap">
              <h2 className="topic-title">{topic.title}</h2>
              <div className="row">
                <Button
                  variant="ghost"
                  onClick={() => {
                    setTitle(topic.title);
                    setSummary(topic.body);
                    setEditing(true);
                  }}
                >
                  {t("task.edit")}
                </Button>
                <Button
                  variant="ghost"
                  onClick={() => {
                    if (confirm(t("memory.removeConfirm", { title: topic.title }))) {
                      void act(() => run({ type: "memory.node.remove", commandId: newId("cmd"), workspaceId: workspace.id, nodeId: topic.id }));
                    }
                  }}
                >
                  {t("common.remove")}
                </Button>
              </div>
            </div>
            {topic.summaryPending && (
              <span className="muted small row">
                <Spinner /> {t("memory.summaryPending")}
              </span>
            )}
            <p className="topic-summary">{topic.body || t("memory.noSummary")}</p>
            <Links workspace={workspace} data={data} nodeId={topic.id} skip={["about"]} />
          </div>
        )
      ) : (
        <p className="muted small">{t("memory.inboxHelp")}</p>
      )}
      <h3>{t("memory.entries", { count: entries.length })}</h3>
      <ul className="task-list">
        {entries.map((entry) => (
          <li key={entry.id} className="task-card">
            <div className="stack tight">
              <span className="muted small">
                {(entry.occurredAt ?? entry.createdAt).slice(0, 10)}
                {entry.source ? ` · ${entry.source.kind}` : ""} · {t(authorKey(entry))}
              </span>
              <strong>{entry.title}</strong>
              {entry.body && <span className="small pre-line">{entry.body}</span>}
              {entry.dates.length > 0 && (
                <span className="small">{entry.dates.map((d) => `${d.what} : ${d.when}`).join(" · ")}</span>
              )}
            </div>
            <div className="row wrap">
              <select
                className="input compact-input"
                value={filedUnder(entry.id) ?? INBOX}
                aria-label={t("memory.move")}
                onChange={(e) =>
                  act(() =>
                    run({
                      type: "memory.entry.move",
                      commandId: newId("cmd"),
                      workspaceId: workspace.id,
                      entryId: entry.id,
                      topicId: e.target.value === INBOX ? null : e.target.value,
                    }),
                  )
                }
              >
                <option value={INBOX}>{t("memory.inbox")}</option>
                {topics.map((x) => (
                  <option key={x.id} value={x.id}>
                    {x.title}
                  </option>
                ))}
              </select>
              <Button
                variant="ghost"
                onClick={() => act(() => run({ type: "memory.node.remove", commandId: newId("cmd"), workspaceId: workspace.id, nodeId: entry.id }))}
              >
                {t("memory.forget")}
              </Button>
            </div>
            <Links workspace={workspace} data={data} nodeId={entry.id} skip={["about"]} />
          </li>
        ))}
      </ul>
      <ErrorNote error={error} />
    </div>
  );
}

function TopicsTab({ workspace, data }: { workspace: Workspace; data: MemoryData }) {
  const topics = Object.values(data.nodes).filter((n) => n.kind === "topic").sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  const filed = new Set(Object.values(data.edges).filter((e) => e.kind === "about" && e.status === "active").map((e) => e.from));
  const inbox = Object.values(data.nodes).filter((n) => n.kind === "entry" && !filed.has(n.id)).length;
  const [selected, setSelected] = useState<string | null>(null);
  const current = selected ?? topics[0]?.id ?? (inbox > 0 ? INBOX : null);
  return (
    <div className="stack">
      <RememberBox workspace={workspace} />
      {topics.length === 0 && inbox === 0 ? (
        <p className="empty">{t("memory.topicsEmpty")}</p>
      ) : (
        <div className="memory-split">
          <ul className="topic-list">
            {topics.map((topic) => (
              <li key={topic.id}>
                <button className={`side-item ${current === topic.id ? "active" : ""}`} onClick={() => setSelected(topic.id)}>
                  <span className="side-label">{topic.title}</span>
                  <span className="side-hint">{dateTimeFormat.format(new Date(topic.updatedAt)).split(" ")[0]}</span>
                </button>
              </li>
            ))}
            {inbox > 0 && (
              <li>
                <button className={`side-item ${current === INBOX ? "active" : ""}`} onClick={() => setSelected(INBOX)}>
                  <span className="side-label">{t("memory.inbox")}</span>
                  <span className="side-hint">{inbox}</span>
                </button>
              </li>
            )}
          </ul>
          {current && (
            <div className="topic-detail" key={current}>
              <TopicDetail workspace={workspace} data={data} topicId={current} />
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function ReviewTab({ workspace, data }: { workspace: Workspace; data: MemoryData }) {
  const [error, act] = useAct();
  const suggested = Object.values(data.edges).filter((e) => e.status === "suggested" && data.nodes[e.from] && data.nodes[e.to]);
  const decide = (edge: MemoryEdge, status: "active" | "rejected") =>
    act(() => run({ type: "memory.edge.set", commandId: newId("cmd"), workspaceId: workspace.id, edgeId: edge.id, status }));
  return (
    <div className="stack">
      <p className="muted small">{t("memory.reviewHelp")}</p>
      {suggested.length === 0 && <p className="empty">{t("memory.reviewEmpty")}</p>}
      <ul className="task-list">
        {suggested.map((edge) => {
          const from = data.nodes[edge.from]!;
          const to = data.nodes[edge.to]!;
          return (
            <li key={edge.id} className="task-card">
              <span>
                {edge.kind === "same_as"
                  ? t("memory.sameQuestion", { a: from.title, b: to.title })
                  : t("memory.linkQuestion", { a: from.title, relation: relation(edge.kind), b: to.title })}
              </span>
              {edge.label && <span className="muted small">{edge.label}</span>}
              <div className="row">
                <Button variant="primary" onClick={() => decide(edge, "active")}>
                  {t("memory.yes")}
                </Button>
                <Button variant="ghost" onClick={() => decide(edge, "rejected")}>
                  {t("memory.no")}
                </Button>
              </div>
            </li>
          );
        })}
      </ul>
      <ErrorNote error={error} />
    </div>
  );
}

/** What the workspace remembers: profile, lexicon, topics, and links to confirm. */
export function MemoryPage({ workspace }: { workspace: Workspace }) {
  const data = useStore((s) => s.memory[workspace.id]);
  const [tab, setTab] = useState<Tab>("profile");
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    store.loadMemory(workspace.id).catch((e) => setError(errorMessage(e)));
  }, [workspace.id]);
  const counts = useMemo(() => {
    const nodes = data ? Object.values(data.nodes) : [];
    return {
      profile: nodes.filter((n) => n.kind === "fact").length,
      lexicon: nodes.filter((n) => n.kind === "entity").length,
      topics: nodes.filter((n) => n.kind === "topic").length,
      review: data ? Object.values(data.edges).filter((e) => e.status === "suggested").length : 0,
    };
  }, [data]);

  if (!data) {
    return (
      <div className="center">
        {error ? <ErrorNote error={error} /> : <Spinner />}
      </div>
    );
  }
  const tabs: { id: Tab; key: Key }[] = [
    { id: "profile", key: "memory.tabProfile" },
    { id: "lexicon", key: "memory.tabLexicon" },
    { id: "topics", key: "memory.tabTopics" },
    { id: "review", key: "memory.tabReview" },
  ];
  return (
    <div className="memory-page page">
      <div className="memory-inner">
        <div className="page-head">
          <span className="page-icon">
            <Icon name="memory" size={22} />
          </span>
          <div className="stack tight">
            <h1>{t("memory.title", { workspace: workspace.name })}</h1>
            <span className="muted">{t("memory.intro")}</span>
          </div>
        </div>
        <Tabs tabs={tabs.map((x) => ({ id: x.id, label: t(x.key, { count: counts[x.id] }) }))} value={tab} onChange={setTab} />
        <div key={tab} className="page">
          {tab === "profile" && <ProfileTab workspace={workspace} data={data} />}
          {tab === "lexicon" && <LexiconTab workspace={workspace} data={data} />}
          {tab === "topics" && <TopicsTab workspace={workspace} data={data} />}
          {tab === "review" && <ReviewTab workspace={workspace} data={data} />}
        </div>
      </div>
    </div>
  );
}
