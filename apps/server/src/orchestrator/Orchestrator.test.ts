import { afterEach, describe, expect, it } from "vitest";
import { createHarness, waitFor, type Harness } from "../testing/harness.ts";

let h: Harness;
afterEach(async () => {
  await h?.close();
  h = undefined as unknown as Harness;
});

describe("commands", () => {
  it("replays a command dispatched twice instead of running it again", async () => {
    h = await createHarness();
    const first = await h.app.orchestrator.dispatch({
      type: "workspace.create",
      commandId: "c1",
      workspaceId: "w1",
      name: "Perso",
    });
    const second = await h.app.orchestrator.dispatch({
      type: "workspace.create",
      commandId: "c1",
      workspaceId: "w1",
      name: "Perso",
    });
    expect(first).toMatchObject({ ok: true, replayed: false });
    expect(second).toMatchObject({ ok: true, replayed: true });
    expect(h.app.store.listWorkspaces()).toHaveLength(1);
  });

  it("records rejections so a retry gets the same answer", async () => {
    h = await createHarness();
    await h.app.orchestrator.dispatch({ type: "workspace.create", commandId: "w", workspaceId: "w1", name: "Vide" });
    const command = {
      type: "view.create" as const,
      commandId: "v",
      viewId: "v1",
      runId: "r1",
      workspaceId: "w1",
      need: "Suivre mes congés",
    };
    const first = await h.app.orchestrator.dispatch(command);
    const again = await h.app.orchestrator.dispatch(command);
    expect(first).toMatchObject({ ok: false, code: "no_account" });
    expect(again).toMatchObject({ ok: false, code: "no_account", replayed: true });
    expect(h.app.store.getView("v1")).toBeUndefined();
  });

  it("rejects invalid commands without throwing", async () => {
    h = await createHarness();
    const result = await h.app.orchestrator.dispatch({ type: "view.create", commandId: "x" });
    expect(result).toMatchObject({ ok: false, code: "invalid_command" });
  });

  it("refuses an account that is not attributed to the workspace", async () => {
    h = await createHarness();
    const { workspaceId } = await h.setupWorkspace();
    await h.app.accounts.add("other", "codex", "Autre");
    const result = await h.dispatch({
      type: "view.create",
      viewId: "v1",
      runId: "r1",
      workspaceId,
      need: "Tableau de bord",
      modelSelection: { accountId: "other", model: "" },
    });
    expect(result).toMatchObject({ ok: false, code: "account_not_in_workspace" });
  });
});

describe("views and runs", () => {
  it("builds a view from a need", async () => {
    h = await createHarness();
    const { workspaceId } = await h.setupWorkspace();
    const result = await h.dispatch({
      type: "view.create",
      viewId: "v1",
      runId: "r1",
      workspaceId,
      need: "Préparer mes 1:1 de la semaine",
    });
    expect(result.ok).toBe(true);
    await h.app.worker.drain();

    const view = h.app.store.getView("v1")!;
    expect(view).toMatchObject({ currentVersion: 1, latestVersion: 1, status: "idle" });
    expect(Object.keys(view.providerSessions)).toHaveLength(1);
    expect(h.app.store.getVersion("v1", 1)?.html).toContain("Préparer mes 1:1");
    expect(h.app.store.getRun("r1")).toMatchObject({ status: "completed" });
    expect(h.app.store.getStoreEntry("v1", "dernier_message")?.value).toBe("Préparer mes 1:1 de la semaine");

    const kinds = h.app.store.listItems("v1").map((i) => i.kind);
    expect(kinds[0]).toBe("user_message");
    expect(kinds).toContain("view_change");
    expect(kinds).toContain("assistant_message");
    expect(h.app.store.listItems("v1").every((i) => !i.streaming)).toBe(true);
  });

  it("queues messages sent while a turn runs, and interrupts on demand", async () => {
    h = await createHarness();
    const { workspaceId } = await h.setupWorkspace();
    await h.dispatch({ type: "view.create", viewId: "v1", runId: "r1", workspaceId, need: "Lente [slow]" });
    await waitFor(() => h.app.store.getRun("r1")?.status === "running");

    await h.dispatch({ type: "view.sendMessage", viewId: "v1", runId: "r2", text: "Ajoute un filtre" });
    await new Promise((r) => setTimeout(r, 100));
    expect(h.app.store.getRun("r2")?.status).toBe("queued");

    const interrupt = await h.dispatch({ type: "run.interrupt", runId: "r1" });
    expect(interrupt.ok).toBe(true);
    await h.app.worker.drain();

    expect(h.app.store.getRun("r1")).toMatchObject({ status: "interrupted", error: null });
    expect(h.app.store.getRun("r2")).toMatchObject({ status: "completed" });
    expect(h.app.store.getView("v1")).toMatchObject({ status: "idle", currentVersion: 1 });
  });

  it("cancels a queued turn without running it", async () => {
    h = await createHarness();
    const { workspaceId } = await h.setupWorkspace();
    await h.dispatch({ type: "view.create", viewId: "v1", runId: "r1", workspaceId, need: "[slow]" });
    await waitFor(() => h.app.store.getRun("r1")?.status === "running");
    await h.dispatch({ type: "view.sendMessage", viewId: "v1", runId: "r2", text: "Plus tard" });
    await h.dispatch({ type: "run.interrupt", runId: "r2" });
    expect(h.app.store.getRun("r2")?.status).toBe("cancelled");
    await h.dispatch({ type: "run.interrupt", runId: "r1" });
    await h.app.worker.drain();
    expect(h.app.store.listItems("v1").filter((i) => i.runId === "r2" && i.kind !== "user_message")).toEqual([]);
  });

  it("reports a failed turn on the view", async () => {
    h = await createHarness();
    const { workspaceId } = await h.setupWorkspace();
    await h.dispatch({ type: "view.create", viewId: "v1", runId: "r1", workspaceId, need: "Casse [fail]" });
    await h.app.worker.drain();
    expect(h.app.store.getRun("r1")).toMatchObject({ status: "failed", error: "Échec simulé." });
    expect(h.app.store.getView("v1")?.status).toBe("error");
    expect(h.app.store.listItems("v1").some((i) => i.kind === "error")).toBe(true);
  });

  it("restores an old version as a new version", async () => {
    h = await createHarness();
    const { workspaceId } = await h.setupWorkspace();
    await h.dispatch({ type: "view.create", viewId: "v1", runId: "r1", workspaceId, need: "Première" });
    await h.app.worker.drain();
    await h.dispatch({ type: "view.sendMessage", viewId: "v1", runId: "r2", text: "Seconde" });
    await h.app.worker.drain();
    expect(h.app.store.getView("v1")?.currentVersion).toBe(2);

    const restored = await h.dispatch({ type: "view.restoreVersion", viewId: "v1", version: 1 });
    expect(restored.ok).toBe(true);
    const view = h.app.store.getView("v1")!;
    expect(view).toMatchObject({ currentVersion: 3, latestVersion: 3 });
    expect(h.app.store.getVersion("v1", 3)?.html).toBe(h.app.store.getVersion("v1", 1)?.html);
    expect(h.app.store.listVersions("v1").map((v) => v.author)).toEqual(["ai", "ai", "user"]);
  });

  it("keeps workspaces isolated", async () => {
    h = await createHarness();
    const perso = await h.setupWorkspace("Perso");
    const travail = await h.setupWorkspace("Travail");
    await h.dispatch({ type: "workspace.setAccounts", workspaceId: travail.workspaceId, accountIds: [travail.accountId], defaultModel: null });
    const result = await h.dispatch({
      type: "view.create",
      viewId: "v1",
      runId: "r1",
      workspaceId: travail.workspaceId,
      need: "Congés",
      modelSelection: { accountId: perso.accountId, model: "" },
    });
    expect(result).toMatchObject({ ok: false, code: "account_not_in_workspace" });
  });
});
