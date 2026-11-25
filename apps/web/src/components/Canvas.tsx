import { buildCanvasDocument, type CanvasRequest } from "@beseem/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { t } from "../i18n/index.ts";
import { newId, run, store } from "../state/store.ts";

const ASK_MIN_INTERVAL_MS = 3000;

function hasActiveRun(viewId: string): boolean {
  return Object.values(store.getState().runs).some(
    (r) => r.viewId === viewId && (r.status === "queued" || r.status === "running"),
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
  const doc = useMemo(() => buildCanvasDocument(html, nonce), [html, nonce]);
  const loads = useRef(0);
  const lastAsk = useRef(0);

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
    return () => {
      window.removeEventListener("message", onMessage);
      offStore();
    };
  }, [viewId, nonce]);

  return (
    <iframe
      key={generation}
      ref={frame}
      className="canvas"
      title={t("canvas.title")}
      // allow-forms keeps submit events working; CSP form-action 'none' blocks real submissions.
      sandbox="allow-scripts allow-forms allow-modals"
      srcDoc={doc}
      onLoad={() => {
        loads.current += 1;
        if (loads.current > 1) setGeneration((g) => g + 1);
      }}
    />
  );
}
