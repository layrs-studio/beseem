import { useState } from "react";
import { newId, run, useStore } from "../state/store.ts";
import { AccountsPanel } from "./Accounts.tsx";
import { Button, ErrorNote, errorMessage } from "./ui.tsx";

/** First launch: connect AI accounts, then create the first workspace. */
export function Welcome({ onWorkspaceCreated }: { onWorkspaceCreated: (id: string) => void }) {
  const accounts = useStore((s) => s.accounts);
  const ready = Object.values(accounts).some((a) => a.status === "ready");
  const [step, setStep] = useState<"accounts" | "workspace">("accounts");
  const [name, setName] = useState("Travail");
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
      <div className="welcome-card">
        <div className="brand big">
          <img src="/favicon.svg" alt="" width={32} height={32} />
          <span>Beseem</span>
        </div>
        {step === "accounts" ? (
          <>
            <h1>Bienvenue</h1>
            <p className="muted">
              Beseem construit des outils sur mesure avec l'IA. Commencez par connecter votre abonnement Claude ou
              ChatGPT.
            </p>
            <AccountsPanel />
            <div className="row end">
              <Button variant="primary" disabled={!ready} onClick={() => setStep("workspace")}>
                Continuer
              </Button>
            </div>
          </>
        ) : (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault();
              if (name.trim()) void createWorkspace();
            }}
          >
            <h1>Votre premier workspace</h1>
            <p className="muted">
              Un workspace regroupe les vues d'un grand sujet. Vous pourrez en créer d'autres, par exemple « Perso ».
            </p>
            <input className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} />
            <ErrorNote error={error} />
            <div className="row between">
              <Button type="button" variant="ghost" onClick={() => setStep("accounts")}>
                Retour
              </Button>
              <Button type="submit" variant="primary" disabled={!name.trim()}>
                Créer le workspace
              </Button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
