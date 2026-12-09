import type { Source } from "@beseem/contracts";
import { useMemo, useState } from "react";
import { dateTimeFormat, t, tn } from "../i18n/index.ts";
import { sourceKey, store, useStore } from "../state/store.ts";
import { actionLabel, connectionLabel } from "./GoogleConnect.tsx";
import { Icon } from "./icons.tsx";
import { Button, Dialog, ErrorNote, errorMessage } from "./ui.tsx";

const STATUS_CLASS: Record<Source["status"], string> = { new: "status-requested", ready: "status-ready", failed: "status-error" };

/** "Every 15 min", "every 2 h", "every day"… */
function every(minutes: number): string {
  if (minutes % (24 * 60) === 0) return tn("sources.everyDays", minutes / (24 * 60));
  if (minutes % 60 === 0) return tn("sources.everyHours", minutes / 60);
  return t("sources.everyMinutes", { count: minutes });
}

function SourceCard({ source, index }: { source: Source; index: number }) {
  const connector = useStore((s) => s.connectors[source.connectorId]);
  const action = connector?.manifest.actions.find((a) => a.id === source.actionId);
  const [busy, setBusy] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ids = { workspaceId: source.workspaceId, sourceId: source.id };
  const refresh = async () => {
    setBusy(true);
    try {
      await store.rpc.call("sources.sync", ids);
      setError(null);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const remove = () => store.rpc.call("sources.remove", ids).then(() => setRemoving(false), (e) => setError(errorMessage(e)));
  const from = connector ? `${connectionLabel(connector)} · ${action ? actionLabel(connector, action) : source.actionId}` : t("sources.noConnector");
  return (
    <article className="login-card connector-card" style={{ animationDelay: `${index * 50}ms` }}>
      <span className="login-mark connector-mark">
        <Icon name="refresh" size={18} />
      </span>
      <div className="stack tight grow">
        <div className="row gap wrap">
          <strong className="login-label">{source.label}</strong>
          <span className={`status-pill ${STATUS_CLASS[source.status]}`}>{t(`sources.status.${source.status}`)}</span>
          <span className="muted small">{every(source.everyMinutes)}</span>
        </div>
        <span className="muted small">{from}</span>
        <span className="muted small">
          {source.status === "new"
            ? t("sources.notYet")
            : [
                source.shape === "list" ? tn("sources.items", source.itemCount) : null,
                source.syncedAt ? t("sources.changed", { at: dateTimeFormat.format(new Date(source.syncedAt)) }) : null,
                source.checkedAt ? t("sources.checked", { at: dateTimeFormat.format(new Date(source.checkedAt)) }) : null,
              ]
                .filter(Boolean)
                .join(" · ")}
        </span>
        {source.status === "failed" && source.lastError && (
          <span className="journal-error" title={source.lastError}>
            {source.lastError}
          </span>
        )}
        <ErrorNote error={error} />
      </div>
      <div className="row gap">
        <Button size="sm" icon="refresh" disabled={busy || !connector || connector.paused} onClick={() => void refresh()}>
          {t(busy ? "sources.refreshing" : "sources.refresh")}
        </Button>
        <button className="icon-btn" onClick={() => setRemoving(true)} title={t("common.remove")} aria-label={t("common.remove")}>
          <Icon name="trash" size={15} />
        </button>
      </div>
      {removing && (
        <Dialog title={t("sources.removeTitle", { label: source.label })} onClose={() => setRemoving(false)}>
          <div className="stack">
            <p className="muted">{t("sources.removeConfirm")}</p>
            <div className="row end">
              <Button variant="ghost" onClick={() => setRemoving(false)}>
                {t("common.cancel")}
              </Button>
              <Button variant="danger" icon="trash" onClick={() => void remove()}>
                {t("common.remove")}
              </Button>
            </div>
          </div>
        </Dialog>
      )}
    </article>
  );
}

/** A workspace's sources (data refreshed on a schedule), on the Connections page. */
export function SourcesSection({ workspaceId }: { workspaceId: string }) {
  const sources = useStore((s) => s.sources);
  const list = useMemo(
    () => Object.values(sources).filter((s) => s.workspaceId === workspaceId).sort((a, b) => a.label.localeCompare(b.label)),
    [sources, workspaceId],
  );
  return (
    <section className="stack">
      <div className="section-head">
        <h2>{t("sources.title")}</h2>
        <span className="muted small">{t("sources.intro")}</span>
      </div>
      {list.length === 0 ? (
        <p className="muted small">{t("sources.empty")}</p>
      ) : (
        list.map((source, index) => <SourceCard key={sourceKey(source.workspaceId, source.id)} source={source} index={index} />)
      )}
    </section>
  );
}
