import type { ModelSelection, Workspace } from "@beseem/contracts";
import { useState } from "react";
import { t, type Key } from "../i18n/index.ts";
import { navigate } from "../router.ts";
import { newId, run } from "../state/store.ts";
import { ModelPicker } from "./ModelPicker.tsx";
import { Button, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

const EXAMPLES: Key[] = ["newView.example1", "newView.example2", "newView.example3", "newView.example4"];

export function NewView({ workspace, onOpenSettings }: { workspace: Workspace; onOpenSettings: () => void }) {
  const [need, setNeed] = useState("");
  const [model, setModel] = useState<ModelSelection | null>(workspace.defaultModel);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const create = async () => {
    setBusy(true);
    setError(null);
    const viewId = newId("view");
    try {
      await run({
        type: "view.create",
        commandId: newId("cmd"),
        viewId,
        runId: newId("run"),
        workspaceId: workspace.id,
        need: need.trim(),
        modelSelection: model,
      });
      navigate({ name: "view", viewId });
    } catch (e) {
      setError(errorMessage(e));
      setBusy(false);
    }
  };

  const noAccount = workspace.accountIds.length === 0;

  return (
    <div className="new-view">
      <div className="new-view-card">
        <h1>{t("newView.title")}</h1>
        <p className="muted">{t("newView.intro")}</p>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (need.trim() && !busy) void create();
          }}
        >
          <textarea
            className="input need-input"
            autoFocus
            rows={4}
            value={need}
            placeholder={t("newView.placeholder")}
            onChange={(e) => setNeed(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                if (need.trim() && !busy) void create();
              }
            }}
          />
          <div className="row between wrap">
            {noAccount ? (
              <Button type="button" onClick={onOpenSettings}>
                {t("newView.connectAccount")}
              </Button>
            ) : (
              <ModelPicker workspace={workspace} value={model} onChange={setModel} />
            )}
            <Button type="submit" variant="primary" disabled={!need.trim() || busy || noAccount}>
              {busy ? <Spinner /> : null} {t("newView.create")}
            </Button>
          </div>
        </form>
        <ErrorNote error={error} />
        <div className="examples">
          <div className="side-title">{t("newView.examples")}</div>
          {EXAMPLES.map((key) => (
            <button key={key} className="example" onClick={() => setNeed(t(key))}>
              {t(key)}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
