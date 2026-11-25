import type { Command } from "@beseem/contracts";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { App, type AppOptions } from "../App.ts";

/** A command whose commandId is optional (distributes over the union). */
export type CommandInput = Command extends infer C
  ? C extends Command
    ? Omit<C, "commandId"> & { commandId?: string }
    : never
  : never;

export interface Harness {
  app: App;
  dataDir: string;
  dispatch(command: CommandInput): ReturnType<App["orchestrator"]["dispatch"]>;
  /** Creates a ready (fake) account and a workspace using it. */
  setupWorkspace(name?: string): Promise<{ workspaceId: string; accountId: string }>;
  close(): Promise<void>;
}

export async function createHarness(options: Partial<AppOptions> & { dataDir?: string } = {}): Promise<Harness> {
  const dataDir = options.dataDir ?? mkdtempSync(join(tmpdir(), "beseem-test-"));
  const app = new App({ dataDir, inMemory: true, fakeProviders: true, workerPollMs: 20, ...options });
  await app.start();
  const harness: Harness = {
    app,
    dataDir,
    dispatch: (command) =>
      app.orchestrator.dispatch({ commandId: randomUUID(), ...command } as Command),
    async setupWorkspace(name = "Travail") {
      const accountId = `acc-${randomUUID()}`;
      await app.accounts.add(accountId, "claude", "Test");
      const workspaceId = `ws-${randomUUID()}`;
      const result = await harness.dispatch({ type: "workspace.create", workspaceId, name });
      if (!result.ok) throw new Error(result.message ?? "workspace.create failed");
      return { workspaceId, accountId };
    },
    async close() {
      await app.stop();
      if (!options.dataDir) rmSync(dataDir, { recursive: true, force: true });
    },
  };
  return harness;
}

export async function waitFor(check: () => boolean, timeoutMs = 5000): Promise<void> {
  const start = Date.now();
  while (!check()) {
    if (Date.now() - start > timeoutMs) throw new Error("waitFor timed out");
    await new Promise((r) => setTimeout(r, 10));
  }
}
