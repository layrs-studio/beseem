# Beseem — status and roadmap

Where the project stands, what comes next, and the ideas kept for later. Work happens on the
`rust-rewrite` branch (`main` still holds the first TypeScript version).

## Resuming on another machine

1. Install Rust (stable; MSVC toolchain on Windows), Node.js 24+ and pnpm 10. Edge or Chrome must be installed for website connectors.
2. `pnpm install`, then `pnpm dev` (Rust server on :4317 and the web app; open the printed link). Without any AI account: `BESEEM_FAKE_PROVIDER=1 pnpm dev`.
3. Sign in to the AI CLIs you want to use (`claude` and/or `codex`); Beseem reuses the logins found on the machine, or adds accounts from the app.
4. Google connector: set `BESEEM_GOOGLE_CLIENT_ID` and `BESEEM_GOOGLE_CLIENT_SECRET` (see "Next" below to create them).
5. Checks: `cargo test --workspace`, `cargo clippy --workspace --all-targets`, `pnpm typecheck` (i18n keys and TypeScript).
6. Real-AI smoke tests (use your subscription): `cargo run -p beseem-server --example smoke_connector` (builds a connector, then repairs it after a site redesign), `smoke_steer`, `smoke_cache`.

Product rules that hold everywhere: code and identifiers in English; every user-facing text through the i18n catalogs (en + fr); no "AI look" (see `DESIGN.md`); secrets never reach the AI, prompts, events or tool results.

## Done

### Foundations
- Rust core (`crates/beseem-core`): entities, commands, events, pure `decide` step; TypeScript types generated with ts-rs (`pnpm gen:types`).
- Rust server (`crates/beseem-server`): SQLite event store and projections, outbox with worker lanes, WebSocket RPC, MCP endpoint (one bearer token per AI turn), single instance per data folder, per-launch session secret.
- Desktop app (Tauri 2, server in-process) and web app (React + Vite).
- Interface in English and French; the "Bureau" design and its rules (`DESIGN.md`).

### AI providers
- Claude Code driven through its CLI (`stream-json`), keeping Claude Code's system prompt and appending Beseem's; Codex through `codex app-server` (JSON-RPC).
- Provider CLIs downloaded and updated in the app; accounts with isolated config homes; model pickers list each subscription's models.
- Steering: a message sent while the AI works joins the running turn (Claude: stdin kept open with replayed messages; Codex: `turn/steer`). A message sent with another model waits for the end of the turn.
- Cache-friendly prompts: the system prompt is stable; each turn's context (view state, memory packet) goes in a `<beseem-turn>` block of the user message. Measured 91–98 % cache reads (Claude) and 92–97 % (Codex).
- Model tiers resolved per account: `@fast` (Haiku, Luna/mini) for tasks, `@balanced` (Sonnet; the current Sol, else Terra) for connector repairs.

### Views
- Workspaces, views built by the AI (canvas in a sandboxed iframe), versions and restore, conversation floating over the view.
- View tasks (background AI jobs, scheduled or called by the canvas) and actions shared between views (private by default, links approved by the user).
- Catalog: export/import (`.beseem.json`, format `beseem.view` v1) and six presets (`presets/`).

### Memory
- Per-workspace memory: profile facts, lexicon/entities, topics and links (SQLite FTS5); explicit ingestion (`memory_ingest`, one fast-model call), deterministic pre-links, suggested/rejected links, a pointer packet in prompts, Memory page.

### Connections and connectors
- Vault: XChaCha20-Poly1305, key in the OS keychain (Windows Credential Manager, macOS Keychain) with a file fallback.
- Website logins ("Connexions"): username, password, two-step key (TOTP), kept session. The AI asks with a card in the conversation (`login_request`); no duplicate requests, and a refusal is respected.
- Website connectors: a script written by the AI (`connector({ … })`), run without any AI in the machine's own Edge/Chrome, headless, in a QuickJS sandbox. Secrets typed by Beseem (`page.fillSecret`) on the login's site only; every request filtered (connector's sites only; reading actions cannot send data); downloads refused.
- Writing actions run once the user approved their exact code (an approval holds until that code changes); daily limits (500 reads, 50 writes per action); idempotency keys; journal; pause; versions, so features can be added later ("built for X and Y, now Z").
- Automatic repair: a failing call from a view or a task starts one repair turn in that view's conversation (balanced model). A failure after that waits for the user's "Repair" button; an unreachable site or a refused login never starts one.
- Browsers left running by a crash are closed at the next start.
- Google connector (built in): Drive (Docs, Sheets) and Calendar. Google's own consent page (OAuth for installed apps, loopback redirect, PKCE), refresh token in the vault, fixed actions filtered by what the user granted, same approvals/journal/limits. The AI asks with `service_request`. Only Google's non-restricted scopes by default (`drive.file`, `documents`, `spreadsheets`, `calendar.events`): Google's verification is free for them and its consent page shows no "unverified app" warning; Drive then reaches the files Beseem created and any Doc or Sheet by its link. Gmail and all of Drive (restricted scopes) come back with `BESEEM_GOOGLE_RESTRICTED=1`, for a client that passed Google's paid security assessment or the user's own client. Tested against a local fake of Google only.
- Mailbox connector (built in): any mailbox through IMAP and SMTP with an app password, Gmail included (search with Gmail's own syntax on Gmail, translated to IMAP criteria elsewhere; read; drafts in the mailbox's drafts folder; send). Servers known for Gmail, iCloud, Yahoo, Fastmail, Free, Orange, La Poste, GMX; typed by the user otherwise (Google Workspace: one click). Microsoft's consumer mailboxes refuse passwords: told plainly. The password is checked with the server, then kept in the vault; TLS always (plain text only to this machine, for tests). Tested against a local fake IMAP and SMTP server only.
- Codex turns run with the account's ChatGPT apps and plugins off, and without the MCP servers the user added to their own Codex config, so the AI cannot reach Gmail or Drive around Beseem's approvals.
- "Confirm every time": a per-action switch on writing actions (on by default for sending a mail). Each call waits for the user's answer on a card outside the canvas, showing what it will send; refused, or expired after 5 minutes or when the caller gives up. Two calls with the same idempotency key run once, even at the same time.
- Connector events, first part: a task can run when a connector reports something new (`mail.new` for a mailbox, `calendar.changed` and `drive.changed` for Google), checked every minute without any AI and only for connectors a task listens to. A filter without AI (`from:@fournisseur.fr facture`), one run per batch with the new items as its `events` input, each item reported once, 50 event runs per task per day; a run started by an event cannot write through a connector without the user's confirmation. Set by the AI (`task_define`) or in the view settings.
- Canvas subscription to connector events: `beseem.connectors.on(connectorId, event, fn)` while the view is open, no AI; the connector is checked every minute while a canvas listens (renewed by the canvas, forgotten three minutes after it closes).
- Verified with real AIs: Sonnet built a supplier-portal connector and its view in 30 s, then repaired it in 12 s after the site was redesigned, with no secret in the conversation.

## Next

1. **Test Google and a mailbox for real.** Mailbox: create a Google app password (2-Step Verification on, then myaccount.google.com/apppasswords) and connect a Gmail address; check search (Gmail syntax, accents), reading, a draft and a sent e-mail; same with an iCloud or Fastmail address. Google: create a Google Cloud project; enable the Drive, Docs, Sheets and Calendar APIs; OAuth consent screen in "Testing" mode with your address as a test user; an OAuth client of type *Desktop app*. Run Beseem with `BESEEM_GOOGLE_CLIENT_ID` / `BESEEM_GOOGLE_CLIENT_SECRET`, then a real-AI smoke test (a view that reads e-mails and adds an event).
2. **Connector events (hooks), what is left.** Mailbox and Google events for tasks are done (see Done); left: website connectors' events (the canvas subscription is done too). Besides reading and writing, a connector tells Beseem when something happens: a new e-mail, a changed event, a new invoice on a supplier's site.
   - *How it is detected:* no push from Google. A push needs Google's servers to call a public HTTPS address (a verified domain for Calendar); a server on `localhost` cannot be reached from the internet (it is the machine itself, behind the router's NAT). Tunnels (ngrok, Cloudflare Tunnel) are fragile and expose the local server; Gmail's Pub/Sub "pull" would need a topic in Beseem's shared Google Cloud project with per-user access to manage. Instead, Beseem asks "what changed since last time", every minute or two, with no AI: for a mailbox, IMAP's next UID (and IDLE while connected); Calendar sync tokens, Drive `changes.list`. An empty answer costs next to nothing, and the same marker catches up after the machine was off.
   - *Website connectors:* a script declares events (e.g. `new_invoice`) with a reading check; Beseem runs it on a schedule, compares with the last result by a key, and emits only what is new.
   - *Subscriptions, two levels:* (1) **tasks** subscribe: an event becomes a task trigger, like a schedule today, with a filter checked without AI (e.g. "new e-mail matching `from:@fournisseur.fr has:attachment`"); the task gets the event as input and runs in the background, even when its view is closed. A view can have several tasks, each subscribed to one or more events. (2) **The canvas** subscribes while the view is open, without any AI: `beseem.connectors.on("gmail.new_mail", …)` to update live.
   - *Safeguards:* a task started by an outside event has reduced rights by default (an e-mail can carry instructions: it reads, prepares and proposes; writes go through a confirmation card); limits per trigger and per day; duplicates ignored; a burst of events grouped into one batch.
   - The AI sets subscriptions up when the user says "tell me when…" or "for each new e-mail from…"; they show in the view settings like tasks, and the user can change them.
   - Runs only while Beseem is open (see "Later" for an always-on relay).
3. **Scheduled syncs into a shared sources layer.** Connectors refresh data on a schedule into workspace sources that views and tasks read, instead of each view calling the site; fingerprints (size, mtime, eTag…) to skip unchanged data; verify + extract + output validation per source.
4. **Check the repair message language with a real AI**: the repair prompt now asks for the conversation's language (an earlier run answered in English once).
5. **Release questions**:
   - Google's (free) verification for the non-restricted scopes, and a Beseem-owned OAuth client baked in at build time. Later, once revenue pays for it, Google's security assessment (CASA) to offer Gmail and all of Drive through Google's own page (`BESEEM_GOOGLE_RESTRICTED=1`).
   - Anthropic's approval for offering a claude.ai login in a third-party product, or an API-key fallback.

## Later

- Real push for connector events through a small cloud relay (Gmail watch with Pub/Sub, Calendar and Drive webhooks), so events arrive in seconds and while the machine is off; the subscriptions stay the same.
- More built-in connectors: Microsoft 365 (Outlook, OneDrive, Excel, Teams; Outlook.com mailboxes need Microsoft's OAuth for IMAP), then MCP servers as connectors.
- Sign-ins that need a person (captcha, push approval on a phone): a visible window only for the login step, then back to invisible runs. (Recording a whole path in a visible window is not wanted: the AI explores sites headless.)
- Memory: batching several items per ingestion call, embeddings, a background consolidation pass.
- Delegation between AI runs (`parentRunId` is already in the model).
- Files as sources (local folders, Drive) with the same fingerprint/verify/extract pipeline.
- Distribution: signed desktop builds, auto-update, the `layrs-studio` organization as home, the `beseem` org reserved.
