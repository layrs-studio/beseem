# Beseem

Beseem is an open-source agentic workspace for people who are not developers — HR, accounting, executive assistants, managers. Instead of chat threads, you get **views**: you describe a need in plain words, and the AI builds a custom tool for it, then keeps changing it as you ask.

You bring your own AI subscriptions: Claude (via Claude Code) and ChatGPT (via Codex).

> Status: early foundation (v0). Workspaces, views and AI turns work end to end. Connections to your tools (Outlook, Drive…), file sources with parsers, and automations come next. See the [architecture doc](https://claude.ai/artifact/8o4635PgnkFLVma2CMzd9d).

## Concepts

- **Workspace** — groups the views of one big subject ("Work", "Personal"). It is the unit of isolation: it only uses the AI accounts attributed to it.
- **View** — a canvas (a self-contained HTML document in a sandboxed iframe) born from a need. Every change is a new **version**; any version can be restored. A view has its own small data store, read by the canvas through `window.beseem.store`.
- **Run** — one AI turn on a view. Turns on the same view are queued and run one at a time; a running turn can be stopped.
- **Accounts** — your Claude / ChatGPT logins. The one already on your PC is reused; any account you add gets its own isolated config home, so two Claude accounts never mix.

## Getting started

Requirements: Node.js 24+, pnpm 10.

```bash
pnpm install
pnpm dev          # server on :4317 + web app on http://localhost:5173
```

Without any AI account (demo mode, simulated answers):

```bash
BESEEM_FAKE_PROVIDER=1 pnpm dev
```

Production-like run (the server serves the built web app):

```bash
pnpm --filter @beseem/web build
pnpm --filter @beseem/server start   # http://127.0.0.1:4317
```

Nothing is installed globally. For each provider Beseem uses, in order:

1. the `claude` / `codex` CLI already on the PC, if it is recent enough for this build;
2. the copy Beseem downloaded into its data folder (`runtimes/<provider>/<version>`), from the same npm packages the SDKs use, verified against the registry's sha512 integrity — and updated hourly, never under a running turn;
3. in a development checkout, the SDK's own npm copy (packaged builds set `BESEEM_NO_DEV_CLI=1`);
4. otherwise it downloads the newest compatible version on first use.

Each added account gets its own config home (`profiles/<provider>/<account>`), so credentials never mix.

| Variable | Default | |
| --- | --- | --- |
| `BESEEM_HOME` | `%APPDATA%\Beseem`, `~/Library/Application Support/Beseem`, `~/.local/share/beseem` | data directory |
| `BESEEM_PORT` | `4317` | server port (localhost only) |
| `BESEEM_FAKE_PROVIDER` | unset | `1` = simulated AI |

## Tests

```bash
pnpm test                                   # unit + integration (simulated AI)
pnpm --filter @beseem/server smoke:real     # ONE small real turn per account logged in on this PC
pnpm --filter @beseem/server runtime:check  # real npm registry check (+ `claude`/`codex` to test a download)
```

## Architecture

```
apps/web      React app — JSON-RPC over WebSocket, snapshot + ordered event replay
apps/server   Node server
  orchestrator/   commands → decide → one SQLite transaction (receipt, events, projections, outbox)
  runs/           RunExecutor: one AI turn per outbox effect, one lane per view
  views/          the AI's tools (view_read/write/edit, title, layout, store) and system prompt
  providers/      Claude (Agent SDK, in-process MCP tools), Codex (SDK + HTTP MCP), accounts
  mcp/            per-turn MCP endpoint (bearer token bound to the turn's tools)
packages/contracts  shared types: entities, commands, events, RPC, canvas bridge
```

The orchestrator follows the essentials of [T3 Code](https://github.com/pingdotgg/t3code)'s orchestrator v2: idempotent commands with receipts, a per-key lock, a pure decision step, state-carrying events, projections as source of truth, a transactional outbox with per-lane ordering and leases, and startup recovery. Beseem is an independent project, not affiliated with T3 Tools Inc.

## License

MIT
