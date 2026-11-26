import type { Connector, Item } from "@beseem/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { isKey, t } from "../i18n/index.ts";
import { store, useStore } from "../state/store.ts";
import { Icon } from "./icons.tsx";
import { Button, Dialog, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

export const GOOGLE_PRODUCTS = ["gmail", "drive", "calendar"] as const;

/** Whether this copy of Beseem has a Google sign-in (asked once). */
let configured: Promise<boolean> | null = null;
export function useGoogleConfigured(): boolean | null {
  const [value, setValue] = useState<boolean | null>(null);
  useEffect(() => {
    configured ??= store.rpc.call("google.status", {}).then(
      (r) => r.configured,
      () => false,
    );
    let live = true;
    void configured.then((v) => live && setValue(v));
    return () => {
      live = false;
    };
  }, []);
  return value;
}

export function isGoogle(connector: Connector): boolean {
  return connector.service?.provider === "google";
}

export function productsLabel(products: readonly string[]): string {
  return products.map((p) => (isKey(`google.product.${p}`) ? t(`google.product.${p}` as never) : p)).join(", ");
}

/** The user-facing name of a connector action (built-in ones are translated). */
export function actionLabel(connector: Connector, action: { id: string; label: string }): string {
  const key = `google.action.${action.id}`;
  return isGoogle(connector) && isKey(key) ? t(key as never) : action.label;
}

/** What a built-in writing action does, for the approval dialog. */
export function actionHelp(connector: Connector, action: { id: string; description: string }): string {
  const key = `google.write.${action.id}`;
  if (isGoogle(connector)) return isKey(key) ? t(key as never) : "";
  return action.description;
}

/** Chooses what Beseem may use, then opens Google's page in the browser. */
export function ConnectGoogleDialog({
  workspaceId,
  initial,
  connectorId,
  onClose,
}: {
  workspaceId: string;
  initial: string[];
  connectorId: string | null;
  onClose: () => void;
}) {
  const [products, setProducts] = useState<string[]>(initial.length ? initial : [...GOOGLE_PRODUCTS]);
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const opened = useRef(new Date().toISOString());
  // Google's answer reaches the server: close as soon as the connector shows up.
  const done = useStore((s) =>
    Object.values(s.connectors).some(
      (c) => c.workspaceId === workspaceId && isGoogle(c) && !c.service?.needsReconnect && c.updatedAt > opened.current && (!connectorId || c.id === connectorId),
    ),
  );
  useEffect(() => {
    if (url && done) onClose();
  }, [url, done, onClose]);
  const start = async () => {
    setError(null);
    try {
      opened.current = new Date().toISOString();
      const result = await store.rpc.call("google.connect", { workspaceId, products, connectorId });
      setUrl(result.url);
      await store.rpc.call("system.openExternal", { url: result.url });
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <Dialog title={t("google.dialogTitle")} onClose={onClose}>
      <div className="stack">
        {url ? (
          <>
            <div className="google-waiting">
              <Spinner />
              <p>{t("google.waiting")}</p>
            </div>
            <a className="link-btn small" href={url} target="_blank" rel="noreferrer">
              {t("google.reopen")}
            </a>
          </>
        ) : (
          <>
            <p className="muted small">{t("google.dialogIntro")}</p>
            <div className="product-list">
              {GOOGLE_PRODUCTS.map((p) => (
                <label key={p} className={`product-option ${products.includes(p) ? "on" : ""}`}>
                  <input
                    type="checkbox"
                    checked={products.includes(p)}
                    onChange={(e) => setProducts(e.target.checked ? [...products, p] : products.filter((x) => x !== p))}
                  />
                  <span className="stack tight">
                    <strong>{t(`google.product.${p}`)}</strong>
                    <span className="muted small">{t(`google.product.${p}.help`)}</span>
                  </span>
                </label>
              ))}
            </div>
            <p className="vault-note">
              <Icon name="lock" size={13} />
              {t("google.privacy")}
            </p>
          </>
        )}
        <ErrorNote error={error} />
        <div className="row end">
          <Button variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          {!url && (
            <Button variant="primary" icon="globe" disabled={products.length === 0} onClick={() => void start()}>
              {t("google.continue")}
            </Button>
          )}
        </div>
      </div>
    </Dialog>
  );
}

/** The Google block of the Connections page, when no Google account is connected yet. */
export function ConnectGoogleCard({ workspaceId }: { workspaceId: string }) {
  const ready = useGoogleConfigured();
  const [open, setOpen] = useState(false);
  return (
    <article className="login-card service-offer">
      <span className="login-mark service-mark">
        <Icon name="mail" size={18} />
      </span>
      <div className="stack tight grow">
        <strong className="login-label">{t("google.name")}</strong>
        <span className="muted small">{ready === false ? t("google.notConfigured") : t("google.products")}</span>
      </div>
      {ready && (
        <Button size="sm" variant="primary" icon="plus" onClick={() => setOpen(true)}>
          {t("google.connect")}
        </Button>
      )}
      {open && <ConnectGoogleDialog workspaceId={workspaceId} initial={[]} connectorId={null} onClose={() => setOpen(false)} />}
    </article>
  );
}

/** In a conversation: the AI asks the user to connect Google. */
export function ServiceRequestCard({ item }: { item: Item }) {
  const params = item.message?.params ?? {};
  const wanted = useMemo(() => (params.products ?? "").split(",").filter(Boolean), [params.products]);
  const workspaceId = useStore((s) => s.views[item.viewId]?.workspaceId ?? "");
  const connected = useStore((s) =>
    Object.values(s.connectors).find(
      (c) => c.workspaceId === workspaceId && isGoogle(c) && !c.service?.needsReconnect && wanted.every((p) => c.service?.products.includes(p)),
    ),
  );
  const ready = useGoogleConfigured();
  const [open, setOpen] = useState(false);
  return (
    <div className={`login-request service-request ${connected ? "done" : ""}`}>
      <div className="row gap">
        <span className="login-mark small service-mark">
          <Icon name={connected ? "check" : "mail"} size={15} />
        </span>
        <div className="stack tight grow">
          <strong>
            {connected ? t("service.request.done", { account: connected.service?.account ?? "" }) : t("service.request.title", { products: productsLabel(wanted) })}
          </strong>
          {!connected && <span className="muted small">{t("service.request.how")}</span>}
        </div>
        {!connected && ready && (
          <Button size="sm" variant="primary" icon="globe" onClick={() => setOpen(true)}>
            {t("google.connect")}
          </Button>
        )}
      </div>
      {!connected && params.reason && <p className="login-reason">{params.reason}</p>}
      {open && <ConnectGoogleDialog workspaceId={workspaceId} initial={wanted} connectorId={params.connectorId ?? null} onClose={() => setOpen(false)} />}
    </div>
  );
}
