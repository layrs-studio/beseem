import type { ModelOption, ModelSelection, Workspace } from "@beseem/contracts";
import { useEffect, useState } from "react";
import { store, useStore } from "../state/store.ts";

const modelCache = new Map<string, Promise<ModelOption[]>>();

export function loadModels(accountId: string): Promise<ModelOption[]> {
  let pending = modelCache.get(accountId);
  if (!pending) {
    pending = store.rpc.call("accounts.models", { accountId }).catch(() => []);
    modelCache.set(accountId, pending);
  }
  return pending;
}

/** Account × model picker, limited to the accounts attributed to the workspace. */
export function ModelPicker({
  workspace,
  value,
  onChange,
  compact,
}: {
  workspace: Workspace;
  value: ModelSelection | null;
  onChange: (value: ModelSelection) => void;
  compact?: boolean;
}) {
  const accounts = useStore((s) => s.accounts);
  const [models, setModels] = useState<Record<string, ModelOption[]>>({});
  const usable = workspace.accountIds.map((id) => accounts[id]).filter((a) => a !== undefined);

  useEffect(() => {
    let alive = true;
    for (const account of usable) {
      void loadModels(account.id).then((list) => {
        if (alive) setModels((m) => ({ ...m, [account.id]: list }));
      });
    }
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [usable.map((a) => a.id).join(",")]);

  // A choice pointing at an account the workspace no longer uses falls back to a usable one,
  // and the parent is told, so what is shown is what will be sent.
  const isUsable = (m: ModelSelection | null) => !!m && usable.some((a) => a.id === m.accountId);
  const current: ModelSelection | null = isUsable(value)
    ? value
    : isUsable(workspace.defaultModel)
      ? workspace.defaultModel
      : usable[0]
        ? { accountId: usable[0].id, model: "" }
        : null;
  const valueKey = value ? `${value.accountId}::${value.model}` : "";
  const currentKey = current ? `${current.accountId}::${current.model}` : "";
  useEffect(() => {
    if (current && valueKey !== currentKey) onChange(current);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [valueKey, currentKey]);

  if (!current) return <span className="muted small">Aucun compte IA</span>;
  const encoded = currentKey;

  return (
    <select
      className={`model-picker ${compact ? "compact" : ""}`}
      value={encoded}
      aria-label="Modèle"
      onChange={(e) => {
        const [accountId, model] = e.target.value.split("::");
        onChange({ accountId: accountId!, model: model ?? "" });
      }}
    >
      {usable.map((account) => {
        const list = models[account.id] ?? [{ id: "", label: "Par défaut", hint: "" }];
        const options = list.some((m) => m.id === current.model) || current.accountId !== account.id
          ? list
          : [...list, { id: current.model, label: current.model, hint: "" }];
        return (
          <optgroup key={account.id} label={`${account.label}${account.status === "ready" ? "" : " (non connecté)"}`}>
            {options.map((m) => (
              <option key={m.id || "default"} value={`${account.id}::${m.id}`}>
                {m.label}
                {m.hint && !compact ? ` — ${m.hint}` : ""}
              </option>
            ))}
          </optgroup>
        );
      })}
    </select>
  );
}
