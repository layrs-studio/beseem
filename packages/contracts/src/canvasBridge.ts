import { CANVAS_THEME_CSS } from "./canvasTheme";
import type { Run, RunActivity, TaskRunInfo } from "./generated/index";

/**
 * The bridge between a view's canvas (a sandboxed iframe, opaque origin, no network
 * access) and the host window. The canvas only talks to the host through
 * `window.beseem`, which posts messages to the parent.
 *
 * Every document gets a random nonce: requests, replies and pushes carry it, so a
 * reply meant for a previous version of the canvas, or a document the frame
 * navigated to, is never mixed up with the current one.
 */

export type CanvasRequestMethod =
  | "store.get"
  | "store.set"
  | "store.list"
  | "ask"
  | "open"
  | "tasks.run"
  | "tasks.active"
  | "views.call"
  | "connectors.call"
  | "connectors.watch"
  | "sources.get";

export interface CanvasRequest {
  beseem: 1;
  nonce: string;
  id: number;
  method: CanvasRequestMethod;
  params: Record<string, unknown>;
}

export type CanvasResponse =
  | { beseem: 1; nonce: string; id: number; ok: true; result: unknown }
  | { beseem: 1; nonce: string; id: number; ok: false; error: string };

export type CanvasPush =
  | { beseem: 1; nonce: string; push: "store.changed"; key: string }
  | { beseem: 1; nonce: string; push: "connector.event"; connectorId: string; event: string; items: unknown[] }
  | { beseem: 1; nonce: string; push: "source.changed"; sourceId: string }
  | { beseem: 1; nonce: string; push: "task.changed"; run: TaskRunInfo };

/** A task run as a canvas sees it (same shape as the server's `tasks.active`), with
 * its live activity while it runs. */
export function taskRunInfo(run: Run, activity: RunActivity | null = null): TaskRunInfo {
  const events = (run.taskInput as { events?: unknown } | null | undefined)?.events;
  return {
    runId: run.id,
    taskId: run.taskId,
    status: run.status,
    createdAt: run.createdAt,
    startedAt: run.startedAt,
    finishedAt: run.completedAt,
    items: Array.isArray(events) ? events.length : null,
    activity: run.status === "queued" || run.status === "running" ? activity : null,
  };
}

/** API description given to the AI so it can use the bridge from the canvas. */
export const CANVAS_API_DOC = `window.beseem (available in the canvas):
- await beseem.store.get(key)            -> stored JSON value or null
- await beseem.store.set(key, value)     -> saves a JSON value for this view
- await beseem.store.list()              -> [{ key, value, updatedAt }]
- beseem.store.onChange((key) => {...})  -> called when a value changes (from the AI or another window)
- await beseem.ask(text)                 -> sends a request to the view's AI; only allowed right after a user click, never automatically
- await beseem.open(url)                 -> opens an https link (an e-mail's webLink…) in a new tab of the user's browser; only right after a user click
- await beseem.tasks.run(taskId, input)  -> runs one of this view's tasks in the background and resolves with its result (also saved under the task's output key); can take a minute
- await beseem.tasks.active()            -> this view's task runs queued or running, plus those that ended in the last 10 minutes, oldest first: [{ runId, taskId, status ("queued"|"running"|"completed"|"failed"|"interrupted"|"cancelled"), createdAt, startedAt, finishedAt, items, activity }]; items = how many entries its \`events\` input holds when connector events started it, else null; activity (while it runs, else null) = what the server saw it do: { current: { tool, action, connector, startedAt, running } (the tool call running now, else the last one; action and connector name for connector_run, e.g. "gmail_search"), calls, searches, reads (items read by connector actions), ingestsPending, ingestsDone (memory_ingest), storeWrites, since }. Use it (with store.list()'s updatedAt, set by the server) to show progress computed from facts rather than from what the AI reports.
- beseem.tasks.onChange((run) => {...})  -> called with a run (same shape) each time a task run of this view is queued, starts or ends, whatever started it (a click, a schedule, a connector event), and when its activity changes (about once a second at most); returns a function that stops listening
- await beseem.views.call(viewId, actionId, input) -> calls an action another view exposes (declare it first with action_use)
- await beseem.connectors.call(connectorId, actionId, input, { idempotencyKey }) -> runs an action of a connection this view may use (connector_list) (can take up to a minute; a writing action needs the user's approval; pass an idempotencyKey for writes so a repeated click never acts twice)
- await beseem.sources.get(sourceId)      -> { data, syncedAt, status, error } of a workspace source (source_list): data a connector refreshes on a schedule, shared by the workspace's views; data is null before its first refresh
- beseem.sources.onChange((sourceId) => {...}) -> called when a source of the workspace has new data
- beseem.connectors.on(connectorId, event, (items) => {...}) -> while the view is open, called with the new items when a connector reports an event ("mail.new", "calendar.changed", "drive.changed"; connector_list gives each connector's events), checked every minute, without any AI; returns a function that stops listening. For work that must happen even when the view is closed, use a task with a connector_event trigger instead.
The canvas has no network access and cannot submit forms to a server or navigate away (beseem.open opens links outside): all data goes through beseem.store. Handle form submit events in JS (event.preventDefault()).`;

/** Script injected at the top of every canvas document. Must stay dependency-free. */
export function canvasBridgeScript(nonce: string): string {
  return `(() => {
  const NONCE = ${JSON.stringify(nonce)};
  let nextId = 1;
  const pending = new Map();
  const listeners = new Set();
  const eventListeners = new Set();
  const sourceListeners = new Set();
  const taskListeners = new Set();
  window.addEventListener("message", (event) => {
    if (event.source !== parent) return;
    const data = event.data;
    if (!data || data.beseem !== 1 || data.nonce !== NONCE) return;
    if (data.push === "store.changed") { listeners.forEach((fn) => { try { fn(data.key); } catch (e) { console.error(e); } }); return; }
    if (data.push === "task.changed") { taskListeners.forEach((fn) => { try { fn(data.run); } catch (e) { console.error(e); } }); return; }
    if (data.push === "source.changed") { sourceListeners.forEach((fn) => { try { fn(data.sourceId); } catch (e) { console.error(e); } }); return; }
    if (data.push === "connector.event") {
      eventListeners.forEach((l) => { if (l.connectorId === data.connectorId && l.event === data.event) { try { l.fn(data.items); } catch (e) { console.error(e); } } });
      return;
    }
    const entry = pending.get(data.id);
    if (!entry) return;
    pending.delete(data.id);
    data.ok ? entry.resolve(data.result) : entry.reject(new Error(data.error));
  });
  const call = (method, params) => new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });
    parent.postMessage({ beseem: 1, nonce: NONCE, id, method, params }, "*");
  });
  window.beseem = Object.freeze({
    store: Object.freeze({
      get: (key) => call("store.get", { key }),
      set: (key, value) => call("store.set", { key, value }),
      list: () => call("store.list", {}),
      onChange: (fn) => { listeners.add(fn); return () => listeners.delete(fn); },
    }),
    ask: (text) => call("ask", { text }),
    open: (url) => call("open", { url }),
    tasks: Object.freeze({
      run: (taskId, input) => call("tasks.run", { taskId, input }),
      active: () => call("tasks.active", {}),
      onChange: (fn) => { taskListeners.add(fn); return () => taskListeners.delete(fn); },
    }),
    sources: Object.freeze({
      get: (sourceId) => call("sources.get", { sourceId }),
      onChange: (fn) => { sourceListeners.add(fn); return () => sourceListeners.delete(fn); },
    }),
    views: Object.freeze({ call: (viewId, actionId, input) => call("views.call", { viewId, actionId, input }) }),
    connectors: Object.freeze({
      call: (connectorId, actionId, input, options) => call("connectors.call", { connectorId, actionId, input, idempotencyKey: options && options.idempotencyKey }),
      on: (connectorId, event, fn) => {
        const entry = { connectorId, event, fn };
        eventListeners.add(entry);
        call("connectors.watch", { connectorId, event }).catch((e) => console.error(e));
        return () => eventListeners.delete(entry);
      },
    }),
  });
})();`;
}

const CSP = [
  "default-src 'none'",
  "script-src 'unsafe-inline'",
  "style-src 'unsafe-inline'",
  "img-src data: blob:",
  "font-src data:",
  "media-src data: blob:",
  // Not covered by default-src: forms and <base> must be locked explicitly.
  "form-action 'none'",
  "base-uri 'none'",
].join("; ");

/**
 * Wraps a canvas document with the bridge, the design kit and a strict CSP (no network).
 * `fontFaces` carries @font-face rules with embedded (data:) fonts, given by the host.
 */
export function buildCanvasDocument(html: string, nonce: string, fontFaces = ""): string {
  // The kit comes first: the view's own styles override it.
  const head = `<meta http-equiv="Content-Security-Policy" content="${CSP}"><style id="beseem-theme">${fontFaces}${CANVAS_THEME_CSS}</style><script>${canvasBridgeScript(nonce)}</script>`;
  // `\b` would also match <header>; a CSP meta outside <head> is ignored by browsers.
  if (/<head(\s[^>]*)?>/i.test(html)) return html.replace(/<head(\s[^>]*)?>/i, (m) => `${m}${head}`);
  if (/<html(\s[^>]*)?>/i.test(html)) return html.replace(/<html(\s[^>]*)?>/i, (m) => `${m}<head>${head}</head>`);
  return `<!doctype html><html><head><meta charset="utf-8">${head}</head><body>${html}</body></html>`;
}
