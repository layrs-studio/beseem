import { buildCanvasDocument, taskRunInfo, type CanvasRequest } from "@beseem/contracts";
import textFont from "@fontsource-variable/dm-sans/files/dm-sans-latin-wght-normal.woff2?inline";
import displayFont from "@fontsource-variable/fraunces/files/fraunces-latin-wght-normal.woff2?inline";
import { useEffect, useMemo, useRef, useState } from "react";
import type { CallReply } from "@beseem/contracts";
import { t, tm } from "../i18n/index.ts";
import { openExternal } from "../state/external.ts";
import { newId, run, store } from "../state/store.ts";

const ASK_MIN_INTERVAL_MS = 3000;

/** The app's fonts, embedded: a canvas cannot load anything from outside. */
export const FONT_FACES =
  `@font-face{font-family:"Fraunces Variable";font-weight:100 900;font-display:swap;src:url(${displayFont}) format("woff2")}` +
  `@font-face{font-family:"DM Sans Variable";font-weight:100 1000;font-display:swap;src:url(${textFont}) format("woff2")}`;
/** Background calls a canvas may start per minute (tasks and other views' actions). */
const CALLS_PER_MINUTE = 20;

/** The value of a finished call, or an error the canvas can show. */
function settle(reply: CallReply): unknown {
  if (reply.error) throw new Error(tm(reply.error));
  if (reply.status === "failed" || reply.status === "interrupted" || reply.status === "cancelled") {
    throw new Error(t(`runStatus.${reply.status}`));
  }
  // Still running after the wait limit: the result will land in the store.
  return reply.value ?? null;
}

function hasActiveRun(viewId: string): boolean {
  return Object.values(store.getState().runs).some(
    (r) => r.viewId === viewId && r.kind !== "task" && (r.status === "queued" || r.status === "running"),
  );
}

/**
 * Renders a view's canvas in a sandboxed iframe (opaque origin: no access to the app,
 * its cookies or its socket) and answers the canvas' `window.beseem` requests.
 *
 * Each rendered document gets a fresh nonce. If the frame loads a second time (the
 * canvas navigated or reloaded itself), it is reset to its own document with a new
 * nonce, so a foreign page can never use the bridge.
 */
export function Canvas({ viewId, html }: { viewId: string; html: string }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [generation, setGeneration] = useState(0);
  const nonce = useMemo(() => crypto.randomUUID(), [html, generation]);
  const doc = useMemo(() => buildCanvasDocument(html, nonce, FONT_FACES), [html, nonce]);
  const loads = useRef(0);
  // Fades in once, on the first load; later versions swap in place.
  const [ready, setReady] = useState(false);
  const lastAsk = useRef(0);
  const calls = useRef<number[]>([]);
  /** Connector events this canvas listens to ("connectorId|event"). */
  const watched = useRef(new Set<string>());

  useEffect(() => {
    loads.current = 0;
  }, [doc]);

  useEffect(() => {
    const reply = (message: { id: number; ok: true; result: unknown } | { id: number; ok: false; error: string }) =>
      frame.current?.contentWindow?.postMessage({ beseem: 1, nonce, ...message }, "*");

    const onMessage = async (event: MessageEvent) => {
      if (event.source !== frame.current?.contentWindow) return;
      const data = event.data as CanvasRequest;
      if (!data || data.beseem !== 1 || data.nonce !== nonce || typeof data.id !== "number") return;
      try {
        let result: unknown = null;
        switch (data.method) {
          case "store.get": {
            const entries = await store.rpc.call("store.list", { viewId });
            result = entries.find((e) => e.key === String(data.params.key))?.value ?? null;
            break;
          }
          case "store.set":
            await store.rpc.call("store.set", {
              viewId,
              key: String(data.params.key),
              value: data.params.value ?? null,
            });
            result = true;
            break;
          case "store.list":
            result = await store.rpc.call("store.list", { viewId });
            break;
          case "ask": {
            // The AI may only be asked from a real click, never in a loop.
            if (!navigator.userActivation?.isActive) throw new Error("ask() must follow a user click.");
            if (Date.now() - lastAsk.current < ASK_MIN_INTERVAL_MS) throw new Error("Too many requests in a short time.");
            if (hasActiveRun(viewId)) throw new Error("The AI is already working on this view.");
            lastAsk.current = Date.now();
            await run({
              type: "view.sendMessage",
              commandId: newId("cmd"),
              viewId,
              runId: newId("run"),
              text: String(data.params.text ?? "").slice(0, 20000),
            });
            result = true;
            break;
          }
          case "open": {
            // A link the user clicked (an e-mail in its webmail): https only, in a new tab.
            if (!navigator.userActivation?.isActive) throw new Error("open() must follow a user click.");
            const url = new URL(String(data.params.url ?? ""));
            if (url.protocol !== "https:" || url.username || url.password) throw new Error("Only https links can be opened.");
            await openExternal(url.href);
            result = true;
            break;
          }
          case "tasks.run":
          case "views.call":
          case "connectors.call": {
            const now = Date.now();
            calls.current = calls.current.filter((at) => now - at < 60_000);
            if (calls.current.length >= CALLS_PER_MINUTE) throw new Error("Too many background calls; wait a minute.");
            calls.current.push(now);
            const reply =
              data.method === "tasks.run"
                ? await store.rpc.call("tasks.run", { viewId, taskId: String(data.params.taskId), input: data.params.input ?? {} })
                : data.method === "connectors.call"
                  ? await store.rpc.call("connectors.call", {
                      viewId,
                      connectorId: String(data.params.connectorId),
                      actionId: String(data.params.actionId),
                      input: data.params.input ?? {},
                      idempotencyKey: typeof data.params.idempotencyKey === "string" ? data.params.idempotencyKey : null,
                    })
                  : await store.rpc.call("actions.call", {
                    callerViewId: viewId,
                    viewId: String(data.params.viewId),
                    actionId: String(data.params.actionId),
                    input: data.params.input ?? {},
                  });
            result = settle(reply);
            break;
          }
          case "tasks.active":
            result = await store.rpc.call("tasks.active", { viewId });
            break;
          case "sources.get":
            result = await store.rpc.call("sources.get", { viewId, sourceId: String(data.params.sourceId) });
            break;
          case "connectors.watch": {
            const connectorId = String(data.params.connectorId);
            const event = String(data.params.event);
            await store.rpc.call("connectors.watch", { viewId, connectorId, event });
            watched.current.add(`${connectorId}|${event}`);
            result = true;
            break;
          }
          default:
            throw new Error(`Unknown method: ${String(data.method)}`);
        }
        reply({ id: data.id, ok: true, result });
      } catch (error) {
        reply({ id: data.id, ok: false, error: error instanceof Error ? error.message : String(error) });
      }
    };

    window.addEventListener("message", onMessage);
    const offStore = store.onStoreChange((changedViewId, key) => {
      if (changedViewId === viewId) {
        frame.current?.contentWindow?.postMessage({ beseem: 1, nonce, push: "store.changed", key }, "*");
      }
    });
    const offSources = store.onSourceChange((source) => {
      if (source.workspaceId === store.getState().views[viewId]?.workspaceId) {
        frame.current?.contentWindow?.postMessage({ beseem: 1, nonce, push: "source.changed", sourceId: source.id }, "*");
      }
    });
    const offRuns = store.onRunChange((run) => {
      if (run.viewId === viewId && run.kind === "task") {
        frame.current?.contentWindow?.postMessage({ beseem: 1, nonce, push: "task.changed", run: taskRunInfo(run, store.runActivity(run.id)) }, "*");
      }
    });
    const offEvents = store.onConnectorEvents((events) => {
      const groups = new Map<string, unknown[]>();
      for (const e of events) {
        const key = `${e.connectorId}|${e.kind}`;
        if (watched.current.has(key)) groups.set(key, [...(groups.get(key) ?? []), e.data]);
      }
      for (const [key, items] of groups) {
        const [connectorId, event] = key.split("|");
        frame.current?.contentWindow?.postMessage({ beseem: 1, nonce, push: "connector.event", connectorId, event, items }, "*");
      }
    });
    // The server forgets an interest after three minutes: renewed while the canvas is open.
    const renew = setInterval(() => {
      for (const key of watched.current) {
        const [connectorId = "", event = ""] = key.split("|");
        store.rpc.call("connectors.watch", { viewId, connectorId, event }).catch(() => watched.current.delete(key));
      }
    }, 60_000);
    return () => {
      window.removeEventListener("message", onMessage);
      offStore();
      offEvents();
      offSources();
      offRuns();
      clearInterval(renew);
      // A new document (version, reload) subscribes again.
      watched.current = new Set();
    };
  }, [viewId, nonce]);

  return (
    <iframe
      key={generation}
      ref={frame}
      className={`canvas ${ready ? "ready" : ""}`}
      title={t("canvas.title")}
      // allow-forms keeps submit events working; CSP form-action 'none' blocks real submissions.
      sandbox="allow-scripts allow-forms allow-modals"
      srcDoc={doc}
      onLoad={() => {
        loads.current += 1;
        setReady(true);
        if (loads.current > 1) setGeneration((g) => g + 1);
      }}
    />
  );
}
