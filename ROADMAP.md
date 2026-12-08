# Beseem — status and roadmap

Where the project stands, what comes next, and the ideas kept for later. Work happens on the
`rust-rewrite` branch (`main` still holds the first TypeScript version).

## Resuming on another machine

1. Install Rust (stable; MSVC toolchain on Windows), Node.js 24+ and pnpm 10. Edge or Chrome must be installed for website connectors.
2. `pnpm install`, then `pnpm dev` (Rust server on :4317 and the web app; open the printed link). Without any AI account: `BESEEM_FAKE_PROVIDER=1 pnpm dev`.
3. Sign in to the AI CLIs you want to use (`claude` and/or `codex`); Beseem reuses the logins found on the machine, or adds accounts from the app.
4. Google connector: set `BESEEM_GOOGLE_CLIENT_ID` and `BESEEM_GOOGLE_CLIENT_SECRET` (see "Next" below to create them). Outlook: set `BESEEM_MICROSOFT_CLIENT_ID` (same).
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
- Mailbox connector (built in): any mailbox through IMAP and SMTP with an app password, Gmail included (search with Gmail's own syntax on Gmail, translated to IMAP criteria elsewhere; read; drafts in the mailbox's drafts folder; send). Servers known for Gmail, iCloud, Yahoo, Fastmail, Free, Orange, La Poste, GMX; typed by the user otherwise (Google Workspace: one click). Microsoft's consumer mailboxes refuse passwords: told plainly. The app password the user copies on the provider's page is picked up from the clipboard, in the app's own process (nothing to paste; what was copied before is ignored, a refused one never retried). The password is checked with the server, then kept in the vault; TLS always (plain text only to this machine, for tests). Tested against a local fake IMAP and SMTP server, and against a real Gmail mailbox on 2026-12-08 (`tests/mail_live.rs`, ignored by default: app password, search with Gmail's syntax and accents, read, draft, send, a source).
- Outlook (Outlook.com, Hotmail, Microsoft 365): the mailbox connector signed in with Microsoft (public client, PKCE, loopback answer), then IMAP and SMTP with XOAUTH2; the refresh token is replaced in the vault when Microsoft renews it. Tested against a local fake of Microsoft's token endpoint and of IMAP/SMTP only.
- Codex turns run with the account's ChatGPT apps and plugins off, and without the MCP servers the user added to their own Codex config, so the AI cannot reach Gmail or Drive around Beseem's approvals.
- "Confirm every time": a per-action switch on writing actions (on by default for sending a mail). Each call waits for the user's answer on a card outside the canvas, showing what it will send; refused, or expired after 5 minutes or when the caller gives up. Two calls with the same idempotency key run once, even at the same time.
- Connector events, first part: a task can run when a connector reports something new (`mail.new` for a mailbox, `calendar.changed` and `drive.changed` for Google), checked every minute without any AI and only for connectors a task listens to. A filter without AI (`from:@fournisseur.fr facture`), one run per batch with the new items as its `events` input, each item reported once, 50 event runs per task per day; a run started by an event cannot write through a connector without the user's confirmation. Set by the AI (`task_define`) or in the view settings.
- Canvas subscription to connector events: `beseem.connectors.on(connectorId, event, fn)` while the view is open, no AI; the connector is checked every minute while a canvas listens (renewed by the canvas, forgotten three minutes after it closes).
- Website connectors' events: a script declares `events: { new_invoice: { action, key, everyMinutes } }`; Beseem runs that reading action on its interval (at least 15 minutes) while a task or an open view listens, and reports items whose key was not in the last result.
- Workspace sources: a connector's reading action refreshed on a schedule (every 15 minutes at least) into data the workspace's views (`beseem.sources.get`, `beseem.sources.onChange`) and tasks (`source_read`) read, instead of each calling the site. Each refresh: verify the shape (list or object), extract the fields wanted, validate (a key on every item, 5,000 items, 2 MB); a sha256 fingerprint skips unchanged data; a failed refresh keeps the data before it. Set by the AI (`source_define`), at most 50 per workspace; listed on the Connections page with their status, last change and check, "Refresh" and "Remove".
- Catalog view "Messages prioritaires" (`presets/priority-inbox.json`): a task on the fast model, every 30 minutes and on "Actualiser", sorts new e-mails and messages from every mailbox (Gmail, Outlook…) and messaging connector into urgent / important / normal / low with a reason and a next step, decides which ones are handled (the user answered: `in:sent`, now also on non-Gmail mailboxes; marked in the view; nothing to do), keeps one record per message in the view's store so nothing is sorted twice, and hands the important ones to the workspace's memory. Tasks may now write store keys under their result's key, and `store_list` takes a key, a prefix and `keys_only`.
- Verified with real AIs: Sonnet built a supplier-portal connector and its view in 30 s, then repaired it in 12 s after the site was redesigned, with no secret in the conversation.

## Next

1. **Test Google and a mailbox for real.** Mailbox: Gmail passed (`tests/mail_live.rs`); run the same test with an iCloud or Fastmail address. Google: create a Google Cloud project; enable the Drive, Docs, Sheets and Calendar APIs; OAuth consent screen in "Testing" mode with your address as a test user; an OAuth client of type *Desktop app*. Run Beseem with `BESEEM_GOOGLE_CLIENT_ID` / `BESEEM_GOOGLE_CLIENT_SECRET`, then a real-AI smoke test (a view that reads e-mails and adds an event).
2. **Register Beseem with Microsoft and test Outlook for real.** entra.microsoft.com, App registrations, New registration: name Beseem; "Accounts in any organizational directory and personal Microsoft accounts"; redirect platform "Public client/native (mobile & desktop)" with `http://localhost/oauth/microsoft`. API permissions (delegated): `offline_access`, `openid`, `email`, `profile`, Office 365 Exchange Online `IMAP.AccessAsUser.All` and `SMTP.Send`. Copy the Application (client) ID into `BESEEM_MICROSOFT_CLIENT_ID`. Later, publisher verification (free, needs a Microsoft partner account and a domain). Work accounts: SMTP AUTH must be allowed for the mailbox.
3. **Try "Messages prioritaires" with a real AI** on a real mailbox: the fast model's priorities, its "answered" detection, the memory entries, and the cost of a run every 30 minutes.
4. **A Slack connector.** Slack's sign-in expects an https redirect address (to confirm against Slack's current rules), which a desktop app without a server does not have: options are a small relay page, a token the user creates in their own Slack app, or a website connector on app.slack.com.
5. **Check the repair message language with a real AI**: the repair prompt now asks for the conversation's language (an earlier run answered in English once).
6. **Release questions**:
   - Google's (free) verification for the non-restricted scopes, and a Beseem-owned OAuth client baked in at build time. Later, once revenue pays for it, Google's security assessment (CASA) to offer Gmail and all of Drive through Google's own page (`BESEEM_GOOGLE_RESTRICTED=1`).
   - Anthropic's approval for offering a claude.ai login in a third-party product, or an API-key fallback.

## Later

- Real push for connector events through a small cloud relay (Gmail watch with Pub/Sub, Calendar and Drive webhooks), so events arrive in seconds and while the machine is off; the subscriptions stay the same.
- More built-in connectors: Microsoft 365 beyond e-mail (Outlook calendar, OneDrive, Excel, Teams, through Microsoft Graph with the same sign-in), then MCP servers as connectors.
- Sign-ins that need a person (captcha, push approval on a phone): a visible window only for the login step, then back to invisible runs. (Recording a whole path in a visible window is not wanted: the AI explores sites headless.)
- Memory: batching several items per ingestion call, embeddings, a background consolidation pass.
- Delegation between AI runs (`parentRunId` is already in the model).
- Files as sources (local folders, Drive) with the same fingerprint/verify/extract pipeline.
- Distribution: signed desktop builds, auto-update, the `layrs-studio` organization as home, the `beseem` org reserved.
