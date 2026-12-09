import type { MemoryEdge, MemoryNode } from "@beseem/contracts";
import { useMemo, type KeyboardEvent } from "react";
import { t, type Key } from "../i18n/index.ts";
import type { MemoryData } from "../state/store.ts";

/** Neighbours shown per group around the selected node; the rest is counted. */
const CHILD_CAP = 6;
const LINK_CAP = 6;
/** Second-level neighbours, per first-level node and in all. */
const SECOND_PER_ANCHOR = 2;
const SECOND_CAP = 8;
const RELAX_STEPS = 80;
/** How far apart two nodes keep (their labels are wide and short). */
const SPACE_X = 96;
const SPACE_Y = 36;

type Role = "center" | "ancestor" | "child" | "link" | "more";

interface GNode {
  id: string;
  title: string;
  kind: "topic" | "entity";
  role: Role;
  level: 0 | 1 | 2;
  /** First-level node it hangs from (second level). */
  anchor?: string;
  /** "+N" nodes: how many are not shown. */
  count?: number;
  x: number;
  y: number;
}

interface GEdge {
  id: string;
  from: string;
  to: string;
  /** Parent/child in the tree, or a link across it. */
  tree: boolean;
  label: string;
}

const relation = (edge: MemoryEdge) => (edge.kind === "related" && edge.label ? edge.label : t(`edge.${edge.kind}` as Key));

function linksOf(data: MemoryData, id: string): { edge: MemoryEdge; other: MemoryNode }[] {
  const out: { edge: MemoryEdge; other: MemoryNode }[] = [];
  for (const edge of Object.values(data.edges)) {
    if (edge.status === "rejected" || (edge.from !== id && edge.to !== id)) continue;
    const other = data.nodes[edge.from === id ? edge.to : edge.from];
    if (other && other.kind !== "fact") out.push({ edge, other });
  }
  return out.sort((a, b) => a.other.title.localeCompare(b.other.title));
}

function childrenOf(data: MemoryData, id: string): MemoryNode[] {
  return Object.values(data.nodes)
    .filter((n) => n.kind === "topic" && n.parentId === id)
    .sort((a, b) => a.title.localeCompare(b.title));
}

/** The selected node, its parent chain, children and links, and theirs, capped. */
function neighbourhood(data: MemoryData, centerId: string): { nodes: GNode[]; edges: GEdge[] } {
  const center = data.nodes[centerId];
  if (!center) return { nodes: [], edges: [] };
  const nodes = new Map<string, GNode>();
  const edges = new Map<string, GEdge>();
  const add = (n: MemoryNode, role: Role, level: 0 | 1 | 2, anchor?: string) => {
    if (nodes.has(n.id)) return false;
    nodes.set(n.id, { id: n.id, title: n.title, kind: n.kind === "entity" ? "entity" : "topic", role, level, anchor, x: 0, y: 0 });
    return true;
  };
  const tree = (parent: string, child: string) => edges.set(`t:${parent}:${child}`, { id: `t:${parent}:${child}`, from: parent, to: child, tree: true, label: "" });
  const link = (edge: MemoryEdge) => edges.set(edge.id, { id: edge.id, from: edge.from, to: edge.to, tree: false, label: relation(edge) });
  const more = (id: string, count: number, level: 1 | 2, anchor?: string) =>
    nodes.set(id, { id, title: `+${count}`, kind: "topic", role: "more", level, anchor, count, x: 0, y: 0 });

  add(center, "center", 0);
  // The parent chain, two levels up.
  const parent = center.parentId ? data.nodes[center.parentId] : undefined;
  if (parent) {
    add(parent, "ancestor", 1);
    tree(parent.id, center.id);
    const grand = parent.parentId ? data.nodes[parent.parentId] : undefined;
    if (grand) {
      add(grand, "ancestor", 2, parent.id);
      tree(grand.id, parent.id);
    }
  }
  const children = center.kind === "topic" ? childrenOf(data, center.id) : [];
  for (const child of children.slice(0, CHILD_CAP)) {
    add(child, "child", 1);
    tree(center.id, child.id);
  }
  if (children.length > CHILD_CAP) more(`more:children`, children.length - CHILD_CAP, 1);
  const links = linksOf(data, center.id).filter((l) => !nodes.has(l.other.id) || l.other.id === parent?.id);
  let shownLinks = 0;
  for (const { edge, other } of links) {
    if (shownLinks >= LINK_CAP) break;
    if (add(other, "link", 1)) shownLinks += 1;
    link(edge);
  }
  const hiddenLinks = links.filter((l) => !nodes.has(l.other.id)).length;
  if (hiddenLinks > 0) more(`more:links`, hiddenLinks, 1);

  // Second level: what the first-level nodes (but the parent) contain and link to.
  let second = 0;
  let hiddenSecond = 0;
  for (const first of [...nodes.values()].filter((n) => n.level === 1 && n.role !== "ancestor" && n.role !== "more")) {
    const around: { node: MemoryNode; edge?: MemoryEdge }[] = [
      ...(first.kind === "topic" ? childrenOf(data, first.id).map((node) => ({ node })) : []),
      ...linksOf(data, first.id).map(({ edge, other }) => ({ node: other, edge })),
    ];
    let here = 0;
    for (const { node, edge } of around) {
      if (nodes.has(node.id)) {
        // Two shown nodes that are linked: draw the link too.
        if (edge && node.id !== center.id) link(edge);
        continue;
      }
      if (here >= SECOND_PER_ANCHOR || second >= SECOND_CAP) {
        hiddenSecond += 1;
        continue;
      }
      add(node, edge ? "link" : "child", 2, first.id);
      if (edge) link(edge);
      else tree(first.id, node.id);
      here += 1;
      second += 1;
    }
  }
  if (hiddenSecond > 0) more(`more:second`, hiddenSecond, 2);
  return { nodes: [...nodes.values()], edges: [...edges.values()] };
}

/** Radial placement: the parent above, the rest of the first level around, the second
 *  level further out near what it hangs from; then a fixed number of steps pushes
 *  apart what overlaps. */
function layout(nodes: GNode[]): GNode[] {
  const first = nodes.filter((n) => n.level === 1);
  const ancestor = first.find((n) => n.role === "ancestor");
  const others = first.filter((n) => n !== ancestor);
  const r1 = Math.max(105, (first.length * 50) / (2 * Math.PI));
  const r2 = r1 + 80;
  const angle = new Map<string, number>();
  const top = -Math.PI / 2;
  if (ancestor) angle.set(ancestor.id, top);
  // The others share the circle, leaving the top to the parent when there is one.
  others.forEach((n, i) => {
    const a = ancestor ? top + Math.PI * 0.2 + (Math.PI * 1.6 * (i + 0.5)) / others.length : top + (2 * Math.PI * i) / others.length;
    angle.set(n.id, a);
  });
  const sector = Math.min((2 * Math.PI) / Math.max(1, first.length), 1.1);
  const placed = nodes.map((n) => ({ ...n }));
  const byAnchor = new Map<string, GNode[]>();
  for (const n of placed.filter((x) => x.level === 2)) byAnchor.set(n.anchor ?? "", [...(byAnchor.get(n.anchor ?? "") ?? []), n]);
  for (const n of placed) {
    if (n.level === 0) continue;
    if (n.level === 1) {
      const a = angle.get(n.id) ?? 0;
      n.x = r1 * Math.cos(a);
      n.y = r1 * Math.sin(a);
      continue;
    }
    const group = byAnchor.get(n.anchor ?? "") ?? [n];
    const base = n.anchor ? (angle.get(n.anchor) ?? Math.PI / 2) : Math.PI / 2;
    const i = group.indexOf(n);
    const a = base + (group.length > 1 ? sector * (i / (group.length - 1) - 0.5) : 0);
    n.x = r2 * Math.cos(a);
    n.y = r2 * Math.sin(a);
  }
  // Labels are wide: nodes keep apart horizontally more than vertically.
  for (let step = 0; step < RELAX_STEPS; step++) {
    for (let i = 0; i < placed.length; i++) {
      for (let j = i + 1; j < placed.length; j++) {
        const a = placed[i]!;
        const b = placed[j]!;
        const dx = (b.x - a.x) / SPACE_X;
        const dy = (b.y - a.y) / SPACE_Y;
        // Two nodes on the same spot part sideways.
        const d = Math.hypot(dx, dy) || 0.01;
        if (d >= 1) continue;
        const push = (1 - d) / 2;
        const ux = ((dx || 0.01) / d) * push * SPACE_X;
        const uy = (dy / d) * push * SPACE_Y;
        if (a.level !== 0) {
          a.x -= ux;
          a.y -= uy;
        }
        if (b.level !== 0) {
          b.x += ux;
          b.y += uy;
        }
      }
    }
  }
  return placed;
}

const RADIUS: Record<0 | 1 | 2, number> = { 0: 15, 1: 10, 2: 7 };

function shorten(text: string, max: number): string {
  return text.length <= max ? text : `${text.slice(0, max - 1).trimEnd()}…`;
}

/** The graph around the selected node: parents and children (solid), links (dashed). */
export function MemoryGraph({ data, nodeId, onOpen }: { data: MemoryData; nodeId: string; onOpen: (id: string) => void }) {
  const { nodes, edges } = useMemo(() => {
    const around = neighbourhood(data, nodeId);
    return { nodes: layout(around.nodes), edges: around.edges };
  }, [data, nodeId]);
  const at = new Map(nodes.map((n) => [n.id, n]));
  if (nodes.length <= 1) {
    return <p className="muted small graph-empty">{t("memory.graphAlone")}</p>;
  }
  const xs = nodes.map((n) => n.x);
  const ys = nodes.map((n) => n.y);
  const pad = { x: 58, top: 22, bottom: 30 };
  const minX = Math.min(...xs) - pad.x;
  const minY = Math.min(...ys) - pad.top;
  const width = Math.max(...xs) - minX + pad.x;
  const height = Math.max(...ys) - minY + pad.bottom;
  const key = (id: string) => (e: KeyboardEvent) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onOpen(id);
    }
  };
  return (
    <svg className="memory-graph" viewBox={`${minX} ${minY} ${width} ${height}`} role="group" aria-label={t("memory.graphLabel")}>
      <g className="graph-edges">
        {edges.map((edge) => {
          const a = at.get(edge.from);
          const b = at.get(edge.to);
          if (!a || !b) return null;
          const mx = (a.x + b.x) / 2;
          const my = (a.y + b.y) / 2;
          return (
            <g key={edge.id} className={`graph-edge ${edge.tree ? "tree" : "link"}`}>
              {!edge.tree && <title>{`${a.title} — ${edge.label} — ${b.title}`}</title>}
              <line className="graph-hit" x1={a.x} y1={a.y} x2={b.x} y2={b.y} />
              <line className="graph-line" x1={a.x} y1={a.y} x2={b.x} y2={b.y} />
              {!edge.tree && edge.label && (
                <text className="graph-edge-label" x={mx} y={my - 5} textAnchor="middle">
                  {shorten(edge.label, 28)}
                </text>
              )}
            </g>
          );
        })}
      </g>
      {nodes.map((n) => {
        const r = RADIUS[n.level];
        if (n.role === "more") {
          return (
            <g key={n.id} className="graph-node more" transform={`translate(${n.x} ${n.y})`} role="img" aria-label={t("memory.graphMore", { count: n.count ?? 0 })}>
              <rect x={-17} y={-10} width={34} height={20} rx={10} />
              <text y={4} textAnchor="middle">
                {n.title}
              </text>
            </g>
          );
        }
        const label = shorten(n.title, n.level === 0 ? 26 : n.level === 1 ? 18 : 15);
        const kind = t(n.kind === "entity" ? "memory.graphEntity" : "memory.graphTopic");
        return (
          <g
            key={n.id}
            className={`graph-node ${n.kind} ${n.role} level-${n.level}`}
            transform={`translate(${n.x} ${n.y})`}
            tabIndex={n.level === 0 ? -1 : 0}
            role={n.level === 0 ? "img" : "link"}
            aria-label={`${n.title} (${kind})`}
            onClick={n.level === 0 ? undefined : () => onOpen(n.id)}
            onKeyDown={n.level === 0 ? undefined : key(n.id)}
          >
            <title>{n.title}</title>
            {n.kind === "entity" ? (
              <rect className="graph-shape" x={-r} y={-r} width={r * 2} height={r * 2} rx={r * 0.45} />
            ) : (
              <circle className="graph-shape" r={r} />
            )}
            <text className="graph-label" y={r + 14} textAnchor="middle">
              {label}
            </text>
          </g>
        );
      })}
    </svg>
  );
}

/** What the lines and shapes of the graph mean. */
export function GraphLegend() {
  return (
    <div className="graph-legend muted small">
      <span>
        <svg width="26" height="8" aria-hidden="true">
          <line x1="1" y1="4" x2="25" y2="4" className="legend-tree" />
        </svg>
        {t("memory.legendTree")}
      </span>
      <span>
        <svg width="26" height="8" aria-hidden="true">
          <line x1="1" y1="4" x2="25" y2="4" className="legend-link" />
        </svg>
        {t("memory.legendLink")}
      </span>
      <span>
        <svg width="12" height="12" aria-hidden="true">
          <circle cx="6" cy="6" r="5" className="legend-topic" />
        </svg>
        {t("memory.graphTopic")}
      </span>
      <span>
        <svg width="12" height="12" aria-hidden="true">
          <rect x="1" y="1" width="10" height="10" rx="3" className="legend-entity" />
        </svg>
        {t("memory.graphEntity")}
      </span>
    </div>
  );
}
