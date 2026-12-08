import type { Connector } from "@beseem/contracts";
import { useEffect, useRef, useState } from "react";
import { t } from "../i18n/index.ts";
import { store, useStore } from "../state/store.ts";
import { openExternal, reserveTab } from "../state/external.ts";
import { Icon } from "./icons.tsx";
import { Button, Dialog, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

/** Whether this copy of Beseem has a Microsoft sign-in (asked once). */
let status: Promise<boolean> | null = null;
export function useMicrosoftConfigured(): boolean | null {
  const [value, setValue] = useState<boolean | null>(null);
  useEffect(() => {
    status ??= store.rpc.call("microsoft.status", {}).then(
      (r) => r.configured,
      () => false,
    );
    let live = true;
    void status.then((v) => live && setValue(v));
    return () => {
      live = false;
    };
  }, []);
  return value;
}

/** A mailbox signed in with Microsoft (Outlook.com, Hotmail, Microsoft 365). */
export function isOutlook(connector: Connector): boolean {
  return connector.service?.provider === "mail" && connector.service.microsoft;
}

/** Addresses that only Microsoft's sign-in can open (no passwords over IMAP). */
export function isMicrosoftAddress(address: string): boolean {
  const domain = address.trim().toLowerCase().split("@")[1] ?? "";
  return ["outlook.", "hotmail.", "live.", "msn.com"].some((p) => domain.startsWith(p));
}

/** Opens Microsoft's sign-in page in the browser, then waits for the mailbox to show up. */
export function ConnectOutlookDialog({ workspaceId, connectorId, onClose }: { workspaceId: string; connectorId: string | null; onClose: () => void }) {
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const opened = useRef(new Date().toISOString());
  // Microsoft's answer reaches the server: close as soon as the connector shows up.
  const done = useStore((s) =>
    Object.values(s.connectors).some(
      (c) => c.workspaceId === workspaceId && isOutlook(c) && !c.service?.needsReconnect && c.updatedAt > opened.current && (!connectorId || c.id === connectorId),
    ),
  );
  useEffect(() => {
    if (url && done) onClose();
  }, [url, done, onClose]);
  const start = async () => {
    setError(null);
    const tab = reserveTab();
    try {
      opened.current = new Date().toISOString();
      const result = await store.rpc.call("microsoft.connect", { workspaceId, connectorId });
      setUrl(result.url);
      await openExternal(result.url, tab);
    } catch (e) {
      tab?.close();
      setError(errorMessage(e));
    }
  };
  return (
    <Dialog title={t("outlook.dialogTitle")} onClose={onClose}>
      <div className="stack">
        {url ? (
          <>
            <div className="google-waiting">
              <Spinner />
              <p>{t("outlook.waiting")}</p>
            </div>
            <a className="link-btn small" href={url} target="_blank" rel="noreferrer">
              {t("outlook.reopen")}
            </a>
          </>
        ) : (
          <>
            <p className="muted small">{t("outlook.dialogIntro")}</p>
            <p className="vault-note">
              <Icon name="lock" size={13} />
              {t("outlook.privacy")}
            </p>
          </>
        )}
        <ErrorNote error={error} />
        <div className="row end">
          <Button variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          {!url && (
            <Button variant="primary" icon="globe" onClick={() => void start()}>
              {t("outlook.continue")}
            </Button>
          )}
        </div>
      </div>
    </Dialog>
  );
}

/** The Outlook block of the Connections page, when no Outlook mailbox is connected yet. */
export function ConnectOutlookCard({ workspaceId }: { workspaceId: string }) {
  const ready = useMicrosoftConfigured();
  const [open, setOpen] = useState(false);
  return (
    <article className="login-card service-offer">
      <span className="login-mark service-mark">
        <Icon name="inbox" size={18} />
      </span>
      <div className="stack tight grow">
        <strong className="login-label">{t("outlook.name")}</strong>
        <span className="muted small">{ready === false ? t("outlook.notConfigured") : t("outlook.products")}</span>
      </div>
      {ready && (
        <Button size="sm" variant="primary" icon="plus" onClick={() => setOpen(true)}>
          {t("outlook.connect")}
        </Button>
      )}
      {open && <ConnectOutlookDialog workspaceId={workspaceId} connectorId={null} onClose={() => setOpen(false)} />}
    </article>
  );
}
