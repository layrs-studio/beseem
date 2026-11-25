import type { ModelSelection, Workspace } from "@beseem/contracts";
import { useState } from "react";
import { navigate } from "../router.ts";
import { newId, run } from "../state/store.ts";
import { ModelPicker } from "./ModelPicker.tsx";
import { Button, ErrorNote, Spinner, errorMessage } from "./ui.tsx";

const EXAMPLES = [
  "Je veux préparer mes entretiens individuels de la semaine sans relire trois semaines de notes",
  "Suivre les demandes de congés de mon équipe et voir la couverture par jour",
  "Un tableau de mes notes de frais du mois, avec le total et ce qu'il manque comme justificatifs",
  "Une liste des relances fournisseurs à faire, avec la date de la dernière relance",
];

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
        <h1>De quoi avez-vous besoin ?</h1>
        <p className="muted">
          Décrivez votre besoin avec vos mots. L'IA construit une vue sur mesure, que vous pourrez faire évoluer
          ensuite.
        </p>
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
            placeholder="Ex. : Je perds du temps à valider les congés sans vision d'ensemble…"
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
                Connecter un compte IA
              </Button>
            ) : (
              <ModelPicker workspace={workspace} value={model} onChange={setModel} />
            )}
            <Button type="submit" variant="primary" disabled={!need.trim() || busy || noAccount}>
              {busy ? <Spinner /> : null} Créer la vue
            </Button>
          </div>
        </form>
        <ErrorNote error={error} />
        <div className="examples">
          <div className="side-title">Exemples</div>
          {EXAMPLES.map((ex) => (
            <button key={ex} className="example" onClick={() => setNeed(ex)}>
              {ex}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
