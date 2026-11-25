import { useState } from "react";
import { t } from "../i18n/index.ts";
import { newId, run, useStore } from "../state/store.ts";
import { AccountsPanel } from "./Accounts.tsx";
import { Logo, Marked } from "./icons.tsx";
import { Button, ErrorNote, errorMessage } from "./ui.tsx";

/** First launch: connect AI accounts, then create the first workspace. */
export function Welcome({ onWorkspaceCreated }: { onWorkspaceCreated: (id: string) => void }) {
  const accounts = useStore((s) => s.accounts);
  const ready = Object.values(accounts).some((a) => a.status === "ready");
  const [step, setStep] = useState<"accounts" | "workspace">("accounts");
  const [name, setName] = useState(() => t("workspace.defaultName"));
  const [error, setError] = useState<string | null>(null);

  const createWorkspace = async () => {
    setError(null);
    try {
      const workspaceId = newId("ws");
      await run({ type: "workspace.create", commandId: newId("cmd"), workspaceId, name: name.trim() });
      onWorkspaceCreated(workspaceId);
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  return (
    <div className="welcome">
      <div className="welcome-card page">
        <div className="brand big">
          <Logo size={40} />
          <span>Beseem</span>
        </div>
        <div className="steps" aria-hidden="true">
          <i className="done" />
          <i className={step === "workspace" ? "done" : ""} />
        </div>
        {step === "accounts" ? (
          <div className="stack stagger" key="accounts">
            <div>
              <h1 className="hero-title">
                <Marked text={t("welcome.title")} mark={t("welcome.titleMark")} />
              </h1>
              <p className="hero-sub">{t("welcome.intro")}</p>
            </div>
            <AccountsPanel />
            <div className="row end">
              <Button variant="primary" size="lg" icon="arrowRight" disabled={!ready} onClick={() => setStep("workspace")}>
                {t("common.continue")}
              </Button>
            </div>
          </div>
        ) : (
          <form
            key="workspace"
            className="stack stagger"
            onSubmit={(e) => {
              e.preventDefault();
              if (name.trim()) void createWorkspace();
            }}
          >
            <div>
              <h1 className="hero-title">{t("welcome.workspaceTitle")}</h1>
              <p className="hero-sub">{t("welcome.workspaceIntro")}</p>
            </div>
            <input className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} />
            <ErrorNote error={error} />
            <div className="row between">
              <Button type="button" variant="ghost" onClick={() => setStep("accounts")}>
                {t("common.back")}
              </Button>
              <Button type="submit" variant="primary" size="lg" icon="arrowRight" disabled={!name.trim()}>
                {t("welcome.createWorkspace")}
              </Button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
