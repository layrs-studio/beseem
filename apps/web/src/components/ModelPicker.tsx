import type { ModelOption, ModelSelection, TaskModel, Workspace } from "@beseem/contracts";
import { useEffect, useState } from "react";
import { t, tm } from "../i18n/index.ts";
import { store, useStore } from "../state/store.ts";

const modelCache = new Map<string, Promise<ModelOption[]>>();

export function loadModels(accountId: string): Promise<ModelOption[]> {
  let pending = modelCache.get(accountId);
  if (!pending) {
    // A failure is not kept: the next picker asks again.
    pending = store.rpc.call("accounts.models", { accountId }).catch(() => {
      modelCache.delete(accountId);
      return [];
    });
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

  if (!current) return <span className="muted small">{t("model.none")}</span>;
  const encoded = currentKey;

  return (
    <select
      className={`model-picker ${compact ? "compact" : ""}`}
      value={encoded}
      aria-label={t("model.label")}
      onChange={(e) => {
        const [accountId, model] = e.target.value.split("::");
        onChange({ accountId: accountId!, model: model ?? "" });
      }}
    >
      {usable.map((account) => {
        const list: ModelOption[] = models[account.id] ?? [{ id: "", label: { key: "model.default", params: {} }, hint: null }];
        const options: ModelOption[] =
          list.some((m) => m.id === current.model) || current.accountId !== account.id
            ? list
            : [...list, { id: current.model, label: { key: "raw", params: { text: current.model } }, hint: null }];
        return (
          <optgroup
            key={account.id}
            label={account.status === "ready" ? account.label : t("model.accountNotConnected", { account: account.label })}
          >
            {options.map((m) => (
              <option key={m.id || "default"} value={`${account.id}::${m.id}`}>
                {tm(m.label)}
                {m.hint && !compact ? ` — ${tm(m.hint)}` : ""}
              </option>
            ))}
          </optgroup>
        );
      })}
    </select>
  );
}

/** Model of a task: the fast model (default), the view's model, or a chosen one. */
export function TaskModelPicker({
  workspace,
  value,
  onChange,
}: {
  workspace: Workspace;
  value: TaskModel;
  onChange: (value: TaskModel) => void;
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

  const encoded = value.mode === "custom" ? `custom::${value.selection.accountId}::${value.selection.model}` : value.mode;
  return (
    <select
      className="model-picker"
      value={encoded}
      aria-label={t("task.model")}
      onChange={(e) => {
        const [mode, accountId, model] = e.target.value.split("::");
        if (mode === "fast" || mode === "view") onChange({ mode });
        else onChange({ mode: "custom", selection: { accountId: accountId!, model: model ?? "" } });
      }}
    >
      <option value="fast">{t("task.modelFast")}</option>
      <option value="view">{t("task.modelView")}</option>
      {usable.map((account) => {
        const list: ModelOption[] = models[account.id] ?? [{ id: "", label: { key: "model.default", params: {} }, hint: null }];
        const known = value.mode !== "custom" || value.selection.accountId !== account.id || list.some((m) => m.id === value.selection.model);
        const options: ModelOption[] = known
          ? list
          : [...list, { id: value.mode === "custom" ? value.selection.model : "", label: { key: "raw", params: { text: value.mode === "custom" ? value.selection.model : "" } }, hint: null }];
        return (
          <optgroup key={account.id} label={account.label}>
            {options.map((m) => (
              <option key={m.id || "default"} value={`custom::${account.id}::${m.id}`}>
                {tm(m.label)}
              </option>
            ))}
          </optgroup>
        );
      })}
    </select>
  );
}
