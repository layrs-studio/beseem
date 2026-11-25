import { buildCanvasDocument } from "@beseem/contracts";
import { afterEach, describe, expect, it } from "vitest";
import { createHarness, waitFor, type Harness } from "../testing/harness.ts";
import { isLostSession } from "./RunExecutor.ts";

let h: Harness;
afterEach(async () => {
  await h?.close();
  h = undefined as unknown as Harness;
});

describe("run robustness", () => {
  it("settles a run left running with no live turn, when the user presses Stop", async () => {
    h = await createHarness();
    const { workspaceId } = await h.setupWorkspace();
    await h.dispatch({ type: "view.create", viewId: "v1", runId: "r1", workspaceId, need: "Notes" });
    await h.app.worker.drain();
    // Simulate a run stuck in "running" (its settle failed earlier).
    const run = h.app.store.getRun("r1")!;
    await h.app.orchestrator.write("view:v1", () => ({
      events: [{ type: "run.upserted", run: { ...run, status: "running", completedAt: null } }],
    }));
    const stop = await h.dispatch({ type: "run.interrupt", runId: "r1" });
    expect(stop.ok).toBe(true);
    await waitFor(() => h.app.store.getRun("r1")?.status === "interrupted");
  });

  it("reconcile settles active runs whose effect is gone, and leaves live ones alone", async () => {
    h = await createHarness();
    const { workspaceId } = await h.setupWorkspace();
    await h.dispatch({ type: "view.create", viewId: "v1", runId: "r1", workspaceId, need: "[slow]" });
    await waitFor(() => h.app.store.getRun("r1")?.status === "running");
    await h.dispatch({ type: "view.sendMessage", viewId: "v1", runId: "r2", text: "Ensuite" });

    const statusOf = (key: string) => h.app.worker.statusOf(key);
    expect(await h.app.executor.reconcile(statusOf)).toBe(0); // r1 leased + live, r2 pending

    h.app.db.run("DELETE FROM outbox WHERE dedupe_key = 'run.start:r2'");
    expect(await h.app.executor.reconcile(statusOf)).toBe(1);
    expect(h.app.store.getRun("r2")?.status).toBe("interrupted");
    await h.dispatch({ type: "run.interrupt", runId: "r1" });
    await h.app.worker.drain();
  });

  it("falls back to the workspace's model when the view's account was removed", async () => {
    h = await createHarness();
    const { workspaceId, accountId } = await h.setupWorkspace();
    await h.app.accounts.add("second", "codex", "Autre");
    await h.dispatch({
      type: "workspace.setAccounts",
      workspaceId,
      accountIds: [accountId, "second"],
      defaultModel: { accountId, model: "" },
    });
    await h.dispatch({
      type: "view.create",
      viewId: "v1",
      runId: "r1",
      workspaceId,
      need: "Notes",
      modelSelection: { accountId: "second", model: "" },
    });
    await h.app.worker.drain();
    await h.app.accounts.remove("second");
    const result = await h.dispatch({ type: "view.sendMessage", viewId: "v1", runId: "r2", text: "Encore" });
    expect(result.ok).toBe(true);
    expect(h.app.store.getRun("r2")?.modelSelection.accountId).toBe(accountId);
  });
});

describe("helpers", () => {
  it("recognises lost provider sessions only", () => {
    expect(isLostSession("Claude a rencontré une erreur : No conversation found with session ID: abc")).toBe(true);
    expect(isLostSession("thread 019a not found")).toBe(true);
    expect(isLostSession("La limite d'utilisation de ce compte Claude est atteinte.")).toBe(false);
    expect(isLostSession("Ce compte Claude n'est pas connecté.")).toBe(false);
  });

  it("puts the canvas CSP in <head>, never inside <header>", () => {
    const doc = buildCanvasDocument("<html><body><header class='top'>Titre</header></body></html>", "n1");
    expect(doc.indexOf("Content-Security-Policy")).toBeLessThan(doc.indexOf("<body>"));
    expect(doc).toContain("<head><meta http-equiv=\"Content-Security-Policy\"");
    expect(doc).toContain("form-action 'none'");
    const withHead = buildCanvasDocument("<html><head lang='fr'><title>x</title></head><body></body></html>", "n2");
    expect(withHead.indexOf("Content-Security-Policy")).toBeLessThan(withHead.indexOf("<title>"));
    expect(withHead).toContain('"n2"');
  });
});
