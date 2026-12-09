import type { Connector, Item } from "@beseem/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { isKey, t } from "../i18n/index.ts";
import { store, useStore } from "../state/store.ts";
import { openExternal, reserveTab } from "../state/external.ts";
import { Icon } from "./icons.tsx";
import { ConnectMailDialog } from "./MailConnect.tsx";
import { ConnectOutlookDialog, useMicrosoftConfigured } from "./OutlookConnect.tsx";
import { Button, Dialog, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

const GOOGLE_PRODUCTS = ["gmail", "drive", "calendar"] as const;
type GoogleProduct = (typeof GOOGLE_PRODUCTS)[number];
type GoogleStatus = { configured: boolean; products: GoogleProduct[] };

/** Whether this copy of Beseem has a Google sign-in, and what it offers (asked once). */
let status: Promise<GoogleStatus> | null = null;
export function useGoogleStatus(): GoogleStatus | null {
  const [value, setValue] = useState<GoogleStatus | null>(null);
  useEffect(() => {
    status ??= store.rpc.call("google.status", {}).then(
      // Gmail is offered only to a client allowed Google's restricted scopes.
      (r) => ({ configured: r.configured, products: GOOGLE_PRODUCTS.filter((p) => r.products.includes(p)) }),
      () => ({ configured: false, products: [] }),
    );
    let live = true;
    void status.then((v) => live && setValue(v));
    return () => {
      live = false;
    };
  }, []);
  return value;
}

export function useGoogleConfigured(): boolean | null {
  const status = useGoogleStatus();
  return status ? status.configured : null;
}

export function isGoogle(connector: Connector): boolean {
  return connector.service?.provider === "google";
}

export function isMail(connector: Connector): boolean {
  return connector.service?.provider === "mail";
}

/**
 * A connection as the user knows it: its name with its account (or login), so that two
 * connections of the same kind tell apart. Connections made before names carried the
 * account get it added here.
 */
export function connectionLabel(connector: Connector): string {
  const account = connector.service?.account;
  return account && !connector.name.includes(account) ? `${connector.name} · ${account}` : connector.name;
}

/**
 * Waits for a sign-in that goes through in the browser: true once a matching connection
 * was connected (or connected again) after `arm()` was called. Runs and other updates of
 * the workspace's connections do not count: only their `connectedAt`.
 */
export function useJustConnected(workspaceId: string, matches: (c: Connector) => boolean, connectorId: string | null) {
  const before = useRef<Map<string, string | null> | null>(null);
  const connectors = useStore((s) => s.connectors);
  const arm = () => {
    before.current = new Map(Object.values(store.getState().connectors).map((c) => [c.id, c.service?.connectedAt ?? null]));
  };
  const seen = before.current;
  const done =
    !!seen &&
    Object.values(connectors).some(
      (c) =>
        c.workspaceId === workspaceId &&
        matches(c) &&
        (!connectorId || c.id === connectorId) &&
        !c.service?.needsReconnect &&
        !!c.service?.connectedAt &&
        c.service.connectedAt !== seen.get(c.id),
    );
  return { arm, done };
}

export function productsLabel(products: readonly string[]): string {
  const label = (p: string) => (isKey(`google.product.${p}`) ? t(`google.product.${p}` as never) : isKey(`mail.product.${p}`) ? t(`mail.product.${p}` as never) : p);
  return products.map(label).join(", ");
}

function serviceKey(connector: Connector): string | null {
  return connector.service ? connector.service.provider : null;
}

/** The user-facing name of a connector action (built-in ones are translated). */
export function actionLabel(connector: Connector, action: { id: string; label: string }): string {
  const service = serviceKey(connector);
  const key = `${service}.action.${action.id}`;
  return service && isKey(key) ? t(key as never) : action.label;
}

/** What a built-in writing action does, for the approval dialog. */
export function actionHelp(connector: Connector, action: { id: string; description: string }): string {
  const service = serviceKey(connector);
  const key = `${service}.write.${action.id}`;
  if (service) return isKey(key) ? t(key as never) : "";
  return action.description;
}

/** Chooses what Beseem may use, then opens Google's page in the browser. */
export function ConnectGoogleDialog({
  workspaceId,
  initial,
  connectorId,
  viewId = null,
  onClose,
}: {
  workspaceId: string;
  initial: string[];
  connectorId: string | null;
  /** The view whose request card opened it: the new connection is allowed for it. */
  viewId?: string | null;
  onClose: () => void;
}) {
  const offered = useGoogleStatus()?.products ?? [];
  const [chosen, setProducts] = useState<string[] | null>(initial.length ? initial : null);
  const products = (chosen ?? offered).filter((p) => offered.some((o) => o === p));
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Google's answer reaches the server: close as soon as this sign-in shows up (not on
  // another Google account's update).
  const { arm, done } = useJustConnected(workspaceId, isGoogle, connectorId);
  useEffect(() => {
    if (url && done) onClose();
  }, [url, done, onClose]);
  const start = async () => {
    setError(null);
    const tab = reserveTab();
    try {
      arm();
      const result = await store.rpc.call("google.connect", { workspaceId, products, connectorId, viewId });
      setUrl(result.url);
      await openExternal(result.url, tab);
    } catch (e) {
      tab?.close();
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
              {offered.map((p) => (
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
  const status = useGoogleStatus();
  const ready = status?.configured;
  const [open, setOpen] = useState(false);
  return (
    <article className="login-card service-offer">
      <span className="login-mark service-mark">
        <Icon name="mail" size={18} />
      </span>
      <div className="stack tight grow">
        <strong className="login-label">{t("google.name")}</strong>
        <span className="muted small">{ready === false ? t("google.notConfigured") : status ? productsLabel(status.products) : ""}</span>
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

/** In a conversation: the AI asks the user to connect Google or their mailbox. */
export function ServiceRequestCard({ item }: { item: Item }) {
  const params = item.message?.params ?? {};
  return params.provider === "mail" ? <MailRequestCard item={item} /> : <GoogleRequestCard item={item} />;
}

/**
 * The connection that answers a request card. A card renewing a connection waits for that
 * one; a card for another account waits for a sign-in made after it was posted; otherwise
 * any working connection of that kind the view may use (or one made after the card).
 */
function useAnswer(item: Item, matches: (c: Connector) => boolean): Connector | undefined {
  const params = item.message?.params ?? {};
  const view = useStore((s) => s.views[item.viewId]);
  const connectors = useStore((s) => s.connectors);
  return useMemo(() => {
    if (!view) return undefined;
    const candidates = Object.values(connectors).filter((c) => c.workspaceId === view.workspaceId && matches(c) && !c.service?.needsReconnect);
    const since = (c: Connector) => !!c.service?.connectedAt && c.service.connectedAt > item.createdAt;
    if (params.connectorId) return candidates.find((c) => c.id === params.connectorId);
    if (params.another) return candidates.find(since);
    const allowed = (c: Connector) => view.connectorAccess.mode === "all" || view.connectorAccess.connectorIds.includes(c.id);
    return candidates.find(since) ?? candidates.find(allowed);
    // `matches` is a stable predicate of the card's kind and products.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectors, view, item.createdAt, params.connectorId, params.another]);
}

function MailRequestCard({ item }: { item: Item }) {
  const params = item.message?.params ?? {};
  const workspaceId = useStore((s) => s.views[item.viewId]?.workspaceId ?? "");
  const connected = useAnswer(item, isMail);
  const renewing = useStore((s) => (params.connectorId ? s.connectors[params.connectorId] : undefined));
  const microsoft = useMicrosoftConfigured();
  const [open, setOpen] = useState<"mail" | "outlook" | null>(null);
  const another = !!params.another;
  return (
    <div className={`login-request service-request ${connected ? "done" : ""}`}>
      <div className="row gap">
        <span className="login-mark small service-mark">
          <Icon name={connected ? "check" : "mail"} size={15} />
        </span>
        <div className="stack tight grow">
          <strong>
            {connected
              ? t("service.request.mail.done", { account: connected.service?.account ?? "" })
              : t(another ? "service.request.mail.another" : "service.request.mail.title")}
          </strong>
          {!connected && <span className="muted small">{t("service.request.mail.how")}</span>}
        </div>
        {!connected && microsoft && !renewing && (
          <Button size="sm" icon="globe" onClick={() => setOpen("outlook")}>
            {t("outlook.name")}
          </Button>
        )}
        {!connected && (
          <Button
            size="sm"
            variant="primary"
            icon="key"
            onClick={() => setOpen(renewing?.service?.microsoft ? "outlook" : "mail")}
          >
            {t(another ? "mail.connectAnother" : "mail.connect")}
          </Button>
        )}
      </div>
      {!connected && params.reason && <p className="login-reason">{params.reason}</p>}
      {open === "outlook" && (
        <ConnectOutlookDialog workspaceId={workspaceId} connectorId={renewing ? renewing.id : null} viewId={item.viewId} onClose={() => setOpen(null)} />
      )}
      {open === "mail" && (
        <ConnectMailDialog
          workspaceId={workspaceId}
          connectorId={renewing ? renewing.id : null}
          initialAddress={renewing?.service?.account ?? params.account ?? ""}
          viewId={item.viewId}
          onClose={() => setOpen(null)}
        />
      )}
    </div>
  );
}

function GoogleRequestCard({ item }: { item: Item }) {
  const params = item.message?.params ?? {};
  const wanted = useMemo(() => (params.products ?? "").split(",").filter(Boolean), [params.products]);
  const workspaceId = useStore((s) => s.views[item.viewId]?.workspaceId ?? "");
  const connected = useAnswer(item, (c) => isGoogle(c) && wanted.every((p) => c.service?.products.includes(p)));
  const ready = useGoogleConfigured();
  const [open, setOpen] = useState(false);
  const another = !!params.another;
  return (
    <div className={`login-request service-request ${connected ? "done" : ""}`}>
      <div className="row gap">
        <span className="login-mark small service-mark">
          <Icon name={connected ? "check" : "mail"} size={15} />
        </span>
        <div className="stack tight grow">
          <strong>
            {connected
              ? t("service.request.done", { account: connected.service?.account ?? "" })
              : t(another ? "service.request.another" : "service.request.title", { products: productsLabel(wanted) })}
          </strong>
          {!connected && <span className="muted small">{t("service.request.how")}</span>}
        </div>
        {!connected && ready && (
          <Button size="sm" variant="primary" icon="globe" onClick={() => setOpen(true)}>
            {t(another ? "google.connectAnother" : "google.connect")}
          </Button>
        )}
      </div>
      {!connected && params.reason && <p className="login-reason">{params.reason}</p>}
      {open && (
        <ConnectGoogleDialog
          workspaceId={workspaceId}
          initial={wanted}
          connectorId={params.connectorId ?? null}
          viewId={item.viewId}
          onClose={() => setOpen(false)}
        />
      )}
    </div>
  );
}
