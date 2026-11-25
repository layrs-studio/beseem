/**
 * Real-provider smoke test: runs ONE small turn per connected system account
 * (the logins already on this PC). Uses your subscription; keep it rare.
 *
 *   pnpm --filter @beseem/server smoke:real [claude|codex]
 */
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { App } from "../src/App.ts";
import { RpcServer } from "../src/server/RpcServer.ts";

const only = process.argv[2];
const dataDir = mkdtempSync(join(tmpdir(), "beseem-smoke-"));
const app = new App({ dataDir });
const server = new RpcServer(app, { host: "127.0.0.1", port: 0 });
await server.listen();
app.setBaseUrl(() => server.url);
await app.start();

const accounts = await app.accounts.detect();
for (const a of accounts) console.log(`account ${a.provider}: ${a.status} (cli ${a.cliVersion ?? "?"}, plan ${a.plan ?? "?"})`);

const cheapModel = { claude: "haiku", codex: "" } as const;
let failures = 0;
for (const account of accounts.filter((a) => a.status === "ready" && (!only || a.provider === only))) {
  const ws = `ws-${account.provider}`;
  await app.orchestrator.dispatch({ type: "workspace.create", commandId: `c-${ws}`, workspaceId: ws, name: "Smoke" });
  const started = Date.now();
  const result = await app.orchestrator.dispatch({
    type: "view.create",
    commandId: `c-v-${ws}`,
    viewId: `v-${ws}`,
    runId: `r-${ws}`,
    workspaceId: ws,
    need: "Une petite liste de courses avec trois articles d'exemple, qu'on peut cocher.",
    modelSelection: { accountId: account.id, model: cheapModel[account.provider] },
  });
  if (!result.ok) {
    console.log(`  ${account.provider}: rejected ${result.code}`);
    failures++;
    continue;
  }
  const deadline = Date.now() + 5 * 60_000;
  while (Date.now() < deadline) {
    const run = app.store.getRun(`r-${ws}`);
    if (run && !["queued", "running"].includes(run.status)) break;
    await new Promise((r) => setTimeout(r, 500));
  }
  const run = app.store.getRun(`r-${ws}`)!;
  const view = app.store.getView(`v-${ws}`)!;
  const html = view.currentVersion ? app.store.getVersion(view.id, view.currentVersion)!.html : "";
  const tools = app.store.listItems(view.id).filter((i) => i.kind === "tool_call").map((i) => `${i.toolName}:${i.toolStatus}`);
  const reply = app.store.listItems(view.id).filter((i) => i.kind === "assistant_message").map((i) => i.text).join(" | ");
  console.log(`  ${account.provider}: run ${run.status}${run.error ? ` (${run.error})` : ""} in ${Math.round((Date.now() - started) / 1000)}s`);
  console.log(`    title="${view.title}" versions=${view.latestVersion} dock=${view.layout.promptDock} html=${html.length} chars store=${app.store.listStore(view.id).map((e) => e.key).join(",")}`);
  console.log(`    tools: ${tools.join(", ")}`);
  console.log(`    reply: ${reply.slice(0, 300)}`);
  if (run.status !== "completed" || view.currentVersion === 0) failures++;
}

await server.close();
await app.stop();
rmSync(dataDir, { recursive: true, force: true });
process.exit(failures ? 1 : 0);
