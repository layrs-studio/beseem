import type { ChangeOp, ConsolidationAction, ConsolidationActivity, EdgeKind, EntityKind, MemoryAuthor, MemoryEdge, MemoryHistoryEntry, MemoryNode, Workspace } from "@beseem/contracts";
import { useEffect, useMemo, useState } from "react";
import { dateTimeFormat, isKey, t, tn, type Key } from "../i18n/index.ts";
import { newId, run, store, useStore, type MemoryData } from "../state/store.ts";
import { Icon } from "./icons.tsx";
import { GraphLegend, MemoryGraph } from "./MemoryGraph.tsx";
import { MemoryModelPicker } from "./ModelPicker.tsx";
import { Button, Dialog, ErrorNote, IconButton, Spinner, Tabs, errorMessage } from "./ui.tsx";

type Tab = "profile" | "lexicon" | "tree" | "review";
const ENTITY_KINDS: EntityKind[] = ["person", "organization", "project", "document", "term", "other"];
/** Longest short description of a node of the tree (as on the server). */
const MAX_SHORT = 1024;

const AUTHOR_KEYS: Record<MemoryAuthor, Key> = {
  user: "memory.byYou",
  ai: "memory.byAi",
  ingest: "memory.byIngest",
  consolidation: "memory.byConsolidation",
};
/** Who made a change, in a word (history). */
const WHO_KEYS: Record<MemoryAuthor, Key> = {
  user: "memory.who.user",
  ai: "memory.who.ai",
  ingest: "memory.who.ingest",
  consolidation: "memory.who.consolidation",
};
const OP_KEYS: Record<ChangeOp, Key> = {
  create: "memory.op.create",
  edit: "memory.op.edit",
  move: "memory.op.move",
  delete: "memory.op.delete",
  restore: "memory.op.restore",
  link: "memory.op.link",
  unlink: "memory.op.unlink",
  merge: "memory.op.merge",
};
const authorKey = (by: MemoryAuthor): Key => AUTHOR_KEYS[by];
const relation = (edge: MemoryEdge) => (edge.kind === "related" && edge.label ? edge.label : t(`edge.${edge.kind}` as Key));
const byTitle = (a: MemoryNode, b: MemoryNode) => a.title.localeCompare(b.title);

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
function Links({
  workspace,
  data,
  nodeId,
  skip,
  onOpen,
}: {
  workspace: Workspace;
  data: MemoryData;
  nodeId: string;
  skip?: EdgeKind[];
  onOpen?: (id: string) => void;
}) {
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
                {outgoing ? relation(edge) : t("memory.linkedFrom", { relation: relation(edge) })}{" "}
                {onOpen ? (
                  <button className="link-btn small" onClick={() => onOpen(other.id)}>
                    <strong>{other.title}</strong>
                  </button>
                ) : (
                  <strong>{other.title}</strong>
                )}
                {edge.label && edge.kind !== "related" ? ` (${edge.label})` : ""}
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
                <span className="muted small">{t(authorKey(fact.createdBy))}</span>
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
                <Links workspace={workspace} data={data} nodeId={entity.id} />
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

/** Ancestors of a node of the tree, from the top level down to its parent. */
function ancestors(data: MemoryData, node: MemoryNode): MemoryNode[] {
  const path: MemoryNode[] = [];
  let parent = node.parentId ? data.nodes[node.parentId] : undefined;
  while (parent && path.length < 30) {
    path.unshift(parent);
    parent = parent.parentId ? data.nodes[parent.parentId] : undefined;
  }
  return path;
}

function NodeDetail({ workspace, data, node, onOpen }: { workspace: Workspace; data: MemoryData; node: MemoryNode; onOpen: (id: string) => void }) {
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState(node.title);
  const [short, setShort] = useState(node.short);
  const [long, setLong] = useState(node.body);
  const [error, act] = useAct();
  const path = ancestors(data, node);
  const children = Object.values(data.nodes)
    .filter((n) => n.kind === "topic" && n.parentId === node.id)
    .sort(byTitle);
  const shortLength = [...short.trim()].length;

  if (editing) {
    return (
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void act(async () => {
            await run({ type: "memory.node.edit", commandId: newId("cmd"), workspaceId: workspace.id, nodeId: node.id, title, short, body: long });
            setEditing(false);
          });
        }}
      >
        <label className="stack tight">
          <span className="muted small">{t("memory.title.label")}</span>
          <input className="input" value={title} onChange={(e) => setTitle(e.target.value)} />
        </label>
        <label className="stack tight">
          <span className="muted small">{t("memory.short")}</span>
          <textarea className="input" rows={4} value={short} onChange={(e) => setShort(e.target.value)} />
          <span className={`small ${shortLength > MAX_SHORT ? "error-text" : "muted"}`}>
            {t("memory.shortCount", { count: shortLength, max: MAX_SHORT })}
          </span>
        </label>
        <label className="stack tight">
          <span className="muted small">{t("memory.long")}</span>
          <textarea className="input" rows={10} value={long} onChange={(e) => setLong(e.target.value)} />
        </label>
        <div className="row end">
          <Button type="button" variant="ghost" onClick={() => setEditing(false)}>
            {t("common.cancel")}
          </Button>
          <Button type="submit" variant="primary" disabled={!title.trim() || !short.trim() || shortLength > MAX_SHORT}>
            {t("common.save")}
          </Button>
        </div>
        <ErrorNote error={error} />
      </form>
    );
  }

  return (
    <div className="stack">
      <div className="stack tight">
        <span className="muted small node-path">
          {path.length === 0
            ? t("memory.topLevel")
            : path.map((p, i) => (
                <span key={p.id}>
                  {i > 0 && " › "}
                  <button className="link-btn small" onClick={() => onOpen(p.id)}>
                    {p.title}
                  </button>
                </span>
              ))}
        </span>
        <div className="row between wrap">
          <h2 className="topic-title">{node.title}</h2>
          <div className="row">
            <Button
              variant="ghost"
              icon="pencil"
              onClick={() => {
                setTitle(node.title);
                setShort(node.short);
                setLong(node.body);
                setEditing(true);
              }}
            >
              {t("task.edit")}
            </Button>
            <Button
              variant="ghost"
              icon="trash"
              onClick={() => {
                if (confirm(t("memory.deleteNodeConfirm", { title: node.title }))) {
                  void act(() => run({ type: "memory.node.remove", commandId: newId("cmd"), workspaceId: workspace.id, nodeId: node.id }));
                }
              }}
            >
              {t("common.remove")}
            </Button>
          </div>
        </div>
        <span className="muted small">
          {t("memory.updated", { date: dateTimeFormat.format(new Date(node.updatedAt)), author: t(authorKey(node.createdBy)) })}
          {node.changes > 0 && ` · ${t("memory.changes", { count: node.changes })}`}
        </span>
      </div>
      <p className="topic-summary">{node.short}</p>
      <div className="stack tight">
        <span className="muted small">{t("memory.long")}</span>
        <p className="small pre-line">{node.body || t("memory.noDetails")}</p>
      </div>
      {children.length > 0 && (
        <div className="stack tight">
          <span className="muted small">{t("memory.inside", { count: children.length })}</span>
          <ul className="link-list">
            {children.map((child) => (
              <li key={child.id}>
                <button className="link-btn small" onClick={() => onOpen(child.id)}>
                  {child.title}
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}
      <Links workspace={workspace} data={data} nodeId={node.id} onOpen={onOpen} />
      {node.sources.length > 0 && (
        <div className="stack tight">
          <span className="muted small">{t("memory.sources", { count: node.sources.length })}</span>
          <ul className="link-list">
            {[...node.sources].reverse().slice(0, 12).map((source) => (
              <li key={`${source.kind}:${source.ref}`} className="small">
                {source.url ? (
                  <a href={source.url} target="_blank" rel="noreferrer">
                    {source.kind} · {source.ref}
                  </a>
                ) : (
                  `${source.kind} · ${source.ref}`
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
      <NodeHistory workspace={workspace} data={data} node={node} onOpen={onOpen} />
      <ErrorNote error={error} />
    </div>
  );
}

/** A node's changes since the last consolidation, and that consolidation's own. */
function NodeHistory({ workspace, data, node, onOpen }: { workspace: Workspace; data: MemoryData; node: MemoryNode; onOpen: (id: string) => void }) {
  const [entries, setEntries] = useState<MemoryHistoryEntry[] | null>(null);
  const [shown, setShown] = useState<number | null>(null);
  useEffect(() => {
    let alive = true;
    store.rpc
      .call("memory.history", { workspaceId: workspace.id, nodeId: node.id })
      .then((list) => alive && setEntries(list))
      .catch(() => alive && setEntries([]));
    return () => {
      alive = false;
    };
  }, [workspace.id, node.id, node.updatedAt, node.changes]);
  if (!entries || entries.length === 0) return null;
  const title = (id: string | null) => (id ? (data.nodes[id]?.title ?? t("memory.goneNode")) : t("memory.topLevel"));
  return (
    <div className="stack tight">
      <span className="muted small">{t("memory.history")}</span>
      <ol className="history-list">
        {[...entries].reverse().map((entry, i) => {
          const { change } = entry;
          const before = change.before;
          const open = shown === i;
          const target = change.target ? data.nodes[change.target] : undefined;
          // A merge: the node that stays says what it took in, the other where it went.
          const mergedInto = change.op === "delete" && change.target !== null;
          const merge = change.op === "merge" || mergedInto;
          const op = mergedInto ? t("memory.mergedInto") : t(OP_KEYS[change.op]);
          return (
            <li key={`${change.at}-${i}`} className={`history-item ${entry.reviewed ? "reviewed" : ""}`}>
              <div className="row wrap history-head">
                <span className={`who-chip who-${change.by}`}>{t(WHO_KEYS[change.by])}</span>
                <span className="history-op">{op}</span>
                {target ? (
                  <button className="link-btn small" onClick={() => onOpen(target.id)}>
                    {target.title}
                  </button>
                ) : (
                  merge && change.label && <span className="small">« {change.label} »</span>
                )}
                <span className="muted small grow">{dateTimeFormat.format(new Date(change.at))}</span>
                {before && (
                  <button className="link-btn small" aria-expanded={open} onClick={() => setShown(open ? null : i)}>
                    {t(open ? "memory.hideBefore" : "memory.showBefore")}
                  </button>
                )}
              </div>
              {change.reason && !merge && <span className="small muted">{t("memory.reason", { reason: change.reason })}</span>}
              {entry.reviewed && <span className="small muted">{t("memory.reviewedNote")}</span>}
              {open && before && (
                <div className="history-before small">
                  {change.op === "move" ? (
                    <span>{t("memory.wasUnder", { place: title(before.parentId) })}</span>
                  ) : (
                    <>
                      <strong>{before.title}</strong>
                      <p className="pre-line">{before.short}</p>
                      {before.body && <p className="pre-line muted">{before.body}</p>}
                    </>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ol>
    </div>
  );
}

/** A lexicon entry opened from the graph. */
function EntityPanel({ workspace, data, node, onOpen }: { workspace: Workspace; data: MemoryData; node: MemoryNode; onOpen: (id: string) => void }) {
  return (
    <div className="stack">
      <div className="stack tight">
        <span className="muted small">{t("memory.lexiconEntry", { kind: t(`entityKind.${node.entityKind ?? "other"}` as Key) })}</span>
        <h2 className="topic-title">{node.title}</h2>
        {node.aliases.length > 0 && <span className="muted small">{t("memory.aliases", { aliases: node.aliases.join(", ") })}</span>}
      </div>
      {node.body && <p className="topic-summary">{node.body}</p>}
      <Links workspace={workspace} data={data} nodeId={node.id} onOpen={onOpen} />
    </div>
  );
}

/** One node of the folder tree, with its open children. */
function TreeBranch({
  node,
  depth,
  childrenOf,
  open,
  selected,
  onToggle,
  onSelect,
}: {
  node: MemoryNode;
  depth: number;
  childrenOf: Map<string, MemoryNode[]>;
  open: Set<string>;
  selected: string | null;
  onToggle: (id: string) => void;
  onSelect: (id: string) => void;
}) {
  const children = childrenOf.get(node.id) ?? [];
  const expanded = open.has(node.id);
  return (
    <li>
      <div className="tree-row" style={{ paddingLeft: depth * 16 }}>
        {children.length > 0 ? (
          <IconButton
            className="tree-toggle"
            icon={expanded ? "chevronDown" : "chevronRight"}
            label={t(expanded ? "memory.collapse" : "memory.expand")}
            aria-expanded={expanded}
            onClick={() => onToggle(node.id)}
          />
        ) : (
          <span className="tree-spacer" />
        )}
        <button className={`side-item ${selected === node.id ? "active" : ""}`} title={node.short} onClick={() => onSelect(node.id)}>
          <span className="side-label">{node.title}</span>
          {children.length > 0 && <span className="side-hint">{children.length}</span>}
        </button>
      </div>
      {expanded && children.length > 0 && (
        <ul className="tree-list">
          {children.map((child) => (
            <TreeBranch
              key={child.id}
              node={child}
              depth={depth + 1}
              childrenOf={childrenOf}
              open={open}
              selected={selected}
              onToggle={onToggle}
              onSelect={onSelect}
            />
          ))}
        </ul>
      )}
    </li>
  );
}

function TreeTab({ workspace, data }: { workspace: Workspace; data: MemoryData }) {
  const nodes = useMemo(() => Object.values(data.nodes).filter((n) => n.kind === "topic"), [data.nodes]);
  // A node whose parent is not shown sits at the top level.
  const childrenOf = useMemo(() => {
    const map = new Map<string, MemoryNode[]>();
    for (const node of nodes) {
      const parent = node.parentId && data.nodes[node.parentId] ? node.parentId : "";
      map.set(parent, [...(map.get(parent) ?? []), node]);
    }
    for (const list of map.values()) list.sort(byTitle);
    return map;
  }, [nodes, data.nodes]);
  const roots = childrenOf.get("") ?? [];
  const [selected, setSelected] = useState<string | null>(null);
  const [open, setOpen] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState("");
  const needle = filter.trim().toLowerCase();
  const matches = needle
    ? nodes.filter((n) => [n.title, n.short, n.body].some((x) => x.toLowerCase().includes(needle))).sort(byTitle)
    : [];
  const current = (selected && data.nodes[selected]) || roots[0] || null;

  const toggle = (id: string) =>
    setOpen((was) => {
      const next = new Set(was);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  // Opening a node shows where it is in the tree.
  const select = (id: string) => {
    const node = data.nodes[id];
    if (!node) return;
    setSelected(id);
    if (node.kind === "topic") setOpen((was) => new Set([...was, ...ancestors(data, node).map((a) => a.id)]));
  };

  return (
    <div className="stack">
      <RememberBox workspace={workspace} />
      <p className="muted small">{t("memory.treeHelp")}</p>
      {nodes.length === 0 ? (
        <p className="empty">{t("memory.treeEmpty")}</p>
      ) : (
        <div className="knowledge-grid">
          <nav className="stack tight memory-tree" aria-label={t("memory.treeLabel")}>
            <input className="input" placeholder={t("memory.search")} value={filter} onChange={(e) => setFilter(e.target.value)} />
            {needle ? (
              matches.length === 0 ? (
                <p className="muted small">{t("memory.noMatch")}</p>
              ) : (
                <ul className="tree-list">
                  {matches.map((node) => (
                    <li key={node.id}>
                      <button className={`side-item ${current?.id === node.id ? "active" : ""}`} title={node.short} onClick={() => select(node.id)}>
                        <span className="side-label">{node.title}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              )
            ) : (
              <ul className="tree-list">
                {roots.map((node) => (
                  <TreeBranch
                    key={node.id}
                    node={node}
                    depth={0}
                    childrenOf={childrenOf}
                    open={open}
                    selected={current?.id ?? null}
                    onToggle={toggle}
                    onSelect={select}
                  />
                ))}
              </ul>
            )}
          </nav>
          {current && (
            <section className="topic-detail" key={current.id} aria-live="polite">
              {current.kind === "entity" ? (
                <EntityPanel workspace={workspace} data={data} node={current} onOpen={select} />
              ) : (
                <NodeDetail workspace={workspace} data={data} node={current} onOpen={select} />
              )}
            </section>
          )}
          {current && (
            <section className="graph-panel" aria-label={t("memory.graphTitle")}>
              <div className="row between wrap">
                <h3 className="graph-title">{t("memory.graphTitle")}</h3>
              </div>
              <MemoryGraph data={data} nodeId={current.id} onOpen={select} />
              <GraphLegend />
            </section>
          )}
        </div>
      )}
    </div>
  );
}

/** The current time, ticking every second while `on`. */
function useNow(on: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!on) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [on]);
  return now;
}

/** "12 s", "3 min" since `at`. */
function elapsed(at: string, now: number): string {
  const seconds = Math.max(0, Math.round((now - Date.parse(at)) / 1000));
  return seconds < 60 ? t("memory.act.seconds", { count: seconds }) : t("memory.act.minutes", { count: Math.floor(seconds / 60) });
}

type ManyBase =
  | "memory.act.readMany"
  | "memory.act.historyMany"
  | "memory.act.updateMany"
  | "memory.act.createMany"
  | "memory.act.moveMany"
  | "memory.act.deleteMany"
  | "memory.act.restoreMany"
  | "memory.act.linkMany";

/** « Lecture de « X » » for one named node, else « Lecture de 3 nœuds ». */
function nodesText(a: ConsolidationAction, one: Key, many: ManyBase): string {
  const count = Math.max(a.count, a.titles.length);
  const [title] = a.titles;
  return count <= 1 && title !== undefined ? t(one, { title }) : tn(many, count);
}

const WRITE_TEXTS: Record<string, [Key, ManyBase]> = {
  create: ["memory.act.createOne", "memory.act.createMany"],
  move: ["memory.act.moveOne", "memory.act.moveMany"],
  delete: ["memory.act.deleteOne", "memory.act.deleteMany"],
  restore: ["memory.act.restoreOne", "memory.act.restoreMany"],
  link: ["memory.act.linkOne", "memory.act.linkMany"],
  unlink: ["memory.act.linkOne", "memory.act.linkMany"],
  dismiss_link: ["memory.act.linkOne", "memory.act.linkMany"],
};

/** What a consolidation's tool call does, in a few words, from what the server saw. */
function actionText(a: ConsolidationAction): string {
  switch (a.tool) {
    case "memory_search":
      return t("memory.act.search", { query: a.keywords.join(" ") });
    case "memory_get":
      return nodesText(a, "memory.act.readOne", "memory.act.readMany");
    case "memory_tree":
      return a.count === 0 ? t("memory.act.tree") : nodesText(a, "memory.act.readOne", "memory.act.readMany");
    case "memory_history":
      return a.count === 0 ? t("memory.act.historyAll") : nodesText(a, "memory.act.historyOne", "memory.act.historyMany");
    case "memory_deleted":
      return t("memory.act.deleted");
    case "memory_write": {
      const [from] = a.titles;
      if (a.op === "merge" && a.target) {
        return a.count <= 1 && from !== undefined
          ? t("memory.act.mergeOne", { from, into: a.target })
          : tn("memory.act.mergeMany", Math.max(a.count, 1), { into: a.target });
      }
      const [one, many] = WRITE_TEXTS[a.op ?? ""] ?? ["memory.act.updateOne", "memory.act.updateMany"];
      return nodesText(a, one, many);
    }
    case "memory_entity":
      return a.titles[0] ? t("memory.act.entity", { title: a.titles[0] }) : t("tool.memory_entity");
    case "connector_list":
      return t("memory.act.connectors");
    case "connector_run": {
      const action = a.action ?? "";
      const connector = a.connector ?? t("memory.act.aConnection");
      if (action.includes("search") || action.endsWith("_list")) return t("memory.act.checkSearch", { connector });
      if (action.includes("read") || action.endsWith("_get")) {
        return action.includes("mail") ? tn("memory.act.readMail", a.count) : t("memory.act.checkRead", { connector });
      }
      return t("memory.act.check", { connector });
    }
    case "source_list":
      return t("memory.act.sources");
    case "source_read":
      return a.titles[0] ? t("memory.act.source", { title: a.titles[0] }) : t("tool.source_read");
    case "consolidation_done":
      return t("memory.act.done");
    default: {
      const key = `tool.${a.tool}`;
      return isKey(key) ? t(key) : a.tool;
    }
  }
}

/** A running consolidation: its step, what it does now (live), and its last actions. */
function ConsolidationProgress({ activity }: { activity: ConsolidationActivity }) {
  const [open, setOpen] = useState(false);
  const now = useNow(true);
  const running = activity.recent.find((a) => a.finishedAt === null);
  const counts: [Parameters<typeof tn>[0], number][] = [
    ["memory.count.read", activity.reads],
    ["memory.count.written", activity.writes],
    ["memory.count.merged", activity.merged],
    ["memory.count.searches", activity.searches],
    ["memory.count.checks", activity.checks],
  ];
  return (
    <>
      <span className="row consolidation-running">
        <Spinner />
        {t("memory.consolidatingStepOf", { step: activity.turn, max: activity.maxTurns })}
      </span>
      <span className="consolidation-now">
        <span className="consolidation-action">{running ? actionText(running) : t("memory.act.thinking")}</span>
        <span className="muted">
          {" · "}
          {t("memory.act.since", { time: elapsed(running?.startedAt ?? activity.idleSince ?? activity.turnStartedAt, now) })}
        </span>
        <button type="button" className="consolidation-toggle" aria-expanded={open} title={t("memory.act.logHelp")} onClick={() => setOpen((o) => !o)}>
          <Icon name={open ? "chevronDown" : "chevronRight"} size={13} />
          {t("memory.act.log")}
        </button>
      </span>
      {open && (
        <div className="consolidation-log">
          <ul>
            {activity.recent.map((a) => (
              <li key={a.id} className={a.failed ? "failed" : a.finishedAt === null ? "running" : undefined}>
                <span className="consolidation-log-text">{actionText(a)}</span>
                <span className="muted">
                  {a.finishedAt === null ? t("memory.act.running") : a.failed ? t("memory.act.failed") : t("memory.act.ago", { time: elapsed(a.startedAt, now) })}
                </span>
              </li>
            ))}
          </ul>
          <span className="small muted">
            {counts
              .filter(([, n]) => n > 0)
              .map(([base, n]) => tn(base, n))
              .join(" · ")}
          </span>
        </div>
      )}
    </>
  );
}

/** How many nodes, what waits for the consolidation, the last one, and the actions. */
function MemoryStatus({ workspace, data, onClear }: { workspace: Workspace; data: MemoryData; onClear: () => void }) {
  const [asking, setAsking] = useState(false);
  const [models, setModels] = useState(false);
  const [error, act] = useAct();
  const { current, last, lastDone, deletedChanges, activity } = data.consolidation;
  const topics = Object.values(data.nodes).filter((n) => n.kind === "topic");
  const pending = topics.reduce((sum, n) => sum + n.changes, 0) + Object.values(deletedChanges).reduce((sum, n) => sum + n, 0);
  const busy = asking || current !== null;
  const date = (at: string | null) => (at ? dateTimeFormat.format(new Date(at)) : "");
  return (
    <div className="memory-status">
      <div className="status-stats">
        <div className="stat">
          <span className="stat-value">{topics.length}</span>
          <span className="stat-label">{t("memory.statNodes", { count: topics.length })}</span>
        </div>
        <div className="stat">
          <span className="stat-value">{pending}</span>
          <span className="stat-label">{t("memory.statPending", { count: pending })}</span>
        </div>
        <div className="stat stat-wide">
          {current?.status === "running" && activity ? (
            <ConsolidationProgress activity={activity} />
          ) : current ? (
            <span className="row consolidation-running">
              <Spinner />
              {current.status !== "running"
                ? t("memory.consolidationQueued")
                : current.turns > 0
                  ? t("memory.consolidatingStep", { step: current.turns })
                  : t("memory.consolidating")}
            </span>
          ) : lastDone ? (
            <>
              <span className="stat-label">{t("memory.lastConsolidation", { date: date(lastDone.finishedAt) })}</span>
              <span className="status-summary">
                {lastDone.reviewed === 0 ? t("memory.consolidationNothing") : lastDone.summary || t("memory.consolidationDone")}
              </span>
              {lastDone.capped && <span className="small muted">{t("memory.consolidationCapped")}</span>}
            </>
          ) : (
            <span className="stat-label">{t("memory.neverConsolidated")}</span>
          )}
          {!current && last?.status === "failed" && (
            <span className="small error-text" title={last.error ?? ""}>
              {t("memory.consolidationFailed", { date: date(last.finishedAt) })}
            </span>
          )}
        </div>
      </div>
      <div className="row wrap status-actions">
        <Button
          variant="secondary"
          icon={busy ? undefined : "sparkle"}
          disabled={busy}
          title={t("memory.consolidateHelp")}
          onClick={() => {
            setAsking(true);
            void act(() => store.rpc.call("memory.consolidate", { workspaceId: workspace.id })).finally(() => setAsking(false));
          }}
        >
          {busy && <Spinner />}
          {t("memory.consolidate")}
        </Button>
        <Button
          variant="ghost"
          icon="refresh"
          disabled={busy}
          title={t("memory.consolidateAllHelp")}
          onClick={() => {
            setAsking(true);
            void act(() => store.rpc.call("memory.consolidate", { workspaceId: workspace.id, full: true })).finally(() => setAsking(false));
          }}
        >
          {t("memory.consolidateAll")}
        </Button>
        <Button variant="ghost" icon="sliders" aria-expanded={models} title={t("memory.modelsHelp")} onClick={() => setModels((m) => !m)}>
          {t("memory.models")}
        </Button>
        <Button variant="ghost" icon="trash" onClick={onClear}>
          {t("memory.clear")}
        </Button>
      </div>
      {models && <MemoryModels workspace={workspace} act={act} />}
      <ErrorNote error={error} />
    </div>
  );
}

/** The models of the memory's two jobs: filing (fast by default) and consolidating (balanced by default). */
function MemoryModels({ workspace, act }: { workspace: Workspace; act: (fn: () => Promise<unknown>) => Promise<void> }) {
  const save = (ingestModel: Workspace["ingestModel"], consolidationModel: Workspace["consolidationModel"]) =>
    act(() => run({ type: "workspace.setMemoryModels", commandId: newId("cmd"), workspaceId: workspace.id, ingestModel, consolidationModel }));
  return (
    <div className="memory-models">
      <span className="muted small">{t("memory.modelsHelp")}</span>
      <div className="row wrap">
        <label className="field">
          <span>{t("memory.ingestModel")}</span>
          <MemoryModelPicker
            workspace={workspace}
            label={t("memory.ingestModel")}
            defaultLabel={t("memory.modelFastDefault")}
            value={workspace.ingestModel}
            onChange={(m) => void save(m, workspace.consolidationModel)}
          />
        </label>
        <label className="field">
          <span>{t("memory.consolidationModel")}</span>
          <MemoryModelPicker
            workspace={workspace}
            label={t("memory.consolidationModel")}
            defaultLabel={t("memory.modelBalancedDefault")}
            value={workspace.consolidationModel}
            onChange={(m) => void save(workspace.ingestModel, m)}
          />
        </label>
      </div>
    </div>
  );
}

/** Empties the tree (and, if asked, the profile and the lexicon), after confirmation. */
function ClearMemory({ workspace, onClose }: { workspace: Workspace; onClose: () => void }) {
  const [profile, setProfile] = useState(false);
  const [lexicon, setLexicon] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, act] = useAct();
  return (
    <Dialog title={t("memory.clearTitle", { workspace: workspace.name })} onClose={onClose}>
      <div className="stack">
        <p className="muted">{t("memory.clearIntro")}</p>
        <div className="check-list">
          <label>
            <input type="checkbox" checked={profile} onChange={(e) => setProfile(e.target.checked)} />
            {t("memory.clearProfile")}
          </label>
          <label>
            <input type="checkbox" checked={lexicon} onChange={(e) => setLexicon(e.target.checked)} />
            {t("memory.clearLexicon")}
          </label>
        </div>
        <ErrorNote error={error} />
        <div className="row end">
          <Button variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="danger"
            icon="trash"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              void act(async () => {
                await run({ type: "memory.clear", commandId: newId("cmd"), workspaceId: workspace.id, profile, lexicon });
                onClose();
              }).finally(() => setBusy(false));
            }}
          >
            {t("memory.clearConfirm")}
          </Button>
        </div>
      </div>
    </Dialog>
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
                  : t("memory.linkQuestion", { a: from.title, relation: relation(edge), b: to.title })}
              </span>
              {edge.label && edge.kind !== "related" && <span className="muted small">{edge.label}</span>}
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

/** What the workspace remembers: profile, lexicon, the tree of knowledge, and links to confirm. */
export function MemoryPage({ workspace }: { workspace: Workspace }) {
  const data = useStore((s) => s.memory[workspace.id]);
  const [tab, setTab] = useState<Tab>("profile");
  const [clearing, setClearing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    store.loadMemory(workspace.id).catch((e) => setError(errorMessage(e)));
  }, [workspace.id]);
  const counts = useMemo(() => {
    const nodes = data ? Object.values(data.nodes) : [];
    return {
      profile: nodes.filter((n) => n.kind === "fact").length,
      lexicon: nodes.filter((n) => n.kind === "entity").length,
      tree: nodes.filter((n) => n.kind === "topic").length,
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
    { id: "tree", key: "memory.tabTree" },
    { id: "review", key: "memory.tabReview" },
  ];
  return (
    <div className="memory-page page">
      <div className={`memory-inner ${tab === "tree" ? "wide" : ""}`}>
        <div className="page-head">
          <span className="page-icon">
            <Icon name="memory" size={22} />
          </span>
          <div className="stack tight grow">
            <h1>{t("memory.title", { workspace: workspace.name })}</h1>
            <span className="muted">{t("memory.intro")}</span>
          </div>
        </div>
        <MemoryStatus workspace={workspace} data={data} onClear={() => setClearing(true)} />
        {clearing && <ClearMemory workspace={workspace} onClose={() => setClearing(false)} />}
        <Tabs tabs={tabs.map((x) => ({ id: x.id, label: t(x.key, { count: counts[x.id] }) }))} value={tab} onChange={setTab} />
        <div key={tab} className="page">
          {tab === "profile" && <ProfileTab workspace={workspace} data={data} />}
          {tab === "lexicon" && <LexiconTab workspace={workspace} data={data} />}
          {tab === "tree" && <TreeTab workspace={workspace} data={data} />}
          {tab === "review" && <ReviewTab workspace={workspace} data={data} />}
        </div>
      </div>
    </div>
  );
}
