/**
 * The bridge between a view's canvas (a sandboxed iframe, opaque origin, no network
 * access to the app) and the host window. The canvas only talks to the host through
 * `window.beseem`, which posts messages to the parent.
 */

export type CanvasRequestMethod = "store.get" | "store.set" | "store.list" | "ask";

export interface CanvasRequest {
  beseem: 1;
  id: number;
  method: CanvasRequestMethod;
  params: Record<string, unknown>;
}

export type CanvasResponse =
  | { beseem: 1; id: number; ok: true; result: unknown }
  | { beseem: 1; id: number; ok: false; error: string };

export interface CanvasPush {
  beseem: 1;
  push: "store.changed";
  key: string;
}

/** API description given to the AI so it can use the bridge from the canvas. */
export const CANVAS_API_DOC = `window.beseem (available in the canvas):
- await beseem.store.get(key)            -> stored JSON value or null
- await beseem.store.set(key, value)     -> saves a JSON value for this view
- await beseem.store.list()              -> [{ key, value, updatedAt }]
- beseem.store.onChange((key) => {...})  -> called when a value changes (from the AI or another window)
- await beseem.ask(text)                 -> sends a request to the view's AI, as if typed in the prompt box
The canvas has no network access: all data goes through beseem.store.`;

/** Script injected at the top of every canvas document. Must stay dependency-free. */
export const CANVAS_BRIDGE_SCRIPT = `(() => {
  let nextId = 1;
  const pending = new Map();
  const listeners = new Set();
  window.addEventListener("message", (event) => {
    const data = event.data;
    if (!data || data.beseem !== 1) return;
    if (data.push === "store.changed") { listeners.forEach((fn) => { try { fn(data.key); } catch (e) { console.error(e); } }); return; }
    const entry = pending.get(data.id);
    if (!entry) return;
    pending.delete(data.id);
    data.ok ? entry.resolve(data.result) : entry.reject(new Error(data.error));
  });
  const call = (method, params) => new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });
    parent.postMessage({ beseem: 1, id, method, params }, "*");
  });
  window.beseem = Object.freeze({
    store: Object.freeze({
      get: (key) => call("store.get", { key }),
      set: (key, value) => call("store.set", { key, value }),
      list: () => call("store.list", {}),
      onChange: (fn) => { listeners.add(fn); return () => listeners.delete(fn); },
    }),
    ask: (text) => call("ask", { text }),
  });
})();`;

/** Wraps a canvas document with the bridge and a strict CSP (no network). */
export function buildCanvasDocument(html: string): string {
  const csp =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:";
  const head = `<meta http-equiv="Content-Security-Policy" content="${csp}"><script>${CANVAS_BRIDGE_SCRIPT}</script>`;
  if (/<head[^>]*>/i.test(html)) return html.replace(/<head[^>]*>/i, (m) => `${m}${head}`);
  if (/<html[^>]*>/i.test(html)) return html.replace(/<html[^>]*>/i, (m) => `${m}<head>${head}</head>`);
  return `<!doctype html><html><head><meta charset="utf-8">${head}</head><body>${html}</body></html>`;
}
