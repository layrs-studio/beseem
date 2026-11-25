import { buildCanvasDocument, type CanvasRequest, type CanvasResponse } from "@beseem/contracts";
import { useEffect, useMemo, useRef } from "react";
import { newId, run, store } from "../state/store.ts";

/**
 * Renders a view's canvas in a sandboxed iframe (opaque origin: no access to the app,
 * its cookies or its socket) and answers the canvas' `window.beseem` requests.
 */
export function Canvas({ viewId, html }: { viewId: string; html: string }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const doc = useMemo(() => buildCanvasDocument(html), [html]);

  useEffect(() => {
    const reply = (message: CanvasResponse) => frame.current?.contentWindow?.postMessage(message, "*");

    const onMessage = async (event: MessageEvent) => {
      if (event.source !== frame.current?.contentWindow) return;
      const data = event.data as CanvasRequest;
      if (!data || data.beseem !== 1 || typeof data.id !== "number") return;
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
          case "ask":
            await run({
              type: "view.sendMessage",
              commandId: newId("cmd"),
              viewId,
              runId: newId("run"),
              text: String(data.params.text ?? "").slice(0, 20000),
            });
            result = true;
            break;
          default:
            throw new Error(`Méthode inconnue : ${String(data.method)}`);
        }
        reply({ beseem: 1, id: data.id, ok: true, result });
      } catch (error) {
        reply({ beseem: 1, id: data.id, ok: false, error: error instanceof Error ? error.message : String(error) });
      }
    };

    window.addEventListener("message", onMessage);
    const offStore = store.onStoreChange((changedViewId, key) => {
      if (changedViewId === viewId) {
        frame.current?.contentWindow?.postMessage({ beseem: 1, push: "store.changed", key }, "*");
      }
    });
    return () => {
      window.removeEventListener("message", onMessage);
      offStore();
    };
  }, [viewId]);

  return (
    <iframe
      ref={frame}
      className="canvas"
      title="Vue"
      sandbox="allow-scripts allow-forms allow-modals"
      srcDoc={doc}
    />
  );
}
