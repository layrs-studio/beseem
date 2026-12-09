import type { Connector, ConnectorConfirmation } from "@beseem/contracts";
import { useMemo, useState } from "react";
import { isKey, t } from "../i18n/index.ts";
import { store, useStore } from "../state/store.ts";
import { actionHelp, actionLabel, connectionLabel } from "./GoogleConnect.tsx";
import { Icon } from "./icons.tsx";
import { Button, Dialog, ErrorNote, errorMessage } from "./ui.tsx";

/** One value of the action's input, as plain text. */
function show(value: unknown): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "string") return value;
  if (Array.isArray(value)) return value.map(show).join(", ");
  if (typeof value === "object") return JSON.stringify(value, null, 2);
  return String(value);
}

/** The view a call comes from ("view:<id>", or "ai:<run id>" for an AI turn of a view). */
function useCallerView(caller: string) {
  return useStore((s) => {
    const [kind, id = ""] = caller.split(":");
    const viewId = kind === "view" ? id : kind === "ai" ? s.runs[id]?.viewId : undefined;
    return viewId ? s.views[viewId] : undefined;
  });
}

function ConfirmationDialog({ confirmation, connector }: { confirmation: ConnectorConfirmation; connector: Connector | undefined }) {
  const view = useCallerView(confirmation.caller);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const action = connector?.manifest.actions.find((a) => a.id === confirmation.actionId);
  const label = connector && action ? actionLabel(connector, action) : confirmation.actionId;
  const help = connector && action ? actionHelp(connector, action) : "";
  const fields =
    confirmation.input && typeof confirmation.input === "object" && !Array.isArray(confirmation.input)
      ? Object.entries(confirmation.input as Record<string, unknown>).filter(([, v]) => show(v) !== "")
      : [];
  const answer = async (accept: boolean) => {
    setBusy(true);
    try {
      await store.rpc.call("connectors.confirm", { confirmationId: confirmation.id, accept });
    } catch (e) {
      // Too late (the call gave up): the card closes with the server's update.
      setError(errorMessage(e));
      setBusy(false);
    }
  };
  return (
    <Dialog title={t("confirm.title", { action: label })} onClose={() => void answer(false)}>
      <div className="stack">
        <p className="muted small">
          {view
            ? t("confirm.introView", { connector: connector ? connectionLabel(connector) : "", view: view.title })
            : t("confirm.intro", { connector: connector ? connectionLabel(connector) : "" })}
        </p>
        {help && <p className="small">{help}</p>}
        {fields.length > 0 && (
          <dl className="confirm-fields">
            {fields.map(([key, value]) => (
              <div key={key} className="confirm-field">
                <dt>{isKey(`confirm.field.${key}`) ? t(`confirm.field.${key}` as never) : key}</dt>
                <dd>{show(value)}</dd>
              </div>
            ))}
          </dl>
        )}
        <p className="vault-note">
          <Icon name="lock" size={13} />
          {t("confirm.note")}
        </p>
        <ErrorNote error={error} />
        <div className="row end">
          <Button variant="ghost" icon="x" disabled={busy} onClick={() => void answer(false)}>
            {t("confirm.refuse")}
          </Button>
          <Button variant="primary" icon="check" disabled={busy} onClick={() => void answer(true)}>
            {t("confirm.accept")}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

/** Calls waiting for the user's yes, one card at a time, outside any canvas. */
export function PendingConfirmations() {
  const confirmations = useStore((s) => s.confirmations);
  const connectors = useStore((s) => s.connectors);
  const next = useMemo(() => Object.values(confirmations).sort((a, b) => a.createdAt.localeCompare(b.createdAt))[0], [confirmations]);
  if (!next) return null;
  return <ConfirmationDialog key={next.id} confirmation={next} connector={connectors[next.connectorId]} />;
}

/** Which writing actions of a connector ask for a confirmation every time. */
export function ConfirmEachDialog({ connector, onClose }: { connector: Connector; onClose: () => void }) {
  const writes = connector.manifest.actions.filter((a) => a.kind === "write");
  const [error, setError] = useState<string | null>(null);
  const toggle = (actionId: string, on: boolean) =>
    store.rpc.call("connectors.confirmEach", { connectorId: connector.id, actionId, on }).then(
      () => setError(null),
      (e) => setError(errorMessage(e)),
    );
  return (
    <Dialog title={t("confirm.settingsTitle", { name: connectionLabel(connector) })} onClose={onClose}>
      <div className="stack">
        <p className="muted small">{t("confirm.settingsIntro")}</p>
        <div className="stack tight">
          {writes.map((a) => (
            <label key={a.id} className="row small">
              <input type="checkbox" checked={connector.confirmEach.includes(a.id)} onChange={(e) => void toggle(a.id, e.target.checked)} />
              {actionLabel(connector, a)}
            </label>
          ))}
        </div>
        <ErrorNote error={error} />
        <div className="row end">
          <Button variant="primary" onClick={onClose}>
            {t("common.close")}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}
