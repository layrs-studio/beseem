import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import type { ServerFrame } from "@beseem/contracts";
import { afterEach, describe, expect, it } from "vitest";
import WebSocket from "ws";
import { z } from "zod";
import { createHarness, type Harness } from "../testing/harness.ts";
import { RpcServer } from "./RpcServer.ts";

let h: Harness;
let server: RpcServer;
afterEach(async () => {
  await server?.close();
  await h?.close();
});

async function start() {
  h = await createHarness();
  server = new RpcServer(h.app, { host: "127.0.0.1", port: 0 });
  await server.listen();
  h.app.setBaseUrl(() => server.url);
}

function connect(origin?: string): Promise<{
  call: (method: string, params?: unknown) => Promise<unknown>;
  frames: ServerFrame[];
  close: () => void;
}> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`${server.url.replace("http", "ws")}/ws`, origin ? { origin } : {});
    const frames: ServerFrame[] = [];
    const pending = new Map<number, (f: ServerFrame) => void>();
    let next = 1;
    ws.on("message", (data) => {
      const frame = JSON.parse(data.toString()) as ServerFrame;
      frames.push(frame);
      if (frame.type === "response") pending.get(frame.id)?.(frame);
    });
    ws.on("error", reject);
    ws.on("open", () =>
      resolve({
        frames,
        close: () => ws.close(),
        call: (method, params = {}) =>
          new Promise((res, rej) => {
            const id = next++;
            pending.set(id, (f) => (f.type === "response" && f.ok ? res(f.result) : rej(f)));
            ws.send(JSON.stringify({ id, method, params }));
          }),
      }),
    );
  });
}

describe("rpc server", () => {
  it("serves snapshots, dispatches commands and streams events", async () => {
    await start();
    const { workspaceId } = await h.setupWorkspace();
    const client = await connect();
    const snapshot = (await client.call("shell.snapshot")) as { sequence: number; workspaces: unknown[] };
    expect(snapshot.workspaces).toHaveLength(1);
    await client.call("events.subscribe", { afterSequence: snapshot.sequence });
    const result = await client.call("dispatch", {
      command: { type: "view.create", commandId: "c1", viewId: "v1", runId: "r1", workspaceId, need: "Notes" },
    });
    expect(result).toMatchObject({ ok: true });
    await h.app.worker.drain();
    const types = client.frames.flatMap((f) => (f.type === "push" && f.kind === "event" ? [f.envelope.event.type] : []));
    expect(types).toContain("view.upserted");
    expect(types).toContain("view.version.added");
    const sequences = client.frames.flatMap((f) => (f.type === "push" && f.kind === "event" ? [f.envelope.sequence] : []));
    expect(sequences).toEqual([...sequences].sort((a, b) => a - b));
    const view = (await client.call("view.snapshot", { viewId: "v1" })) as { currentHtml: string };
    expect(view.currentHtml).toContain("Notes");
    client.close();
  });

  it("refuses sockets from foreign origins", async () => {
    await start();
    await expect(connect("https://evil.example")).rejects.toBeTruthy();
  });

  it("exposes a turn's tools over MCP only with its token", async () => {
    await start();
    const echo = {
      name: "echo",
      description: "Echo",
      input: { text: z.string() },
      handler: async (args: Record<string, unknown>) => ({ text: `écho: ${String(args.text)}` }),
    };
    const token = h.app.gateway.issue([echo]);
    const client = new Client({ name: "test", version: "0" });
    await client.connect(
      new StreamableHTTPClientTransport(new URL(`${server.url}/mcp`), {
        requestInit: { headers: { Authorization: `Bearer ${token}` } },
      }),
    );
    const tools = await client.listTools();
    expect(tools.tools.map((t) => t.name)).toEqual(["echo"]);
    const out = await client.callTool({ name: "echo", arguments: { text: "salut" } });
    expect(out.content).toEqual([{ type: "text", text: "écho: salut" }]);
    await client.close();

    h.app.gateway.revoke(token);
    const denied = await fetch(`${server.url}/mcp`, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}`, "content-type": "application/json" },
      body: "{}",
    });
    expect(denied.status).toBe(401);
  });
});
