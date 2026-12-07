import { useState } from "react";
import { t } from "../i18n/index.ts";
import { store } from "../state/store.ts";
import { Icon } from "./icons.tsx";
import { Button, Dialog, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

/** Google's page to create an app password (needs two-step verification). */
const GOOGLE_APP_PASSWORDS = "https://myaccount.google.com/apppasswords";

function domainOf(address: string): string {
  return address.trim().toLowerCase().split("@")[1] ?? "";
}

/** Where to create an app password, for the provider of an address. */
function helpFor(domain: string): { text: string; link?: string } {
  if (domain === "gmail.com" || domain === "googlemail.com") return { text: t("mail.howGmail"), link: GOOGLE_APP_PASSWORDS };
  if (domain === "icloud.com" || domain === "me.com" || domain === "mac.com") return { text: t("mail.howIcloud") };
  return { text: t("mail.howOther") };
}

/**
 * Connects a mailbox with its address and an app password. Beseem checks them with the
 * mailbox's server, then keeps them in its vault; the AI never sees them.
 */
export function ConnectMailDialog({
  workspaceId,
  connectorId,
  initialAddress,
  onClose,
}: {
  workspaceId: string;
  connectorId: string | null;
  initialAddress: string;
  onClose: () => void;
}) {
  const [address, setAddress] = useState(initialAddress);
  const [password, setPassword] = useState("");
  const [servers, setServers] = useState(false);
  const [imapHost, setImapHost] = useState("");
  const [smtpHost, setSmtpHost] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const help = helpFor(domainOf(address));

  const connect = async () => {
    setError(null);
    setBusy(true);
    try {
      const mailbox = {
        address,
        password,
        imapHost: servers && imapHost.trim() ? imapHost.trim() : null,
        smtpHost: servers && smtpHost.trim() ? smtpHost.trim() : null,
      };
      await store.rpc.call("mail.connect", { workspaceId, connectorId, mailbox });
      setPassword("");
      onClose();
    } catch (e) {
      const code = e instanceof Error ? e.message : "";
      if (code === "mail_hosts_needed") setServers(true);
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const useGoogle = () => {
    setImapHost("imap.gmail.com");
    setSmtpHost("smtp.gmail.com");
  };

  return (
    <Dialog title={t("mail.dialogTitle")} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void connect();
        }}
      >
        <p className="muted small">{t("mail.dialogIntro")}</p>
        <label className="field">
          <span className="field-label">{t("mail.address")}</span>
          <input
            className="input"
            type="email"
            autoComplete="email"
            value={address}
            onChange={(e) => setAddress(e.target.value)}
            placeholder="prenom@gmail.com"
            disabled={!!connectorId && !!initialAddress}
          />
        </label>
        <label className="field">
          <span className="field-label">{t("mail.password")}</span>
          <input
            className="input"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            placeholder="xxxx xxxx xxxx xxxx"
          />
          <span className="muted small">{help.text}</span>
          {help.link && (
            <button
              type="button"
              className="link-btn small align-start"
              onClick={() => void store.rpc.call("system.openExternal", { url: help.link ?? "" }).catch(() => undefined)}
            >
              <Icon name="globe" size={13} /> {t("mail.openGmail")}
            </button>
          )}
        </label>
        {servers ? (
          <div className="stack tight">
            <div className="row wrap gap">
              <label className="field grow">
                <span className="field-label">{t("mail.imapHost")}</span>
                <input className="input" autoComplete="off" value={imapHost} onChange={(e) => setImapHost(e.target.value)} placeholder="imap.exemple.fr" />
              </label>
              <label className="field grow">
                <span className="field-label">{t("mail.smtpHost")}</span>
                <input className="input" autoComplete="off" value={smtpHost} onChange={(e) => setSmtpHost(e.target.value)} placeholder="smtp.exemple.fr" />
              </label>
            </div>
            <span className="muted small">{t("mail.serversHint")}</span>
            <button type="button" className="link-btn small align-start" onClick={useGoogle}>
              <Icon name="mail" size={13} /> {t("mail.useGoogle")}
            </button>
          </div>
        ) : (
          <button type="button" className="link-btn small align-start" onClick={() => setServers(true)}>
            <Icon name="sliders" size={13} /> {t("mail.servers")}
          </button>
        )}
        <p className="vault-note">
          <Icon name="lock" size={13} />
          {t("mail.privacy")}
        </p>
        <ErrorNote error={error} />
        <div className="row end">
          {busy && <Spinner label={t("mail.checking")} />}
          <Button type="button" variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button variant="primary" icon="key" type="submit" disabled={busy || !address.trim() || !password.trim()}>
            {t("mail.connect")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

/** The mailbox block of the Connections page, when no mailbox is connected yet. */
export function ConnectMailCard({ workspaceId }: { workspaceId: string }) {
  const [open, setOpen] = useState(false);
  return (
    <article className="login-card service-offer">
      <span className="login-mark service-mark">
        <Icon name="inbox" size={18} />
      </span>
      <div className="stack tight grow">
        <strong className="login-label">{t("mail.name")}</strong>
        <span className="muted small">{t("mail.products")}</span>
      </div>
      <Button size="sm" variant="primary" icon="plus" onClick={() => setOpen(true)}>
        {t("mail.connect")}
      </Button>
      {open && <ConnectMailDialog workspaceId={workspaceId} connectorId={null} initialAddress="" onClose={() => setOpen(false)} />}
    </article>
  );
}
