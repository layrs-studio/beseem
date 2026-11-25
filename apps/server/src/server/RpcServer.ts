import {
  ProviderKind,
  RpcRequest,
  type EventEnvelope,
  type RpcMethod,
  type RpcMethods,
  type ServerFrame,
  type ViewSnapshot,
} from "@beseem/contracts";
import { existsSync, readFileSync, statSync } from "node:fs";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { extname, isAbsolute, join, normalize, relative, resolve } from "node:path";
import { WebSocketServer, type WebSocket } from "ws";
import { z } from "zod";
import type { App } from "../App.ts";

type Handler<M extends RpcMethod> = (
  params: RpcMethods[M]["params"],
  conn: Connection,
) => Promise<RpcMethods[M]["result"]> | RpcMethods[M]["result"];

class RpcError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

interface Connection {
  socket: WebSocket;
  /** Last sequence sent; null until the client subscribes. */
  cursor: number | null;
}

const MIME: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".ico": "image/x-icon",
  ".json": "application/json",
  ".woff2": "font/woff2",
};

const id = z.string().min(1).max(200);

export interface RpcServerOptions {
  host: string;
  port: number;
  /** Built web app to serve (production). */
  webDir?: string;
  /** Extra origins allowed to open the socket (the Vite dev server). */
  allowedOrigins?: string[];
}

/**
 * HTTP + WebSocket server: serves the web app, Beseem's MCP endpoint and a JSON-RPC
 * socket. Bound to localhost; sockets from other origins are refused.
 */
export class RpcServer {
  private readonly http: Server;
  private readonly wss: WebSocketServer;
  private readonly connections = new Set<Connection>();
  private port = 0;

  constructor(
    private readonly app: App,
    private readonly options: RpcServerOptions,
  ) {
    this.http = createServer((req, res) => void this.onHttp(req, res));
    this.wss = new WebSocketServer({ noServer: true, maxPayload: 8 * 1024 * 1024 });
    this.http.on("upgrade", (req, socket, head) => {
      if (new URL(req.url ?? "/", "http://x").pathname !== "/ws" || !this.originAllowed(req)) {
        socket.destroy();
        return;
      }
      this.wss.handleUpgrade(req, socket, head, (ws) => this.onSocket(ws));
    });
    app.sink.subscribe((envelope) => this.broadcastEvent(envelope));
    app.accounts.onLogin((state) => this.broadcast({ type: "push", kind: "login", state }));
    app.runtimes.onProgress((progress) => this.broadcast({ type: "push", kind: "runtime", progress }));
  }

  get url(): string {
    return `http://${this.options.host}:${this.port}`;
  }

  listen(): Promise<void> {
    return new Promise((resolvePromise, reject) => {
      this.http.once("error", reject);
      this.http.listen(this.options.port, this.options.host, () => {
        const address = this.http.address();
        this.port = typeof address === "object" && address ? address.port : this.options.port;
        resolvePromise();
      });
    });
  }

  close(): Promise<void> {
    for (const c of this.connections) c.socket.terminate();
    this.wss.close();
    return new Promise((r) => this.http.close(() => r()));
  }

  private originAllowed(req: IncomingMessage): boolean {
    const origin = req.headers.origin;
    if (!origin) return true; // non-browser clients (tests, CLI)
    const allowed = new Set([
      `http://${this.options.host}:${this.port}`,
      `http://localhost:${this.port}`,
      `http://127.0.0.1:${this.port}`,
      ...(this.options.allowedOrigins ?? []),
    ]);
    return allowed.has(origin);
  }

  // ---- HTTP --------------------------------------------------------------

  private async onHttp(req: IncomingMessage, res: ServerResponse): Promise<void> {
    const path = new URL(req.url ?? "/", "http://x").pathname;
    try {
      if (path === "/mcp") {
        if (req.method !== "POST") {
          res.writeHead(405).end();
          return;
        }
        const body = await readJson(req);
        await this.app.gateway.handle(req, res, body);
        return;
      }
      if (path === "/health") {
        res.writeHead(200, { "content-type": "application/json" }).end('{"ok":true}');
        return;
      }
      this.serveStatic(path, res);
    } catch (error) {
      if (!res.headersSent) res.writeHead(500).end(String(error));
    }
  }

  private serveStatic(path: string, res: ServerResponse): void {
    const root = this.options.webDir;
    if (!root || !existsSync(root)) {
      res
        .writeHead(200, { "content-type": "text/plain; charset=utf-8" })
        .end("Beseem server is running. Start the web app with `pnpm dev`.");
      return;
    }
    let decoded: string;
    try {
      decoded = decodeURIComponent(path);
    } catch {
      decoded = "/";
    }
    const base = resolve(root);
    let file = resolve(base, normalize(decoded).replace(/^([/\\])+/, ""));
    const rel = relative(base, file);
    const inside = rel === "" || (!rel.startsWith("..") && !isAbsolute(rel));
    if (!inside || !existsSync(file) || statSync(file).isDirectory()) {
      file = join(root, "index.html"); // SPA fallback
    }
    res.writeHead(200, {
      "content-type": MIME[extname(file)] ?? "application/octet-stream",
      "x-content-type-options": "nosniff",
    });
    res.end(readFileSync(file));
  }

  // ---- WebSocket ---------------------------------------------------------

  private onSocket(socket: WebSocket): void {
    const conn: Connection = { socket, cursor: null };
    this.connections.add(conn);
    socket.on("close", () => this.connections.delete(conn));
    socket.on("message", (data) => void this.onMessage(conn, data.toString()));
  }

  private send(conn: Connection, frame: ServerFrame): void {
    if (conn.socket.readyState === conn.socket.OPEN) conn.socket.send(JSON.stringify(frame));
  }

  private broadcast(frame: ServerFrame): void {
    for (const conn of this.connections) this.send(conn, frame);
  }

  private broadcastEvent(envelope: EventEnvelope): void {
    for (const conn of this.connections) {
      if (conn.cursor === null || envelope.sequence <= conn.cursor) continue;
      conn.cursor = envelope.sequence;
      this.send(conn, { type: "push", kind: "event", envelope });
    }
  }

  private async onMessage(conn: Connection, raw: string): Promise<void> {
    let request: RpcRequest;
    try {
      request = RpcRequest.parse(JSON.parse(raw));
    } catch {
      return;
    }
    try {
      const handler = this.handlers[request.method as RpcMethod] as Handler<RpcMethod> | undefined;
      if (!handler) throw new RpcError("unknown_method", `Unknown method ${request.method}`);
      const result = await handler((request.params ?? {}) as never, conn);
      this.send(conn, { type: "response", id: request.id, ok: true, result });
    } catch (error) {
      const code = error instanceof RpcError ? error.code : "internal";
      const message = error instanceof Error ? error.message : String(error);
      if (code === "internal") console.error(`[rpc] ${request.method} failed`, error);
      this.send(conn, { type: "response", id: request.id, ok: false, error: { code, message } });
    }
  }

  private viewSnapshot(viewId: string): ViewSnapshot {
    const { store, sink } = this.app;
    const sequence = sink.lastSequence();
    const view = store.getView(viewId);
    if (!view) throw new RpcError("not_found", "Vue introuvable.");
    return {
      sequence,
      view,
      versions: store.listVersions(viewId),
      currentHtml:
        view.currentVersion > 0 ? (store.getVersion(viewId, view.currentVersion)?.html ?? null) : null,
      items: store.listItems(viewId),
      runs: store.listRunsForView(viewId),
    };
  }

  private readonly handlers: { [M in RpcMethod]: Handler<M> } = {
    "shell.snapshot": () => {
      const { store, sink } = this.app;
      return {
        sequence: sink.lastSequence(),
        workspaces: store.listWorkspaces(),
        views: store.listViews(),
        accounts: store.listAccounts(),
        activeRuns: store.listActiveRuns(),
      };
    },
    "view.snapshot": (params) => this.viewSnapshot(id.parse(params.viewId)),
    "view.version": (params) => {
      const v = this.app.store.getVersion(id.parse(params.viewId), z.number().int().parse(params.version));
      if (!v) throw new RpcError("not_found", "Version introuvable.");
      return v;
    },
    dispatch: (params) => this.app.orchestrator.dispatch(params.command),
    "events.subscribe": (params, conn) => {
      const after = z.number().int().nonnegative().parse(params.afterSequence);
      const { sink } = this.app;
      const first = sink.firstSequence();
      if (first > 0 && after < first - 1) {
        throw new RpcError("resync_required", "Events were pruned; take a new snapshot.");
      }
      conn.cursor = after;
      // Replay synchronously: no event can be committed between the read and setting the cursor.
      for (;;) {
        const batch = sink.eventsAfter(conn.cursor);
        if (batch.length === 0) break;
        for (const envelope of batch) {
          conn.cursor = envelope.sequence;
          this.send(conn, { type: "push", kind: "event", envelope });
        }
      }
      return { sequence: conn.cursor };
    },
    "accounts.detect": () => this.app.accounts.detect(),
    "accounts.add": (params) =>
      this.app.accounts.add(id.parse(params.accountId), ProviderKind.parse(params.provider), String(params.label ?? "")),
    "accounts.refresh": (params) => this.app.accounts.refresh(id.parse(params.accountId)),
    "accounts.remove": async (params) => ({
      removed: await this.app.accounts.remove(id.parse(params.accountId)),
    }),
    "accounts.models": (params) => this.app.accounts.models(id.parse(params.accountId)),
    "accounts.login.start": (params) => this.app.accounts.startLogin(id.parse(params.accountId)),
    "accounts.login.input": (params) =>
      this.app.accounts.loginInput(id.parse(params.loginId), z.string().max(2000).parse(params.text)),
    "accounts.login.cancel": (params) => this.app.accounts.cancelLogin(id.parse(params.loginId)),
    "store.list": (params) => this.app.store.listStore(id.parse(params.viewId)),
    "store.set": async (params) => {
      const viewId = id.parse(params.viewId);
      const key = z.string().min(1).max(200).parse(params.key);
      const value = params.value ?? null;
      if (JSON.stringify(value).length > 1_000_000) throw new RpcError("too_large", "Valeur trop grande.");
      const { store, orchestrator } = this.app;
      if (!store.getView(viewId)) throw new RpcError("not_found", "Vue introuvable.");
      const at = new Date().toISOString();
      await orchestrator.write(`view:${viewId}`, () => ({
        writes: () =>
          value === null ? store.deleteStoreValue(viewId, key) : store.writeStoreValue(viewId, key, value, at),
        events: [{ type: "view.store.changed", viewId, key }],
      }));
      return { key, value, updatedAt: at };
    },
  };
}

function readJson(req: IncomingMessage): Promise<unknown> {
  return new Promise((resolvePromise, reject) => {
    const chunks: Buffer[] = [];
    let size = 0;
    req.on("data", (chunk: Buffer) => {
      size += chunk.length;
      if (size > 8 * 1024 * 1024) {
        reject(new Error("Body too large"));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on("end", () => {
      try {
        const text = Buffer.concat(chunks).toString("utf8");
        resolvePromise(text ? JSON.parse(text) : undefined);
      } catch (error) {
        reject(error);
      }
    });
    req.on("error", reject);
  });
}
