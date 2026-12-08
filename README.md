# Beseem

Beseem is an open-source agentic workspace for people who are not developers — HR, accounting, executive assistants, managers. Instead of chat threads, you get **views**: you describe a need in plain words, and the AI builds a custom tool for it, then keeps changing it as you ask.

You bring your own AI subscriptions: Claude (through Claude Code) and ChatGPT (through Codex).

> Status: early foundation (v0). Workspaces, views and AI turns work end to end. Connections to your tools (Outlook, Drive…), file sources with parsers, and automations come next. See the [architecture doc](https://claude.ai/artifact/8o4635PgnkFLVma2CMzd9d).

Design rules (identity, motion, and the ban on any "AI look" in the app, the views and AI-written text): [DESIGN.md](DESIGN.md).

## Concepts

- **Workspace** — groups the views of one big subject ("Work", "Personal"). The unit of isolation: it only uses the AI accounts attributed to it.
- **View** — a canvas (a self-contained HTML document in a sandboxed iframe) born from a need. Every change is a new **version**; any version can be restored. A view has its own small data store, read by the canvas through `window.beseem.store`.
- **Run** — one AI turn on a view. Turns of a view run one at a time; a running turn can be stopped. A message sent while the AI works joins the running turn (steering: Claude Code reads it at its next step, Codex through its app server's `turn/steer`), as long as it asks for the same model; otherwise it waits for its own turn.
- **Tasks** — small AI jobs a view declares (summarize an item, sort entries, a morning digest). They run in the background, outside the view's conversation, on demand from the canvas (`beseem.tasks.run`) or on a schedule, with a fast and economical model unless the user picks another one in the view settings. The AI and the user can both edit them.
- **Shared actions** — a view is private by default; it can expose actions (read some of its data, or run one of its tasks) to the other views of its workspace. A view must declare what it uses, and actions that run a task need the user's permission (view settings, Links tab).
- **Memory** — each workspace remembers how the person works (profile facts, always given to the AI), who and what they deal with (lexicon: names, acronyms, email addresses), and past subjects (topics with a living summary, and entries), all joined by typed links. Nothing is ingested in bulk: views, tasks or the user hand over what matters (`memory_ingest`); a fast model summarizes and files each item in one call, after everything that can be linked without AI (same thread, known names) is linked. Before each AI turn, a local search (lexicon, full-text, graph neighbours) gives the AI a small packet of pointers; it opens more with capped tools. The Memory page shows and corrects everything; uncertain links wait for the user, and refused ones are never proposed again.
- **Catalog** — ready-made views shipped with Beseem (`presets/*.json`, with example data), and the place to import a view file. Any view exports to a `.beseem.json` file (format `beseem.view`, version 1): its canvas, tasks and shared actions, with or without its data. Models chosen on another machine fall back to the fast model on import. Presets are generated with `cargo run -p beseem-server --example make_preset` and reviewed by hand.
- **Connections** — logins to websites (portals, intranets, suppliers' sites), for the website connectors to come. The secrets (username, password, two-step verification key, later sessions) are encrypted in their own vault file (`vault.sqlite`), with a key kept by the operating system (Windows Credential Manager, macOS Keychain; a user-only key file elsewhere). They never appear in events, records, prompts or tool results, and Beseem only reveals one to log in to its own site. The AI sees a login's name, site and status; when a view needs a site it calls `login_request`, and Beseem shows its own card in the conversation.
- **Website connectors** — for sites without an API or MCP server, the AI writes a script (plain JavaScript, `connector({ start, hosts, isLoggedIn, login, actions })`) that Beseem runs in the PC's own Edge or Chrome, invisible, without any AI call. The script runs in an embedded QuickJS sandbox whose only way out is `page` (goto, click, fill, evaluate, fetch…); `page.fillSecret` types the login's username, password or a fresh two-step code on the login's own site, and the script never sees them. Every request goes through Beseem: only the connector's sites, and reading actions cannot send data (only their login step can). Writing actions run once the user approved their exact code, then by themselves; a change of their code asks again, a change of reading code does not. Daily limits, an idempotency key for writes, a journal of every run, and a pause switch. The AI explores a site with `connector_try`, saves with `connector_save`, adds features later as new versions; canvases call `beseem.connectors.call(id, action, input)`. When a site changes and a call from a view (or one of its tasks) fails, Beseem starts one repair turn in that view's conversation, on the provider's balanced model (Sonnet; the current Sol for ChatGPT): the AI finds what changed, saves a fixed version (a changed writing action needs approval again) and says so in a sentence. A failure after that repair waits for the user's **Repair** button; a site that does not answer, or a refused login, never starts one. Browsers left running by a crash are closed at the next start (their profiles live in `<data>/browsers`).
- **Mailbox** — a built-in connector for e-mails, any mailbox (Gmail included): the user types the address and an **app password** in Beseem's card; Beseem checks it with the server (IMAP over TLS), keeps it in the vault, and every action is a fixed call (search, read, draft in the mailbox's drafts folder, send through SMTP). Gmail mailboxes get Gmail's own search syntax; others get it translated to IMAP criteria. Why not Google's Gmail API: its scopes are "restricted", and an app asking for them must pass Google's paid yearly security assessment (CASA).
- **Outlook** — Outlook.com, Hotmail and Microsoft 365 mailboxes refuse passwords over IMAP and SMTP: the mailbox connector signs in with Microsoft instead (OAuth for installed apps: public client, PKCE, answer to `http://localhost:<port>/oauth/microsoft`), then IMAP and SMTP with the token (XOAUTH2). Same actions, events and sources as any mailbox; the refresh token stays in the vault and is replaced when Microsoft renews it. Needs `BESEEM_MICROSOFT_CLIENT_ID` at run or build time.
- **Google** — a built-in connector for Drive (Docs, Sheets) and Calendar: the user signs in on Google's own page (OAuth for installed apps, loopback redirect to Beseem's local server, PKCE); the refresh token stays in the vault, and every action is a fixed API call (search/read files, read any Doc or Sheet by its link, create/append documents, read/append/update/create spreadsheets, read/add events). By default Beseem asks only Google's non-restricted scopes (free verification, no "unverified app" warning); `BESEEM_GOOGLE_RESTRICTED=1` adds Gmail and all of Drive, for a client that passed Google's security assessment or the user's own client. Same rules as website connectors: reads run right away, each kind of write once approved, journal, daily limits, pause. The AI asks for it with a card in the conversation (`service_request`) and never sees a token. Needs `BESEEM_GOOGLE_CLIENT_ID` (and `BESEEM_GOOGLE_CLIENT_SECRET`) at run or build time: a Google Cloud OAuth client of type *Desktop app*.
- **Accounts** — your Claude / ChatGPT logins. The login already on your PC is reused; each account you add gets its own isolated config home, so two Claude accounts never mix.

Status, next steps and ideas for later: [ROADMAP.md](ROADMAP.md).

## Getting started

Requirements: Rust (stable, MSVC toolchain on Windows), Node.js 24+ and pnpm 10 (web app only).

```bash
pnpm install
pnpm dev                                  # Rust server (:4317) + web app; opens with the printed link
BESEEM_FAKE_PROVIDER=1 pnpm dev           # without any AI account (simulated answers)
cargo run -p beseem-desktop               # desktop app (build the web app first: pnpm --filter @beseem/web build)
```

| Variable | Default | |
| --- | --- | --- |
| `BESEEM_HOME` | `%APPDATA%\Beseem`, `~/Library/Application Support/Beseem`, `~/.local/share/beseem` | data folder |
| `BESEEM_PORT` | `4317` | headless server port (localhost only; the desktop app picks a free port) |
| `BESEEM_FAKE_PROVIDER` | unset | `1` = simulated AI |
| `BESEEM_TOKEN` | random per launch | session secret required by the socket (set by `pnpm dev`) |
| `BESEEM_GOOGLE_CLIENT_ID`, `BESEEM_GOOGLE_CLIENT_SECRET` | unset | Google OAuth client (Desktop app); without it the Google connector is not offered |
| `BESEEM_MICROSOFT_CLIENT_ID` | unset | Microsoft Entra app (public client, redirect `http://localhost/oauth/microsoft`); without it Outlook is not offered |
| `BESEEM_GOOGLE_RESTRICTED` | unset | `1` = also ask Google's restricted scopes (Gmail, all of Drive): only for a client that passed Google's security assessment, or your own client |

Security model: the server listens on localhost only, and the socket requires a per-launch session secret (other users and programs on the PC can reach localhost too). The desktop window receives it directly; the headless server prints a link carrying it. Each AI turn gets its own MCP token. One Beseem runs per data folder.

### How Beseem runs Claude Code and Codex

Beseem drives the providers' own CLIs, with the user's own login — no SDK, no API key:

- **Claude Code**: `claude -p --input-format stream-json --output-format stream-json`, keeping Claude Code's system prompt and appending Beseem's (as T3 Code does), built-in tools disabled, only Beseem's MCP tools allowed.
- **Codex**: `codex app-server` (JSON-RPC over stdio, the protocol of Codex's IDE extension), one per turn: thread start or resume, `turn/start`, `turn/steer` for messages sent meanwhile. Read-only sandbox, approvals off, the account's ChatGPT apps and plugins off (they would reach Gmail, Drive… around Beseem's approvals), Beseem's MCP tools pre-approved.
- Beseem's tools reach the agent through a local MCP endpoint (`/mcp`), with a bearer token bound to one turn and revoked when it ends.

Nothing is installed globally. For each provider Beseem uses the CLI already on the PC if it is recent enough, otherwise the copy it downloaded into `runtimes/<provider>/<version>` — from the npm packages the providers publish, verified against the registry's sha512 integrity, and updated hourly (new turns pick up the new version).

## Languages

The interface is available in English and French; it follows the browser's language and can be changed in the settings. The server never writes sentences for users: it sends message keys with parameters (`{ key: "run.setup_failed", params: { provider: "Claude" } }`), translated by the web app.

To add a language, copy `apps/web/src/i18n/en.ts` to a new catalog and register it in `apps/web/src/i18n/index.ts`; the compiler refuses a catalog with missing or extra keys, and `pnpm typecheck` checks that every key the server sends exists.

## Tests

```bash
cargo test --workspace                                       # simulated AI
cargo run -p beseem-server --example smoke_real -- claude    # ONE small real turn with your logged-in account
cargo run -p beseem-server --example smoke_memory             # three emails filed by the memory with your Claude account
pnpm gen:types                                               # regenerate TypeScript types from Rust
```

## Architecture

```
crates/beseem-core     entities, commands, events, RPC payloads, pure decision step
                       (TypeScript types generated with ts-rs → packages/contracts)
crates/beseem-server   SQLite (rusqlite), orchestrator, outbox worker, run executor,
                       Claude/Codex adapters, runtime downloads, MCP endpoint,
                       JSON-RPC WebSocket (axum)
apps/web               React + Vite UI
apps/desktop           Tauri 2 shell: starts the server in-process, opens a native window
```

The orchestrator follows the essentials of [T3 Code](https://github.com/pingdotgg/t3code)'s orchestrator v2: idempotent commands with receipts, a pure decision step, state-carrying events, projections as source of truth, one transaction per change (receipt, events, projections, outbox), a transactional outbox with one lane per view, and startup recovery. Beseem is an independent project, not affiliated with T3 Tools Inc.

## License

MIT
