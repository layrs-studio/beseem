import { useEffect, useRef, useState } from "react";
import { t } from "../i18n/index.ts";
import { store } from "../state/store.ts";
import { isDesktop, openExternal } from "../state/external.ts";
import { Icon } from "./icons.tsx";
import { ConnectOutlookDialog, isMicrosoftAddress, useMicrosoftConfigured } from "./OutlookConnect.tsx";
import { Button, Dialog, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

/** Google's page to create an app password (needs two-step verification). */
const GOOGLE_APP_PASSWORDS = "https://myaccount.google.com/apppasswords";
/** Where Google turns on two-step verification, without which app passwords are hidden. */
const GOOGLE_TWO_STEP = "https://myaccount.google.com/signinoptions/twosv";
/** Apple's account page (Sign-In and Security, then App-Specific Passwords). */
const APPLE_ACCOUNT = "https://account.apple.com/account/manage";
/** Yahoo's page to generate an app password. */
const YAHOO_APP_PASSWORDS = "https://login.yahoo.com/myaccount/security/app-password";
/** How often the clipboard is looked at while the dialog is open. */
const CLIPBOARD_EVERY_MS = 1500;

type ProviderId = "google" | "outlook" | "icloud" | "yahoo" | "other";

/** A mail provider the user picks first; the known ones need only an address and a copy. */
interface Provider {
  id: ProviderId;
  mark: string;
  tone: string;
  placeholder: string;
  imap?: string;
  smtp?: string;
  create?: string;
}

const PROVIDERS: Provider[] = [
  { id: "google", mark: "G", tone: "sky", placeholder: "prenom@gmail.com", imap: "imap.gmail.com", smtp: "smtp.gmail.com", create: GOOGLE_APP_PASSWORDS },
  { id: "outlook", mark: "O", tone: "teal", placeholder: "prenom@outlook.fr" },
  { id: "icloud", mark: "i", tone: "honey", placeholder: "prenom@icloud.com", imap: "imap.mail.me.com", smtp: "smtp.mail.me.com:587", create: APPLE_ACCOUNT },
  { id: "yahoo", mark: "Y", tone: "rose", placeholder: "prenom@yahoo.fr", imap: "imap.mail.yahoo.com", smtp: "smtp.mail.yahoo.com", create: YAHOO_APP_PASSWORDS },
  { id: "other", mark: "@", tone: "sage", placeholder: "prenom@exemple.fr" },
];

const providerOf = (id: ProviderId) => PROVIDERS.find((p) => p.id === id) as Provider;

/** An app password as providers show it: four groups of four, or sixteen letters. */
function looksLikeAppPassword(text: string): boolean {
  const s = text.trim();
  return /^[A-Za-z0-9]{4}([ -])[A-Za-z0-9]{4}\1[A-Za-z0-9]{4}\1[A-Za-z0-9]{4}$/.test(s) || /^[a-z]{16}$/.test(s);
}

function domainOf(address: string): string {
  return address.trim().toLowerCase().split("@")[1] ?? "";
}

/** The provider an address already known (a reconnection) belongs to. */
function guessProvider(address: string, microsoft: boolean): ProviderId | null {
  const domain = domainOf(address);
  if (!domain) return null;
  if (domain === "gmail.com" || domain === "googlemail.com") return "google";
  if (domain === "icloud.com" || domain === "me.com" || domain === "mac.com") return "icloud";
  if (domain.startsWith("yahoo.") || domain === "ymail.com") return "yahoo";
  if (microsoft && isMicrosoftAddress(address)) return "outlook";
  return "other";
}

/**
 * Connects a mailbox. The user picks the provider first: for the known ones Beseem knows
 * the servers and opens the page that creates the app password; copying it is enough, the
 * server picks it up from the clipboard. "Other" asks for everything. The password is
 * checked with the mailbox's server, then kept in the vault; the AI never sees it.
 */
export function ConnectMailDialog({
  workspaceId,
  connectorId,
  initialAddress,
  viewId = null,
  onClose,
}: {
  workspaceId: string;
  connectorId: string | null;
  initialAddress: string;
  /** The view whose request card opened it: the new mailbox is allowed for it. */
  viewId?: string | null;
  onClose: () => void;
}) {
  const microsoftReady = useMicrosoftConfigured();
  const [providerId, setProviderId] = useState<ProviderId | null>(() => guessProvider(initialAddress, microsoftReady === true));
  const [address, setAddress] = useState(initialAddress);
  const [password, setPassword] = useState("");
  const [typing, setTyping] = useState(false);
  const [servers, setServers] = useState(false);
  const [imapHost, setImapHost] = useState("");
  const [smtpHost, setSmtpHost] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [opened, setOpened] = useState(false);
  const provider = providerId ? providerOf(providerId) : null;
  const known = !!provider?.imap;
  const lockedAddress = !!connectorId && !!initialAddress;

  /** The servers sent with the mailbox: the provider's, or the typed ones for "other". */
  const hosts = (v: { providerId: ProviderId | null; servers: boolean; imapHost: string; smtpHost: string }) => {
    const p = v.providerId ? providerOf(v.providerId) : null;
    if (p?.imap) return { imapHost: p.imap, smtpHost: p.smtp ?? null };
    return {
      imapHost: v.servers && v.imapHost.trim() ? v.imapHost.trim() : null,
      smtpHost: v.servers && v.smtpHost.trim() ? v.smtpHost.trim() : null,
    };
  };

  const failed = (e: unknown) => {
    const code = e instanceof Error ? e.message : "";
    if (code === "mail_hosts_needed") setServers(true);
    setError(errorMessage(e));
  };

  const connect = async (pw = password) => {
    setError(null);
    setBusy(true);
    try {
      const mailbox = { address: latest.current.address, password: pw, ...hosts(latest.current) };
      await store.rpc.call("mail.connect", { workspaceId, connectorId, viewId, mailbox });
      setPassword("");
      onClose();
    } catch (e) {
      failed(e);
    } finally {
      setBusy(false);
    }
  };

  // In a browser the page reads the clipboard itself: Beseem may run on another machine,
  // whose clipboard is not the user's. Tried when the user comes back to the tab (the
  // browser may ask once), or on a click where reading without asking is refused.
  const browser = !isDesktop();
  const tried = useRef(new Set<string>());
  const fromClipboard = async (clicked: boolean) => {
    const v = latest.current;
    if (v.busy || v.password.trim() || !v.address.includes("@") || !v.providerId || v.providerId === "outlook") return;
    let text = "";
    try {
      text = (await navigator.clipboard.readText()).trim();
    } catch {
      if (clicked) setError(t("mail.clipboardBlocked"));
      return;
    }
    if (!looksLikeAppPassword(text)) {
      if (clicked) setError(t("mail.clipboardEmpty"));
      return;
    }
    if (tried.current.has(text) && !clicked) return;
    tried.current.add(text);
    setPassword(text);
    await connect(text);
  };
  const clipboardRef = useRef(fromClipboard);
  clipboardRef.current = fromClipboard;
  useEffect(() => {
    if (!browser) return;
    const back = () => {
      if (document.visibilityState === "visible") void clipboardRef.current(false);
    };
    window.addEventListener("focus", back);
    document.addEventListener("visibilitychange", back);
    return () => {
      window.removeEventListener("focus", back);
      document.removeEventListener("visibilitychange", back);
    };
  }, [browser]);

  // The app password the user copies is picked up by Beseem (never by this page): what
  // the clipboard held when the dialog opened is ignored, a refused one is not retried.
  const latest = useRef({ providerId, address, password, servers, imapHost, smtpHost, busy });
  latest.current = { providerId, address, password, servers, imapHost, smtpHost, busy };
  useEffect(() => {
    let stopped = false;
    let polling = false;
    const mailbox = () => ({ address: latest.current.address, password: "", ...hosts(latest.current) });
    const started = store.rpc.call("mail.clipboard", { workspaceId, connectorId, viewId, mailbox: mailbox(), start: true }).catch(() => undefined);
    const timer = window.setInterval(() => {
      const v = latest.current;
      if (stopped || polling || v.busy || v.password.trim() || !v.address.includes("@")) return;
      if (!v.providerId || v.providerId === "outlook") return;
      polling = true;
      void started
        .then(() => store.rpc.call("mail.clipboard", { workspaceId, connectorId, viewId, mailbox: mailbox(), start: false }))
        .then(
          (result) => {
            if (!stopped && result.connector) onClose();
          },
          (e) => {
            if (!stopped) failed(e);
          },
        )
        .finally(() => {
          polling = false;
        });
    }, CLIPBOARD_EVERY_MS);
    return () => {
      stopped = true;
      window.clearInterval(timer);
    };
    // Watches once per dialog; the latest values are read through `latest`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (providerId === "outlook") return <ConnectOutlookDialog workspaceId={workspaceId} connectorId={null} viewId={viewId} onClose={onClose} />;

  if (!provider) {
    return (
      <Dialog title={t("mail.dialogTitle")} onClose={onClose}>
        <div className="stack">
          <p className="muted small">{t("mail.pick")}</p>
          <div className="mail-providers">
            {PROVIDERS.filter((p) => p.id !== "outlook" || microsoftReady).map((p) => (
              <button
                key={p.id}
                type="button"
                className="mail-provider"
                onClick={() => {
                  setError(null);
                  setProviderId(p.id);
                }}
              >
                <span className={`mail-provider-mark tone-${p.tone}`} aria-hidden>
                  {p.id === "other" ? <Icon name="mail" size={17} /> : p.mark}
                </span>
                <span className="stack tight">
                  <strong>{t(`mail.p.${p.id}`)}</strong>
                  <span className="muted small">{t(`mail.p.${p.id}.hint`)}</span>
                </span>
              </button>
            ))}
          </div>
          <p className="vault-note">
            <Icon name="lock" size={13} />
            {t("mail.privacy")}
          </p>
        </div>
      </Dialog>
    );
  }

  const name = t(`mail.p.${provider.id}`);
  const addressField = (
    <input
      className="input"
      type="email"
      autoComplete="email"
      value={address}
      onChange={(e) => setAddress(e.target.value)}
      placeholder={provider.placeholder}
      disabled={lockedAddress}
      autoFocus={!lockedAddress}
    />
  );
  const passwordField = (
    <input
      className="input"
      type="password"
      autoComplete="new-password"
      value={password}
      onChange={(e) => setPassword(e.target.value)}
      placeholder="xxxx xxxx xxxx xxxx"
      autoFocus={known}
    />
  );

  return (
    <Dialog title={known ? t("mail.connectTo", { provider: name }) : t("mail.dialogTitle")} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void connect();
        }}
      >
        {!lockedAddress && (
          <button type="button" className="link-btn small align-start" onClick={() => setProviderId(null)}>
            ← {t("mail.otherProvider")}
          </button>
        )}
        {known ? (
          <ol className="mail-steps">
            <li>
              <strong>{t("mail.step.address", { provider: name })}</strong>
              {addressField}
            </li>
            <li>
              <strong>{t("mail.step.create")}</strong>
              <span className="muted small">{t(`mail.step.create.${provider.id as "google" | "icloud" | "yahoo"}`)}</span>
              <Button
                type="button"
                variant={opened ? "secondary" : "primary"}
                icon="globe"
                className="align-start"
                onClick={() => {
                  setOpened(true);
                  void openExternal(provider.create ?? "").catch(() => undefined);
                }}
              >
                {t(`mail.step.open.${provider.id as "google" | "icloud" | "yahoo"}`)}
              </Button>
              {provider.id === "google" && (
                <span className="muted small">
                  {t("mail.step.googleTwoStep")}{" "}
                  <a
                    href={GOOGLE_TWO_STEP}
                    onClick={(e) => {
                      e.preventDefault();
                      void openExternal(GOOGLE_TWO_STEP).catch(() => undefined);
                    }}
                  >
                    {t("mail.step.googleTwoStepLink")}
                  </a>
                </span>
              )}
            </li>
            <li>
              <strong>{t("mail.step.copy")}</strong>
              {password || typing ? (
                passwordField
              ) : (
                <>
                  <div className="mail-clip-wait">
                    {busy ? <Spinner /> : <Icon name="copy" size={15} />}
                    <span>{t(busy ? "mail.checking" : browser ? "mail.step.copyHintBrowser" : "mail.step.copyHint")}</span>
                  </div>
                  <div className="row wrap gap">
                    {browser && (
                      <Button type="button" size="sm" icon="copy" disabled={busy || !address.includes("@")} onClick={() => void fromClipboard(true)}>
                        {t("mail.step.pasteClipboard")}
                      </Button>
                    )}
                    <button type="button" className="link-btn small" onClick={() => setTyping(true)}>
                      {t("mail.step.paste")}
                    </button>
                  </div>
                </>
              )}
            </li>
          </ol>
        ) : (
          <>
            <p className="muted small">{t("mail.dialogIntro")}</p>
            <label className="field">
              <span className="field-label">{t("mail.address")}</span>
              {addressField}
            </label>
            <label className="field">
              <span className="field-label">{t("mail.password")}</span>
              {passwordField}
              <span className="muted small">{t("mail.howOther")}</span>
              {!password && (
                <span className="muted small row gap">
                  <Icon name="copy" size={13} /> {t("mail.clipboardWatch")}
                </span>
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
          </>
        )}
        <ErrorNote error={error} />
        <div className="row end">
          {busy && !known && <Spinner label={t("mail.checking")} />}
          <Button type="button" variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          {(!known || password || typing) && (
            <Button variant="primary" icon="key" type="submit" disabled={busy || !address.trim() || !password.trim()}>
              {t("mail.connect")}
            </Button>
          )}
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
