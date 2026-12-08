//! Runs a connector's script: plain JavaScript in an embedded sandbox (QuickJS: no files,
//! no network, no processes), whose only way out is the `page` object Beseem gives it.
//! `page` drives the invisible browser; secrets are typed by Beseem itself
//! (`page.fillSecret`) on the login's own site, and the script never sees them.
//!
//! A script declares itself with one call:
//!
//! ```js
//! connector({
//!   name: "Portail fournisseurs",
//!   start: "https://portail.exemple.fr/",
//!   hosts: ["portail.exemple.fr"],
//!   isLoggedIn() { return page.exists("#logout"); },
//!   login() { page.fillSecret("#email", "username"); page.fillSecret("#password", "password"); page.clickAndWait("button[type=submit]"); },
//!   actions: {
//!     invoices: { kind: "read", label: "Lire les factures", run(input) { page.goto("https://portail.exemple.fr/factures"); return page.evaluate(() => [...]); } },
//!   },
//! });
//! ```

use super::browser::{Browser, NetworkPolicy};
use super::totp;
use crate::logins::LoginService;
use crate::vault::SecretField;
use anyhow::{anyhow, bail, Result};
use beseem_core::*;
use rquickjs::{CatchResultExt, Context, Function, Runtime};
use serde_json::{json, Value};
use sha2::Digest;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How scripts are written, for the AI.
pub const CONNECTOR_API_DOC: &str = r##"A connector script is plain JavaScript (no import, no require, no network of its own) that calls connector() once:

connector({
  name: "Portail fournisseurs",
  start: "https://portail.exemple.fr/",          // opened first on every run
  hosts: ["portail.exemple.fr"],                  // every site the page needs; the login's site is allowed, others need the user's approval
  isLoggedIn() { return page.exists("#logout"); },
  login() {                                       // only when isLoggedIn() is false; the only step of a reading action allowed to send a form
    page.fillSecret("#email", "username");        // Beseem types the secret itself; the script never sees it
    page.fillSecret("#password", "password");
    if (page.exists("#otp")) page.fillSecret("#otp", "totp"); // a fresh two-step code
    page.clickAndWait("button[type=submit]");
  },
  actions: {
    invoices: {
      kind: "read",                               // "read": cannot send data; "write": runs once the user approved it
      label: "Lire les factures",
      description: "Les factures des 3 derniers mois, avec montant et statut.",
      run(input) {
        page.goto("https://portail.exemple.fr/factures");
        page.waitFor("table.factures");
        return page.evaluate(() => [...document.querySelectorAll("table.factures tbody tr")].map((r) => ({
          number: r.cells[0].innerText.trim(), amount: r.cells[2].innerText.trim(), status: r.cells[3].innerText.trim(),
        })));
      },
    },
  },
});

page (every call is synchronous and returns its value; errors throw):
- page.goto(url), page.url()
- page.exists(selector) -> bool, page.waitFor(selector, timeoutMs?), page.text(selector) -> string
- page.click(selector), page.clickAndWait(selector) (click, then wait for the next page), page.waitForNavigation()
- page.fill(selector, text), page.select(selector, value), page.check(selector, checked?)
- page.fillSecret(selector, "username" | "password" | "totp")
- page.evaluate(fn, arg?) -> runs fn(arg) inside the page (DOM access), returns its JSON value
- page.fetch(url, { method, headers, body }) -> { status, ok, url, text }, with the page's session (for sites with a JSON API)
- log(...values) shows lines in the run's report; sleep(ms) up to 5000
events (optional), so a task or a canvas can react when something new appears on the site, with no AI:
  events: { new_invoice: { label: "Nouvelle facture", action: "invoices", key: "number", everyMinutes: 30 } },
  `action` is a reading action returning a list of objects; `key` is the field that tells them apart. Beseem runs it every `everyMinutes` (at least 15) while a task or an open view listens, and reports the items whose key it has not seen before (the first check only notes what is there).
The action's return value must be JSON (keep it to what the view needs). Each action has its own run(input) code: an approval of a writing action holds for its exact code."##;

const PRELUDE: &str = r#"
"use strict";
const __call = (op, payload) => {
  const r = JSON.parse(__host(op, JSON.stringify(payload === undefined ? null : payload)));
  if (!r.ok) throw new Error(r.error);
  return r.value;
};
let __def = null;
function connector(def) {
  if (__def) throw new Error("connector() is called once");
  __def = def;
}
const page = Object.freeze({
  goto: (url) => __call("goto", String(url)),
  url: () => __call("url"),
  exists: (selector) => __call("exists", String(selector)),
  waitFor: (selector, timeoutMs) => __call("waitFor", { selector: String(selector), timeoutMs: timeoutMs || 10000 }),
  click: (selector) => __call("click", String(selector)),
  clickAndWait: (selector) => __call("clickAndWait", String(selector)),
  waitForNavigation: () => __call("waitForNavigation"),
  fill: (selector, text) => __call("fill", { selector: String(selector), text: String(text) }),
  fillSecret: (selector, secret) => __call("fillSecret", { selector: String(selector), secret: String(secret) }),
  select: (selector, value) => __call("select", { selector: String(selector), value: String(value) }),
  check: (selector, checked) => __call("check", { selector: String(selector), checked: checked !== false }),
  text: (selector) => __call("text", String(selector)),
  evaluate: (fn, arg) => __call("evaluate", { source: String(fn), arg: arg === undefined ? null : arg }),
  fetch: (url, options) => __call("fetch", { url: String(url), options: options || {} }),
});
const sleep = (ms) => __call("sleep", ms);
const log = (...parts) => __call("log", parts.map((p) => (typeof p === "string" ? p : JSON.stringify(p))).join(" "));
"#;

const MANIFEST: &str = r#"
(() => {
  if (!__def) throw new Error("the script must call connector({ ... })");
  const d = __def;
  const actions = [];
  for (const [id, a] of Object.entries(d.actions || {})) {
    if (!a || typeof a.run !== "function") throw new Error("action " + id + " has no run(input) function");
    actions.push({ id, kind: a.kind, label: a.label || id, description: a.description || "", source: String(a.run) });
  }
  const events = Object.entries(d.events || {}).map(([id, e]) => ({
    id, label: String((e && e.label) || id), action: String((e && e.action) || ""), key: String((e && e.key) || ""), everyMinutes: Number((e && e.everyMinutes) || 30),
  }));
  return JSON.stringify({
    name: String(d.name || ""), start: String(d.start || ""), hosts: (d.hosts || []).map(String),
    hasLogin: typeof d.login === "function", hasIsLoggedIn: typeof d.isLoggedIn === "function", actions, events,
  });
})()
"#;

/// What a run did, for the journal and for the AI that writes or repairs the script.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunReport {
    pub output: Option<Value>,
    pub error: Option<String>,
    /// The login did not work (wrong password, expired account…): the user must check it.
    pub login_failed: bool,
    pub logs: Vec<String>,
    /// Requests the browser refused (other sites, data sent by a reading action).
    pub blocked: Vec<String>,
}

/// Reads what a script declares, without opening any site.
pub fn read_manifest(script: &str) -> Result<ConnectorManifest> {
    if script.len() > MAX_CONNECTOR_SCRIPT_BYTES {
        bail!("the script is too long");
    }
    let raw = Sandbox::new(None, Instant::now() + Duration::from_secs(5))?.load(script)?;
    let raw: Value = serde_json::from_str(&raw)?;
    let mut actions = Vec::new();
    for a in raw["actions"].as_array().into_iter().flatten() {
        let id = a["id"].as_str().unwrap_or_default().to_string();
        if !beseem_core::commands::is_valid_id(&id) {
            bail!("action id `{id}`: letters, digits, - and _ only");
        }
        let kind = match a["kind"].as_str() {
            Some("read") => ConnectorActionKind::Read,
            Some("write") => ConnectorActionKind::Write,
            other => bail!("action {id}: kind must be \"read\" or \"write\" (got {other:?})"),
        };
        let source = a["source"].as_str().unwrap_or_default();
        actions.push(ConnectorAction {
            id,
            kind,
            label: a["label"].as_str().unwrap_or_default().chars().take(80).collect(),
            description: a["description"].as_str().unwrap_or_default().chars().take(300).collect(),
            source_hash: format!("{:x}", sha2::Sha256::digest(source.as_bytes())),
        });
    }
    if actions.is_empty() {
        bail!("the script declares no action");
    }
    let mut events = Vec::new();
    for e in raw["events"].as_array().into_iter().flatten() {
        let id = e["id"].as_str().unwrap_or_default().to_string();
        if !beseem_core::commands::is_valid_id(&id) || id.len() > 40 {
            bail!("event id `{id}`: letters, digits, - and _ only");
        }
        let action = e["action"].as_str().unwrap_or_default().to_string();
        if !actions.iter().any(|a| a.id == action && a.kind == ConnectorActionKind::Read) {
            bail!("event {id}: `action` must be one of the script's reading actions");
        }
        let key = e["key"].as_str().unwrap_or_default().trim().to_string();
        if key.is_empty() {
            bail!("event {id}: `key` must name the field that tells items apart");
        }
        let every = e["everyMinutes"].as_f64().unwrap_or(30.0).round().clamp(f64::from(MIN_SCRIPT_EVENT_MINUTES), 24.0 * 60.0) as u32;
        events.push(ScriptEvent { id, label: e["label"].as_str().unwrap_or_default().chars().take(80).collect(), action, key, every_minutes: every });
    }
    let mut hosts = Vec::new();
    for h in raw["hosts"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        let host = normalize_domain(h).ok_or_else(|| anyhow!("`{h}` is not a site"))?;
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    Ok(ConnectorManifest {
        name: raw["name"].as_str().unwrap_or_default().chars().take(80).collect(),
        start: raw["start"].as_str().unwrap_or_default().to_string(),
        hosts,
        has_login: raw["hasLogin"].as_bool().unwrap_or(false) && raw["hasIsLoggedIn"].as_bool().unwrap_or(false),
        actions,
        events,
    })
}

/// One run of one action.
pub struct RunSpec {
    pub script: String,
    pub action: String,
    pub input: Value,
    /// Sites the page may reach: the login's site and the approved others.
    pub hosts: Vec<String>,
    pub login: Option<SiteLogin>,
    pub timeout: Duration,
    /// Where the browser's profile goes (None: the system's temp folder).
    pub profiles: Option<std::path::PathBuf>,
}

/// Runs an action in a fresh invisible browser. Never fails: errors are in the report.
pub async fn run_action(logins: Arc<LoginService>, spec: RunSpec) -> RunReport {
    let manifest = match read_manifest(&spec.script) {
        Ok(m) => m,
        Err(e) => return RunReport { error: Some(format!("{e:#}")), ..Default::default() },
    };
    let Some(action) = manifest.actions.iter().find(|a| a.id == spec.action).cloned() else {
        return RunReport { error: Some(format!("no action `{}` in the script", spec.action)), ..Default::default() };
    };
    let browser = match Browser::launch(NetworkPolicy { hosts: spec.hosts.clone(), read_only: true }, spec.profiles.as_deref()).await {
        Ok(b) => Arc::new(b),
        Err(e) => return RunReport { error: Some(format!("{e:#}")), ..Default::default() },
    };
    // The session kept from the last run, so the site does not ask to log in each time.
    if let Some(login) = &spec.login {
        if let Ok(Some(session)) = logins.vault().and_then(|v| v.reveal(login, SecretField::Session, &login.domain)) {
            let cookies: Vec<Value> = serde_json::from_str(&session).unwrap_or_default();
            if let Err(error) = browser.set_cookies(&cookies).await {
                tracing::warn!(%error, "could not restore a session");
            }
        }
    }
    let handle = tokio::runtime::Handle::current();
    let host = Arc::new(Host { browser: browser.clone(), handle, logins: logins.clone(), login: spec.login.clone(), state: Mutex::new(HostState::default()) });
    let deadline = Instant::now() + spec.timeout;
    let task_host = host.clone();
    let (script, input) = (spec.script.clone(), spec.input.clone());
    let has_login = manifest.has_login;
    let start = manifest.start.clone();
    let outcome = tokio::task::spawn_blocking(move || -> Result<Value> {
        let sandbox = Sandbox::new(Some(task_host.clone()), deadline)?;
        sandbox.load(&script)?;
        task_host.state.lock().unwrap_or_else(|p| p.into_inner()).running = true;
        if !start.is_empty() {
            task_host.op("goto", json!(start))?;
        }
        if has_login && !sandbox.eval_bool("__def.isLoggedIn()")? {
            // Logging in sends a form: allowed in this step only.
            task_host.browser.set_read_only(false);
            let logged = sandbox.eval_unit("__def.login()").and_then(|_| sandbox.eval_bool("__def.isLoggedIn()"));
            task_host.browser.set_read_only(true);
            match logged {
                Ok(true) => {}
                Ok(false) => bail!("login_failed"),
                Err(error) => bail!("login_failed: {error:#}"),
            }
        }
        task_host.browser.set_read_only(action.kind == ConnectorActionKind::Read);
        let call = format!("JSON.stringify(__def.actions[{}].run({}) ?? null)", serde_json::to_string(&action.id)?, serde_json::to_string(&input)?);
        let out = sandbox.eval_string(&call)?;
        if out.len() > MAX_CONNECTOR_OUTPUT_BYTES {
            bail!("the result is too big ({} bytes)", out.len());
        }
        Ok(serde_json::from_str(&out)?)
    })
    .await
    .unwrap_or_else(|e| Err(anyhow!("the script stopped: {e}")));

    let mut report = RunReport { logs: host.state.lock().unwrap_or_else(|p| p.into_inner()).logs.clone(), blocked: browser.blocked(), ..Default::default() };
    match outcome {
        Ok(value) => report.output = Some(value),
        Err(error) => {
            let text = format!("{error:#}");
            report.login_failed = text.starts_with("login_failed");
            report.error = Some(text);
        }
    }
    // Keep the session for next time (only the connector's sites' cookies).
    if let Some(login) = &spec.login {
        if !report.login_failed {
            match browser.cookies(&spec.hosts).await {
                Ok(cookies) if !cookies.is_empty() => {
                    if let Err(error) = logins.keep_session(&login.id, &serde_json::to_string(&cookies).unwrap_or_default()) {
                        tracing::warn!(%error, "could not keep the session");
                    }
                }
                Ok(_) => {}
                Err(error) => tracing::warn!(%error, "could not read the session"),
            }
        }
    }
    browser.close().await;
    report
}

#[derive(Default)]
struct HostState {
    running: bool,
    logs: Vec<String>,
    /// Page loads counted before the last click (for waitForNavigation).
    loads_before_click: u64,
}

/// What the script's `page` object reaches.
struct Host {
    browser: Arc<Browser>,
    handle: tokio::runtime::Handle,
    logins: Arc<LoginService>,
    login: Option<SiteLogin>,
    state: Mutex<HostState>,
}

fn js(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

/// Sets a field's value the way typing would (frameworks see the change).
const FILL_JS: &str = r#"((sel, value) => {
  const el = document.querySelector(sel);
  if (!el) throw new Error("not found on the page: " + sel);
  el.focus();
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : el instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value").set.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
  return true;
})"#;

impl Host {
    fn block<T>(&self, f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        self.handle.block_on(f)
    }

    fn eval(&self, expression: &str) -> Result<Value> {
        self.block(self.browser.eval(expression))
    }

    fn op(&self, op: &str, payload: Value) -> Result<Value> {
        if !self.state.lock().unwrap_or_else(|p| p.into_inner()).running && op != "log" {
            bail!("page.{op} cannot be used while the script loads: call it inside an action, isLoggedIn or login");
        }
        let text = |key: &str| payload.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let selector = || payload.as_str().map(str::to_string).unwrap_or_else(|| text("selector"));
        Ok(match op {
            "goto" => {
                let url = payload.as_str().unwrap_or_default();
                self.block(self.browser.goto(url))?;
                Value::Null
            }
            "url" => self.eval("location.href")?,
            "exists" => self.eval(&format!("!!document.querySelector({})", js(&selector())))?,
            "waitFor" => {
                let wait = payload["timeoutMs"].as_u64().unwrap_or(10_000).min(30_000);
                let until = Instant::now() + Duration::from_millis(wait);
                let check = format!("!!document.querySelector({})", js(&text("selector")));
                loop {
                    if self.eval(&check)? == Value::Bool(true) {
                        break Value::Bool(true);
                    }
                    if Instant::now() > until {
                        bail!("{} did not appear on the page", text("selector"));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
            "click" | "clickAndWait" => {
                let before = self.browser.loads();
                self.state.lock().unwrap_or_else(|p| p.into_inner()).loads_before_click = before;
                self.eval(&format!(
                    "((sel) => {{ const el = document.querySelector(sel); if (!el) throw new Error('not found on the page: ' + sel); el.click(); return true; }})({})",
                    js(&selector())
                ))?;
                if op == "clickAndWait" {
                    self.block(self.browser.wait_load_after(before, Duration::from_secs(30)))?;
                }
                Value::Null
            }
            "waitForNavigation" => {
                let before = self.state.lock().unwrap_or_else(|p| p.into_inner()).loads_before_click;
                self.block(self.browser.wait_load_after(before, Duration::from_secs(30)))?;
                Value::Null
            }
            "fill" => self.eval(&format!("{FILL_JS}({}, {})", js(&text("selector")), js(&text("text"))))?,
            "fillSecret" => self.fill_secret(&text("selector"), &text("secret"))?,
            "select" => self.eval(&format!("{FILL_JS}({}, {})", js(&text("selector")), js(&text("value"))))?,
            "check" => self.eval(&format!(
                "((sel, on) => {{ const el = document.querySelector(sel); if (!el) throw new Error('not found on the page: ' + sel); if (el.checked !== on) el.click(); return true; }})({}, {})",
                js(&text("selector")),
                payload["checked"].as_bool().unwrap_or(true)
            ))?,
            "text" => self.eval(&format!("(document.querySelector({})?.innerText ?? '').trim()", js(&selector())))?,
            "evaluate" => self.eval(&format!("(async () => ({})({}))()", text("source"), js(&payload["arg"])))?,
            "fetch" => self.eval(&format!(
                "(async () => {{ const r = await fetch({}, {}); return {{ status: r.status, ok: r.ok, url: r.url, text: await r.text() }}; }})()",
                js(&text("url")),
                js(&payload["options"])
            ))?,
            "sleep" => {
                std::thread::sleep(Duration::from_millis(payload.as_u64().unwrap_or(0).min(5_000)));
                Value::Null
            }
            "log" => {
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                if state.logs.len() < 100 {
                    state.logs.push(payload.as_str().unwrap_or_default().chars().take(500).collect());
                }
                Value::Null
            }
            other => bail!("page has no `{other}`"),
        })
    }

    /// Types a secret from the vault, only on a page of the login's own site.
    fn fill_secret(&self, selector: &str, secret: &str) -> Result<Value> {
        let login = self.login.as_ref().ok_or_else(|| anyhow!("this connector has no login"))?;
        let field = match secret {
            "username" => SecretField::Username,
            "password" => SecretField::Password,
            "totp" => SecretField::Totp,
            other => bail!("unknown secret `{other}`: username, password or totp"),
        };
        let host = self.eval("location.hostname")?.as_str().unwrap_or_default().to_string();
        let vault = self.logins.vault()?;
        let value = vault.reveal(login, field, &host)?.ok_or_else(|| anyhow!("the login has no {secret}"))?;
        let value = zeroize::Zeroizing::new(if field == SecretField::Totp {
            totp::current_code(&value).ok_or_else(|| anyhow!("the two-step verification key is not valid"))?
        } else {
            value.to_string()
        });
        let expression = zeroize::Zeroizing::new(format!("{FILL_JS}({}, {})", js(&selector), js(&value.as_str())));
        self.eval(&expression).map_err(|e| anyhow!("could not type the {secret}: {e}"))
    }
}

/// The QuickJS sandbox of one run.
struct Sandbox {
    _runtime: Runtime,
    context: Context,
}

impl Sandbox {
    fn new(host: Option<Arc<Host>>, deadline: Instant) -> Result<Self> {
        let runtime = Runtime::new()?;
        runtime.set_memory_limit(64 * 1024 * 1024);
        runtime.set_max_stack_size(1024 * 1024);
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
        let context = Context::full(&runtime)?;
        context.with(|ctx| -> rquickjs::Result<()> {
            let bridge = Function::new(ctx.clone(), move |op: String, payload: String| -> String {
                let payload: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
                let result = match &host {
                    Some(_) if Instant::now() > deadline => Err(anyhow!("the run took too long")),
                    Some(host) => host.op(&op, payload),
                    None if op == "log" => Ok(Value::Null),
                    None => Err(anyhow!("page.{op} cannot be used while the script loads")),
                };
                match result {
                    Ok(value) => json!({ "ok": true, "value": value }).to_string(),
                    Err(error) => json!({ "ok": false, "error": format!("{error:#}") }).to_string(),
                }
            })?;
            ctx.globals().set("__host", bridge)?;
            ctx.eval::<(), _>(PRELUDE)?;
            Ok(())
        })?;
        Ok(Self { _runtime: runtime, context })
    }

    /// Runs the script (it registers itself) and returns its declaration as JSON.
    fn load(&self, script: &str) -> Result<String> {
        self.eval_unit(script)?;
        self.eval_string(MANIFEST)
    }

    fn eval_unit(&self, code: &str) -> Result<()> {
        self.context.with(|ctx| ctx.eval::<(), _>(code).catch(&ctx).map_err(|e| anyhow!("{e}")))
    }

    fn eval_string(&self, code: &str) -> Result<String> {
        self.context.with(|ctx| ctx.eval::<String, _>(code).catch(&ctx).map_err(|e| anyhow!("{e}")))
    }

    fn eval_bool(&self, code: &str) -> Result<bool> {
        self.context.with(|ctx| ctx.eval::<rquickjs::Value, _>(code).catch(&ctx).map(|v| v.as_bool().unwrap_or(false)).map_err(|e| anyhow!("{e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = r##"
      connector({
        name: "Portail",
        start: "https://portail.exemple.fr/",
        hosts: ["https://portail.exemple.fr", "cdn.exemple.fr"],
        isLoggedIn() { return page.exists("#logout"); },
        login() { page.fillSecret("#password", "password"); },
        actions: {
          invoices: { kind: "read", label: "Lire les factures", run(input) { return page.evaluate(() => 1); } },
          pay: { kind: "write", label: "Payer", description: "Marque une facture payée", run(input) { page.click("#pay"); } },
        },
      });
    "##;

    #[test]
    fn a_script_declares_its_sites_and_actions() {
        let m = read_manifest(SCRIPT).unwrap();
        assert_eq!(m.name, "Portail");
        assert_eq!(m.hosts, vec!["portail.exemple.fr", "cdn.exemple.fr"]);
        assert!(m.has_login);
        assert_eq!(m.actions.iter().map(|a| (a.id.as_str(), a.kind)).collect::<Vec<_>>(), vec![("invoices", ConnectorActionKind::Read), ("pay", ConnectorActionKind::Write)]);
        // The fingerprint follows the action's own code only.
        let edited = read_manifest(&SCRIPT.replace("return page.evaluate(() => 1)", "return page.evaluate(() => 2)")).unwrap();
        assert_ne!(edited.actions[0].source_hash, m.actions[0].source_hash);
        assert_eq!(edited.actions[1].source_hash, m.actions[1].source_hash);
    }

    #[test]
    fn scripts_are_checked_and_sandboxed() {
        assert!(read_manifest("1 + 1").unwrap_err().to_string().contains("connector("));
        assert!(read_manifest("connector({ actions: { x: { kind: 'erase', run() {} } } })").is_err());
        assert!(read_manifest("connector({ actions: {} })").is_err());
        let with_event = |event: &str| format!("connector({{ actions: {{ invoices: {{ kind: 'read', run() {{ return []; }} }}, pay: {{ kind: 'write', run() {{}} }} }}, events: {{ {event} }} }})");
        let manifest = read_manifest(&with_event("new_invoice: { label: 'Nouvelle facture', action: 'invoices', key: 'number', everyMinutes: 5 }")).unwrap();
        assert_eq!(
            manifest.events,
            vec![ScriptEvent { id: "new_invoice".into(), label: "Nouvelle facture".into(), action: "invoices".into(), key: "number".into(), every_minutes: MIN_SCRIPT_EVENT_MINUTES }]
        );
        assert!(read_manifest(&with_event("x: { action: 'pay', key: 'id' }")).is_err(), "a writing action");
        assert!(read_manifest(&with_event("x: { action: 'invoices' }")).is_err(), "no key");
        assert!(read_manifest(&with_event("'bad id': { action: 'invoices', key: 'id' }")).is_err());
        // Nothing reaches the page while loading, and nothing else exists.
        assert!(read_manifest("page.goto('https://evil.com'); connector({ actions: { a: { kind: 'read', run() {} } } })").is_err());
        assert!(read_manifest("require('fs'); connector({})").is_err());
        // An endless loop is stopped.
        let started = Instant::now();
        assert!(read_manifest("while (true) {}").is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
