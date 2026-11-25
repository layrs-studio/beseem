import type { RpcMethod, RpcMethods, ServerFrame, ServerPush } from "@beseem/contracts";

export class RpcCallError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

type Pending = { resolve: (v: unknown) => void; reject: (e: unknown) => void };

/**
 * JSON-RPC over WebSocket with automatic reconnection. `onOpen` runs on every
 * (re)connection so the caller can take a fresh snapshot and resubscribe.
 */
export class RpcClient {
  private socket: WebSocket | null = null;
  private nextId = 1;
  private readonly pending = new Map<number, Pending>();
  private readonly pushListeners = new Set<(push: ServerPush) => void>();
  private readonly statusListeners = new Set<(connected: boolean) => void>();
  private retryMs = 500;
  private closed = false;

  constructor(
    private readonly url: string,
    private readonly onOpen: () => void,
  ) {}

  connect(): void {
    if (this.closed) return;
    const socket = new WebSocket(this.url);
    this.socket = socket;
    socket.onopen = () => {
      this.retryMs = 500;
      this.statusListeners.forEach((l) => l(true));
      this.onOpen();
    };
    socket.onmessage = (message) => {
      const frame = JSON.parse(String(message.data)) as ServerFrame;
      if (frame.type === "response") {
        const entry = this.pending.get(frame.id);
        if (!entry) return;
        this.pending.delete(frame.id);
        if (frame.ok) entry.resolve(frame.result);
        else entry.reject(new RpcCallError(frame.error.code, frame.error.message));
      } else {
        const { type: _type, ...push } = frame;
        this.pushListeners.forEach((l) => l(push as ServerPush));
      }
    };
    socket.onclose = () => {
      this.statusListeners.forEach((l) => l(false));
      for (const entry of this.pending.values()) {
        entry.reject(new RpcCallError("disconnected", "Connection to the server lost."));
      }
      this.pending.clear();
      if (this.closed) return;
      setTimeout(() => this.connect(), this.retryMs);
      this.retryMs = Math.min(this.retryMs * 2, 8000);
    };
  }

  close(): void {
    this.closed = true;
    this.socket?.close();
  }

  onPush(listener: (push: ServerPush) => void): () => void {
    this.pushListeners.add(listener);
    return () => this.pushListeners.delete(listener);
  }

  onStatus(listener: (connected: boolean) => void): () => void {
    this.statusListeners.add(listener);
    return () => this.statusListeners.delete(listener);
  }

  call<M extends RpcMethod>(method: M, params: RpcMethods[M]["params"]): Promise<RpcMethods[M]["result"]> {
    const socket = this.socket;
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      return Promise.reject(new RpcCallError("disconnected", "No connection to the Beseem server."));
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
      socket.send(JSON.stringify({ id, method, params }));
    });
  }
}
