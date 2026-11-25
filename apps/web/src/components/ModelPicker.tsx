import type { Account, ModelOption, ModelSelection, TaskModel, Workspace } from "@beseem/contracts";
import { useEffect, useState } from "react";
import { t, tm } from "../i18n/index.ts";
import { store, useStore } from "../state/store.ts";
import { Select, type SelectOption } from "./ui.tsx";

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

const DEFAULT_ONLY: ModelOption[] = [{ id: "", label: { key: "model.default", params: {} }, hint: null }];

/** The accounts of a workspace and their models, loaded from each account's CLI. */
function useWorkspaceModels(workspace: Workspace): { usable: Account[]; models: Record<string, ModelOption[]> } {
  const accounts = useStore((s) => s.accounts);
  const [models, setModels] = useState<Record<string, ModelOption[]>>({});
  const usable = workspace.accountIds.map((id) => accounts[id]).filter((a) => a !== undefined);
  const key = usable.map((a) => `${a.id}:${a.status}`).join(",");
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
  }, [key]);
  return { usable, models };
}

function accountGroup(account: Account): string {
  return account.status === "ready" ? account.label : t("model.accountNotConnected", { account: account.label });
}

/** Options of every account, each model with its hint, the current one kept even if unknown. */
function modelOptions(usable: Account[], models: Record<string, ModelOption[]>, current: ModelSelection | null, prefix = ""): SelectOption[] {
  return usable.flatMap((account) => {
    const list = models[account.id]?.length ? models[account.id]! : DEFAULT_ONLY;
    const known = !current || current.accountId !== account.id || list.some((m) => m.id === current.model);
    const all = known ? list : [...list, { id: current!.model, label: { key: "raw", params: { text: current!.model } }, hint: null }];
    return all.map((m) => ({
      value: `${prefix}${account.id}::${m.id}`,
      label: tm(m.label),
      hint: m.hint ? tm(m.hint) : undefined,
      group: usable.length > 1 || account.status !== "ready" ? accountGroup(account) : undefined,
    }));
  });
}

/** Account × model picker, limited to the accounts attributed to the workspace. */
export function ModelPicker({
  workspace,
  value,
  onChange,
  compact,
  up,
}: {
  workspace: Workspace;
  value: ModelSelection | null;
  onChange: (value: ModelSelection) => void;
  compact?: boolean;
  up?: boolean;
}) {
  const { usable, models } = useWorkspaceModels(workspace);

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
  return (
    <Select
      label={t("model.label")}
      icon="sparkles"
      compact={compact}
      up={up}
      className="model-picker"
      value={currentKey}
      options={modelOptions(usable, models, current)}
      onChange={(encoded) => {
        const [accountId, model] = encoded.split("::");
        onChange({ accountId: accountId!, model: model ?? "" });
      }}
    />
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
  const { usable, models } = useWorkspaceModels(workspace);
  const custom = value.mode === "custom" ? value.selection : null;
  const encoded = custom ? `custom::${custom.accountId}::${custom.model}` : value.mode;
  const options: SelectOption[] = [
    { value: "fast", label: t("task.modelFast"), hint: t("task.modelFastHint") },
    { value: "view", label: t("task.modelView") },
    ...modelOptions(usable, models, custom, "custom::").map((o) => ({ ...o, group: o.group ?? t("task.modelOther") })),
  ];
  return (
    <Select
      label={t("task.model")}
      icon="sparkles"
      className="model-picker"
      value={encoded}
      options={options}
      onChange={(next) => {
        const [mode, accountId, model] = next.split("::");
        if (mode === "fast" || mode === "view") onChange({ mode });
        else onChange({ mode: "custom", selection: { accountId: accountId!, model: model ?? "" } });
      }}
    />
  );
}
