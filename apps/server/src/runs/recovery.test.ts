import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { App } from "../App.ts";
import { waitFor } from "../testing/harness.ts";

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

describe("restart recovery", () => {
  it("settles a turn that was running when the process died, then runs the queue", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "beseem-recovery-"));
    dirs.push(dataDir);

    const first = new App({ dataDir, fakeProviders: true, workerPollMs: 20 });
    await first.start();
    await first.accounts.add("a1", "claude", "Test");
    await first.orchestrator.dispatch({ type: "workspace.create", commandId: "w", workspaceId: "w1", name: "Travail" });
    await first.orchestrator.dispatch({
      type: "view.create",
      commandId: "v",
      viewId: "v1",
      runId: "r1",
      workspaceId: "w1",
      need: "[slow]",
    });
    await waitFor(() => first.store.getRun("r1")?.status === "running");
    await first.orchestrator.dispatch({
      type: "view.sendMessage",
      commandId: "m",
      viewId: "v1",
      runId: "r2",
      text: "Ensuite",
    });
    // Simulate a crash: the database keeps the leased effect and the running turn.
    first.db.close();

    const second = new App({ dataDir, fakeProviders: true, workerPollMs: 20 });
    await second.start();
    await second.worker.drain();
    expect(second.store.getRun("r1")).toMatchObject({
      status: "interrupted",
      error: "Interrompu par le redémarrage de Beseem.",
    });
    expect(second.store.getRun("r2")?.status).toBe("completed");
    expect(second.store.getView("v1")).toMatchObject({ status: "idle", currentVersion: 1 });
    await second.stop();
    await first.worker.stop();
  });
});
