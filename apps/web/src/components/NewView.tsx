import type { ModelSelection, Workspace } from "@beseem/contracts";
import { useState } from "react";
import { t, type Key } from "../i18n/index.ts";
import { navigate } from "../router.ts";
import { newId, run } from "../state/store.ts";
import { Icon, Marked, type IconName } from "./icons.tsx";
import { ModelPicker } from "./ModelPicker.tsx";
import { Button, ErrorNote, Spinner, errorMessage } from "./ui.tsx";
import { useAutoGrow } from "./ViewScreen.tsx";

const EXAMPLES: { key: Key; icon: IconName }[] = [
  { key: "newView.example1", icon: "users" },
  { key: "newView.example2", icon: "calendar" },
  { key: "newView.example3", icon: "receipt" },
  { key: "newView.example4", icon: "mail" },
];

export function NewView({ workspace, onOpenSettings }: { workspace: Workspace; onOpenSettings: () => void }) {
  const [need, setNeed] = useState("");
  const [model, setModel] = useState<ModelSelection | null>(workspace.defaultModel);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useAutoGrow(need);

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
  const canCreate = need.trim() && !busy && !noAccount;

  return (
    <div className="new-view page">
      <div className="new-view-card stagger">
        <div>
          <div className="eyebrow">
            <i /> {t("newView.eyebrow", { workspace: workspace.name })}
          </div>
          <h1 className="hero-title">
            <Marked text={t("newView.title")} mark={t("newView.titleMark")} />
          </h1>
          <p className="hero-sub">{t("newView.intro")}</p>
        </div>
        <form
          className="composer"
          onSubmit={(e) => {
            e.preventDefault();
            if (canCreate) void create();
          }}
        >
          <textarea
            ref={input}
            className="composer-input"
            autoFocus
            rows={2}
            value={need}
            placeholder={t("newView.placeholder")}
            onChange={(e) => setNeed(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                if (canCreate) void create();
              }
            }}
          />
          <div className="composer-bar">
            {noAccount ? (
              <Button type="button" icon="key" onClick={onOpenSettings}>
                {t("newView.connectAccount")}
              </Button>
            ) : (
              <ModelPicker workspace={workspace} value={model} onChange={setModel} compact />
            )}
            <span className="grow" />
            <span className="composer-hint">
              <span className="kbd">Ctrl</span>+<span className="kbd">{t("common.enterKey")}</span>
            </span>
            <Button type="submit" variant="primary" disabled={!canCreate}>
              {t("newView.create")}
              {busy ? <Spinner /> : <Icon name="arrowRight" size={16} />}
            </Button>
          </div>
        </form>
        <ErrorNote error={error} />
        <button type="button" className="catalog-link" onClick={() => navigate({ name: "catalog" })}>
          <Icon name="book" size={15} />
          {t("newView.fromCatalog")}
          <Icon name="arrowRight" size={14} />
        </button>
        <div className="examples">
          <div className="side-title">{t("newView.examples")}</div>
          <div className="example-grid stagger">
            {EXAMPLES.map(({ key, icon }) => (
              <button
                key={key}
                className="example"
                onClick={() => {
                  setNeed(t(key));
                  input.current?.focus();
                }}
              >
                <span className="example-icon">
                  <Icon name={icon} size={16} />
                </span>
                <span>{t(key)}</span>
              </button>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}
