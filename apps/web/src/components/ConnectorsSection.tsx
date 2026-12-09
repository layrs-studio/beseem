import type { Connector, ConnectorRun } from "@beseem/contracts";
import { useEffect, useMemo, useState } from "react";
import { dateTimeFormat, t } from "../i18n/index.ts";
import { navigate } from "../router.ts";
import { store, useStore } from "../state/store.ts";
import {
  ConnectGoogleCard,
  ConnectGoogleDialog,
  actionHelp,
  actionLabel,
  connectionLabel,
  isGoogle,
  isMail,
  productsLabel,
  useGoogleStatus,
} from "./GoogleConnect.tsx";
import { ConfirmEachDialog } from "./Confirmations.tsx";
import { ConnectMailCard, ConnectMailDialog } from "./MailConnect.tsx";
import { ConnectOutlookCard, ConnectOutlookDialog, isOutlook } from "./OutlookConnect.tsx";
import { Icon } from "./icons.tsx";
import { Button, Dialog, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

/** Sites and writing actions of a connector still waiting for the user. */
export function pendingOf(connector: Connector, loginDomain: string | undefined) {
  const own = (host: string) => !!loginDomain && (host === loginDomain || host.endsWith(`.${loginDomain}`));
  const hosts = connector.manifest.hosts.filter((h) => !own(h) && !connector.approvedHosts.includes(h));
  const writes = connector.manifest.actions.filter(
    (a) => a.kind === "write" && !connector.approvedWrites.some((w) => w.actionId === a.id && w.sourceHash === a.sourceHash),
  );
  return { hosts, writes };
}

/** The site could not be reached: say it plainly (the detail stays in the tooltip). */
const UNREACHABLE = /net::ERR_(NAME_NOT_RESOLVED|CONNECTION_|TIMED_OUT|INTERNET_DISCONNECTED|ADDRESS_UNREACHABLE|NETWORK_CHANGED|PROXY_CONNECTION_FAILED)/;

function ErrorLine({ error }: { error: string }) {
  return (
    <span className="journal-error" title={error}>
      {UNREACHABLE.test(error) ? t("connectors.siteDown") : error}
    </span>
  );
}

function useLoginDomain(connector: Connector) {
  return useStore((s) => (connector.loginId ? s.siteLogins[connector.loginId]?.domain : undefined));
}

type StatusKey = "paused" | "reconnect" | "approval" | "repairing" | "error" | "ready";

function status(connector: Connector, waiting: boolean, repairing: boolean): { key: StatusKey; className: string } {
  if (connector.paused) return { key: "paused", className: "status-declined" };
  if (connector.service?.needsReconnect) return { key: "reconnect", className: "status-needs_attention" };
  if (waiting) return { key: "approval", className: "status-requested" };
  if (repairing) return { key: "repairing", className: "status-requested" };
  if (connector.lastError) return { key: "error", className: "status-error" };
  return { key: "ready", className: "status-ready" };
}

function ApproveDialog({ connector, onClose }: { connector: Connector; onClose: () => void }) {
  const domain = useLoginDomain(connector);
  const { hosts, writes } = pendingOf(connector, domain);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const approve = async () => {
    setBusy(true);
    try {
      await store.rpc.call("connectors.approve", { connectorId: connector.id, hosts, writes: writes.map((w) => w.id) });
      onClose();
    } catch (e) {
      setError(errorMessage(e));
      setBusy(false);
    }
  };
  return (
    <Dialog title={t("connectors.approveTitle", { name: connectionLabel(connector) })} onClose={onClose}>
      <div className="stack">
        <p className="muted small">{t("connectors.approveIntro")}</p>
        {writes.length > 0 && (
          <div className="stack tight">
            <span className="field-label">{t("connectors.approveWrites")}</span>
            {writes.map((a) => (
              <div key={a.id} className="approve-item">
                <Icon name="pencil" size={14} />
                <div className="stack tight">
                  <strong>{actionLabel(connector, a)}</strong>
                  {actionHelp(connector, a) && <span className="muted small">{actionHelp(connector, a)}</span>}
                </div>
              </div>
            ))}
          </div>
        )}
        {hosts.length > 0 && (
          <div className="stack tight">
            <span className="field-label">{t("connectors.approveHosts")}</span>
            {hosts.map((h) => (
              <div key={h} className="approve-item">
                <Icon name="globe" size={14} />
                <strong>{h}</strong>
              </div>
            ))}
          </div>
        )}
        <p className="vault-note">
          <Icon name="lock" size={13} />
          {t("connectors.approveNote")}
        </p>
        <ErrorNote error={error} />
        <div className="row end">
          <Button variant="ghost" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button variant="primary" icon="check" disabled={busy} onClick={() => void approve()}>
            {t("connectors.approve")}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

function JournalDialog({ connector, onClose }: { connector: Connector; onClose: () => void }) {
  const [runs, setRuns] = useState<ConnectorRun[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    store.rpc.call("connectors.journal", { connectorId: connector.id }).then(setRuns, (e) => setError(errorMessage(e)));
  }, [connector.id, connector.lastRunAt]);
  const label = (id: string) => {
    const action = connector.manifest.actions.find((a) => a.id === id);
    return action ? actionLabel(connector, action) : id;
  };
  return (
    <Dialog title={t("connectors.journalTitle", { name: connectionLabel(connector) })} onClose={onClose} wide>
      <ErrorNote error={error} />
      {runs === null ? (
        <Spinner />
      ) : runs.length === 0 ? (
        <p className="muted">{t("connectors.journalEmpty")}</p>
      ) : (
        <div className="journal">
          {runs.map((run) => (
            <div key={run.id} className={`journal-row run-${run.status}`}>
              <span className="journal-time">{dateTimeFormat.format(new Date(run.startedAt))}</span>
              <span className={`kind-chip kind-${run.kind}`}>{t(`connectors.kind.${run.kind}`)}</span>
              <span className="grow">
                {label(run.actionId)}
                {run.error && <ErrorLine error={run.error} />}
              </span>
              <span className={`status-pill ${run.status === "completed" ? "status-ready" : run.status === "failed" ? "status-error" : "status-declined"}`}>
                {t(`connectors.run.${run.status}`)}
              </span>
            </div>
          ))}
        </div>
      )}
    </Dialog>
  );
}

/** The views of the workspace that may not use this connection (only when some may not). */
function ViewsLine({ connector }: { connector: Connector }) {
  const views = useStore((s) => s.views);
  const barred = Object.values(views).filter(
    (v) => !v.archivedAt && v.workspaceId === connector.workspaceId && v.connectorAccess.mode === "only" && !v.connectorAccess.connectorIds.includes(connector.id),
  );
  if (barred.length === 0) return null;
  return <span className="muted small">{t("connectors.notAllowedIn", { views: barred.map((v) => v.title).join(", ") })}</span>;
}

function ConnectorCard({ connector, index }: { connector: Connector; index: number }) {
  const domain = useLoginDomain(connector);
  const login = useStore((s) => (connector.loginId ? s.siteLogins[connector.loginId] : undefined));
  const pending = pendingOf(connector, domain);
  const waiting = pending.hosts.length + pending.writes.length > 0;
  const repairRun = useStore((s) => (connector.repairRunId ? s.runs[connector.repairRunId] : undefined));
  const repairing = !!repairRun && (repairRun.status === "queued" || repairRun.status === "running");
  const state = status(connector, waiting, repairing);
  const [dialog, setDialog] = useState<"approve" | "journal" | "remove" | "access" | "confirm" | null>(null);
  const hasWrites = connector.manifest.actions.some((a) => a.kind === "write");
  // A built-in connector (Google, a mailbox): fixed actions, nothing to repair.
  const google = !!connector.service;
  const [error, setError] = useState<string | null>(null);
  const act = (p: Promise<unknown>) => p.catch((e) => setError(errorMessage(e)));
  const repair = () =>
    store.rpc.call("connectors.repair", { connectorId: connector.id, viewId: null }).then(
      () => setError(null),
      (e) => {
        const code = e instanceof Error ? e.message : "";
        setError(code === "no_view" ? t("connectors.repairNoView") : code === "already_repairing" ? null : errorMessage(e));
      },
    );
  return (
    <article className="login-card connector-card" style={{ animationDelay: `${index * 50}ms` }}>
      <span className={`login-mark ${google ? "service-mark" : "connector-mark"}`}>
        <Icon name={isMail(connector) ? "inbox" : google ? "mail" : "bolt"} size={18} />
      </span>
      <div className="stack tight grow">
        <div className="row gap wrap">
          <strong className="login-label">{connectionLabel(connector)}</strong>
          <span className={`status-pill ${state.className}`}>{t(`connectors.status.${state.key}`)}</span>
          {!google && <span className="muted small">{t("connectors.version", { version: connector.version })}</span>}
        </div>
        <span className="muted small">
          {connector.service
            ? productsLabel(connector.service.products)
            : login
              ? t("connectors.withLogin", { label: login.label, domain: login.domain })
              : connector.manifest.hosts.join(", ")}
        </span>
        <div className="row gap wrap small">
          {connector.manifest.actions.map((a) => {
            const approved = a.kind === "read" || !pending.writes.some((w) => w.id === a.id);
            return (
              <span key={a.id} className={`kind-chip kind-${a.kind} ${approved ? "" : "waiting"}`} title={google ? undefined : a.description}>
                {actionLabel(connector, a)}
                {connector.confirmEach.includes(a.id) && <Icon name="lock" size={11} />}
              </span>
            );
          })}
        </div>
        <ViewsLine connector={connector} />
        {connector.lastError && !connector.paused && <ErrorLine error={connector.lastError} />}
        <ErrorNote error={error} />
      </div>
      <div className="row gap wrap connector-actions">
        {repairing && repairRun && (
          <Button size="sm" icon="chat" onClick={() => navigate({ name: "view", viewId: repairRun.viewId })}>
            {t("connectors.repairSee")}
          </Button>
        )}
        {google && (!isOutlook(connector) || connector.service?.needsReconnect) && (
          <Button
            size="sm"
            variant={connector.service?.needsReconnect ? "primary" : "ghost"}
            icon="globe"
            onClick={() => setDialog("access")}
          >
            {t(connector.service?.needsReconnect ? "google.reconnect" : isMail(connector) ? "mail.password" : "google.access")}
          </Button>
        )}
        {!google && !repairing && !connector.paused && connector.lastError && (
          <Button size="sm" icon="refresh" onClick={() => void repair()}>
            {t("connectors.repair")}
          </Button>
        )}
        {waiting && (
          <Button size="sm" variant="primary" icon="check" onClick={() => setDialog("approve")}>
            {t("connectors.review")}
          </Button>
        )}
        {hasWrites && (
          <Button size="sm" icon="lock" onClick={() => setDialog("confirm")}>
            {t("confirm.settings")}
          </Button>
        )}
        <Button size="sm" icon="history" onClick={() => setDialog("journal")}>
          {t("connectors.journal")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          icon={connector.paused ? "play" : "stop"}
          onClick={() => void act(store.rpc.call("connectors.pause", { connectorId: connector.id, paused: !connector.paused }))}
        >
          {t(connector.paused ? "connectors.resume" : "connectors.pause")}
        </Button>
        <button className="icon-btn" onClick={() => setDialog("remove")} title={t("connectors.delete")} aria-label={t("connectors.delete")}>
          <Icon name="trash" size={15} />
        </button>
      </div>
      {dialog === "approve" && <ApproveDialog connector={connector} onClose={() => setDialog(null)} />}
      {dialog === "confirm" && <ConfirmEachDialog connector={connector} onClose={() => setDialog(null)} />}
      {dialog === "journal" && <JournalDialog connector={connector} onClose={() => setDialog(null)} />}
      {dialog === "access" && isOutlook(connector) && (
        <ConnectOutlookDialog workspaceId={connector.workspaceId} connectorId={connector.id} onClose={() => setDialog(null)} />
      )}
      {dialog === "access" && isMail(connector) && !isOutlook(connector) && (
        <ConnectMailDialog
          workspaceId={connector.workspaceId}
          connectorId={connector.id}
          initialAddress={connector.service?.account ?? ""}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "access" && isGoogle(connector) && (
        <ConnectGoogleDialog
          workspaceId={connector.workspaceId}
          initial={connector.service?.products ?? []}
          connectorId={connector.id}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "remove" && (
        <Dialog title={t("connectors.deleteTitle", { name: connectionLabel(connector) })} onClose={() => setDialog(null)}>
          <div className="stack">
            <p className="muted">{t("connectors.deleteConfirm")}</p>
            <div className="row end">
              <Button variant="ghost" onClick={() => setDialog(null)}>
                {t("common.cancel")}
              </Button>
              <Button variant="danger" icon="trash" onClick={() => void act(store.rpc.call("connectors.remove", { connectorId: connector.id }))}>
                {t("connectors.delete")}
              </Button>
            </div>
          </div>
        </Dialog>
      )}
    </article>
  );
}

/**
 * Once a workspace has a connection: one block to add another (a mailbox of any provider,
 * Outlook included, or a Google account). Each kind can be connected several times.
 */
function AddConnectionCard({ workspaceId }: { workspaceId: string }) {
  const google = useGoogleStatus();
  const [open, setOpen] = useState<"mail" | "google" | null>(null);
  return (
    <article className="login-card service-offer">
      <span className="login-mark service-mark">
        <Icon name="plus" size={18} />
      </span>
      <div className="stack tight grow">
        <strong className="login-label">{t("services.add")}</strong>
        <span className="muted small">{t("services.addHint")}</span>
      </div>
      <div className="row gap wrap">
        <Button size="sm" variant="primary" icon="inbox" onClick={() => setOpen("mail")}>
          {t("services.addMail")}
        </Button>
        {google?.configured && (
          <Button size="sm" icon="mail" onClick={() => setOpen("google")}>
            {t("services.addGoogle")}
          </Button>
        )}
      </div>
      {open === "mail" && <ConnectMailDialog workspaceId={workspaceId} connectorId={null} initialAddress="" onClose={() => setOpen(null)} />}
      {open === "google" && <ConnectGoogleDialog workspaceId={workspaceId} initial={[]} connectorId={null} onClose={() => setOpen(null)} />}
    </article>
  );
}

/** Built-in connectors (Google, mailboxes) of a workspace, on the Connections page. */
export function ServicesSection({ workspaceId }: { workspaceId: string }) {
  const connectors = useStore((s) => s.connectors);
  const list = useMemo(
    () => Object.values(connectors).filter((c) => c.workspaceId === workspaceId && c.service).sort((a, b) => (a.service?.account ?? "").localeCompare(b.service?.account ?? "")),
    [connectors, workspaceId],
  );
  return (
    <section className="stack">
      <div className="section-head">
        <h2>{t("services.title")}</h2>
        <span className="muted small">{t("services.intro")}</span>
      </div>
      {list.length === 0 ? (
        <>
          <ConnectMailCard workspaceId={workspaceId} />
          <ConnectOutlookCard workspaceId={workspaceId} />
          <ConnectGoogleCard workspaceId={workspaceId} />
        </>
      ) : (
        <AddConnectionCard workspaceId={workspaceId} />
      )}
      {list.map((connector, index) => (
        <ConnectorCard key={connector.id} connector={connector} index={index} />
      ))}
    </section>
  );
}

/** The website connectors of a workspace, on the Connections page. */
export function ConnectorsSection({ workspaceId }: { workspaceId: string }) {
  const connectors = useStore((s) => s.connectors);
  const list = useMemo(
    () => Object.values(connectors).filter((c) => c.workspaceId === workspaceId && !c.service).sort((a, b) => a.name.localeCompare(b.name)),
    [connectors, workspaceId],
  );
  return (
    <section className="stack">
      <div className="section-head">
        <h2>{t("connectors.title")}</h2>
        <span className="muted small">{t("connectors.intro")}</span>
      </div>
      {list.length === 0 ? (
        <p className="muted small">{t("connectors.empty")}</p>
      ) : (
        list.map((connector, index) => <ConnectorCard key={connector.id} connector={connector} index={index} />)
      )}
    </section>
  );
}
