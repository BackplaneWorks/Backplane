//! The hub's MCP list in use: read and written here (one writer, the list's lock), what each server last did (its check, its last use, its
//! last failure: `<home>/mcp/state.json`), the vault's values put in for the wrapper and the checks, and `info["mcp"]` for the pages.
use super::{gallery, gen, health::{self, Report, Resolved}, import, model::{List, Server}, oauth::{self, CallbackMode, OAuthConfig, OAuthManager, TokenError}};
use crate::{agents::Agents, hub::Hub, settings::vault};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, path::PathBuf, sync::{Arc, Mutex, OnceLock, Weak}};

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct St {
    #[serde(default)] pub report: Option<Report>,
    #[serde(default)] pub used_at: u64, #[serde(default)] pub used_tool: String, #[serde(default)] pub used_n: u64,
    #[serde(default)] pub err_at: u64, #[serde(default)] pub err: String, #[serde(default)] pub stderr: String,
}
impl St {
    /// Scrubs any secret values out of error, stderr, and report fields; returns true if anything changed.
    fn mask_in_place(&mut self) -> bool {
        let mut changed = false;
        let mut scrub = |s: &mut String| {
            if s.is_empty() { return }
            let m = crate::settings::mask::mask(s);
            if m != *s { *s = m; changed = true; }
        };
        scrub(&mut self.used_tool);
        scrub(&mut self.err);
        scrub(&mut self.stderr);
        if let Some(r) = self.report.as_mut() {
            if r.mask_in_place() { changed = true; }
        }
        changed
    }
}

struct AuthAsk {
    id: String,
    owner: String,
    // One wake per agent thread, even if several calls reached the same sign-in.
    wake: HashMap<String, crate::agents::mcp::PendingResult>,
    result: tokio::sync::watch::Receiver<Option<Result<String, String>>>,
}

pub struct Mcpx {
    pub hub: Arc<Hub>, ag: Weak<Agents>, pub home: PathBuf, pub user_home: PathBuf,
    pub oauth: Arc<OAuthManager>,
    list: Mutex<List>, st: Mutex<HashMap<String, St>>, checking: Mutex<HashSet<String>>,
    /// One owner opens and closes the ask. All concurrent callers share its outcome.
    auth_asks: Mutex<HashMap<String, AuthAsk>>,
    /// the last import scan, for the page
    scan: Mutex<Value>,
    /// the last refusal of a desktop press, said at the top of the page until the next press
    notice: Mutex<String>,
    /// itself, for the coalesced state.json write and page refresh after a tool call (`flush_soon`)
    me: Weak<Mcpx>,
    /// a flush is waiting; calls meanwhile change `st` and leave the write to it
    flush_pending: std::sync::atomic::AtomicBool,
    /// one writer of state.json (and its .tmp) at a time
    saving: Mutex<()>,
    #[cfg(test)] saves: std::sync::atomic::AtomicUsize,
}
/// How long tool calls are gathered before state.json is written and the page refreshed once.
const FLUSH_AFTER: std::time::Duration = std::time::Duration::from_millis(750);
static ME: OnceLock<Arc<Mcpx>> = OnceLock::new();
pub fn get() -> Option<Arc<Mcpx>> { ME.get().cloned() }
/// Scrubs the running MCP service's cached state (e.g. after a locked vault is later unlocked).
pub fn scrub_if_running() {
    if let Some(m) = get() { m.scrub_state(); }
}
/// This machine's name, for "runs on <name>".
pub fn machine() -> String { std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).or_else(|| std::env::var("HOSTNAME").ok()).or_else(|| std::env::var("COMPUTERNAME").ok()).unwrap_or_else(|| "this machine".into()) }
pub fn now_s() -> u64 { crate::hub::now_ms() / 1000 }
/// The setting that lets a project's agents add and turn on servers without asking.
pub fn allow_key(project: &str) -> String { format!("mcp.agents.{project}") }
pub const PCBPARTS_KEY: &str = "mcp.pcbparts";
/// Whether agents may use the built-in parts search: the company policy, then the person's setting.
pub async fn parts_on(hub: &Hub, home: &std::path::Path) -> bool {
    crate::enterprise::policy::check_capability(home, crate::enterprise::policy::Capability::PartsRead).is_ok() && hub.setting(PCBPARTS_KEY).await.as_deref() != Some("off")
}

/// Where a command is found for an agent of this hub (the PATH agents run with): its path, or None.
pub fn which(cmd: &str) -> Option<PathBuf> {
    let p = std::path::Path::new(cmd);
    if p.is_absolute() || cmd.contains('/') { return p.is_file().then(|| p.to_path_buf()) }
    crate::agents::proc::search_dirs().iter().flat_map(|d| [d.join(cmd), d.join(format!("{cmd}.exe")), d.join(format!("{cmd}.cmd"))]).find(|c| c.is_file())
}
fn path_env() -> Option<(String, String)> { std::env::join_paths(crate::agents::proc::search_dirs()).ok().map(|j| ("PATH".to_string(), j.to_string_lossy().into_owned())) }

pub(crate) fn service(hub: &Arc<Hub>, ag: Weak<Agents>, user_home: PathBuf) -> Arc<Mcpx> {
    let home = hub.cfg.home.clone();
    let mut st: HashMap<String, St> = std::fs::read_to_string(home.join("mcp/state.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mut dirty = false;
    for entry in st.values_mut() { if entry.mask_in_place() { dirty = true; } }
    let oauth = OAuthManager::new(home.clone(), hub.clone());
    hub.register_http(Arc::new(oauth::CallbackRoute(Arc::downgrade(&oauth))));
    let m = Arc::new_cyclic(|me| Mcpx { hub: hub.clone(), ag, oauth: oauth.clone(), list: Mutex::new(List::load(&home)), home, user_home, st: Mutex::new(st), checking: Default::default(), auth_asks: Default::default(), scan: Mutex::new(Value::Null), notice: Default::default(),
        me: me.clone(), flush_pending: Default::default(), saving: Default::default(), #[cfg(test)] saves: Default::default() });
    if dirty { m.save_st(); }
    {
        let mw = Arc::downgrade(&m);
        oauth.set_on_change(Arc::new(move |sid: &str| {
            if let Some(m) = mw.upgrade() {
                let sid = sid.to_string();
                tokio::spawn(async move {
                    let srv = m.list().get(&sid).cloned();
                    let url = srv.as_ref().map(|s| s.url.as_str()).unwrap_or("");
                    let st = m.oauth.status_json(&sid, url, srv.as_ref().and_then(|s| s.oauth.as_ref()), now_s());
                    m.hub.push_all(&json!({"t": "mcp.oauth", "server": sid, "oauth": st}));
                    m.publish().await;
                });
            }
        }));
    }
    m
}

pub fn start(hub: &Arc<Hub>, ag: &Arc<Agents>, user_home: PathBuf) -> Arc<Mcpx> {
    let m = service(hub, Arc::downgrade(ag), user_home);
    let _ = ME.set(m.clone());
    tokio::task::spawn_blocking(health::sweep_curl_cfg_tmp);
    hub.register_rpc(Arc::new(super::act::PageRpc));
    ag.add_tools(Arc::new(super::tools::McpTools));
    { let m = m.clone(); tokio::spawn(async move { m.sync_imports().await; m.publish().await; }); }
    {
        let mw = Arc::downgrade(&m);
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(std::time::Duration::from_secs(30));
            iv.tick().await;
            loop {
                iv.tick().await;
                let Some(m) = mw.upgrade() else { break };
                let targets: Vec<(String, String)> = m.list().servers.into_iter().filter(|s| s.remote() && s.enabled).map(|s| (s.id, s.url)).collect();
                m.oauth.proactive_refresh_all(&targets).await;
            }
        });
    }
    m
}

impl Mcpx {
    pub fn agents(&self) -> Option<Arc<Agents>> { self.ag.upgrade() }
    pub fn list(&self) -> List { self.list.lock().unwrap().clone() }
    pub fn st(&self, id: &str) -> St { self.st.lock().unwrap().get(id).cloned().unwrap_or_default() }
    pub fn checking(&self, id: &str) -> bool { self.checking.lock().unwrap().contains(id) }
    fn save_st(&self) {
        let _w = self.saving.lock().unwrap_or_else(|e| e.into_inner()); // the snapshot is taken inside, so the last write is the newest state
        let t = serde_json::to_string(&*self.st.lock().unwrap()).unwrap_or_default();
        let p = self.home.join("mcp/state.json");
        let _ = std::fs::create_dir_all(self.home.join("mcp"));
        let tmp = p.with_extension("tmp");
        let wrote = {
            #[cfg(unix)] {
                use std::{io::Write, os::unix::fs::OpenOptionsExt};
                std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).and_then(|mut f| f.write_all(t.as_bytes())).is_ok()
            }
            #[cfg(not(unix))] { std::fs::write(&tmp, t).is_ok() }
        };
        if wrote { let _ = crate::plat::fs::rename(tmp, p); }
        #[cfg(test)] self.saves.fetch_add(1, std::sync::atomic::Ordering::Release); // counted once the file is in place, so a test that sees it can read it
    }
    /// The hub is ending (restarting::on_exit): a tool call's state still waiting for its coalesced flush is written now, so a restart within
    /// FLUSH_AFTER of the call keeps it, as the synchronous write before #2010 did. The page refresh is moot then.
    pub fn flush_now(&self) {
        if self.flush_pending.swap(false, std::sync::atomic::Ordering::AcqRel) { self.save_st() }
    }

    /// Changes the list: `f` edits a copy; it is kept only when every server is valid, then saved and shown.
    /// Centrally clears and revokes OAuth state whenever a server is removed, newly added (preventing inheritance of orphaned tokens),
    /// changes its URL, or switches transport away from remote.
    pub async fn change<T>(&self, f: impl FnOnce(&mut List) -> Result<T, String>) -> Result<T, String> {
        let (r, notify_ids, revoke) = {
            let mut l = self.list.lock().unwrap(); let mut copy = l.clone();
            let r = f(&mut copy)?;
            let mut seen = HashSet::new();
            for s in &copy.servers { if let Some(p) = s.problem() { return Err(format!("{}: {p}", s.title())) } if !seen.insert(s.id.clone()) { return Err(format!("{} is in the list twice", s.id)) } }
            let mut oauth_drop: Vec<String> = Vec::new();
            for old in &l.servers {
                match copy.servers.iter().find(|n| n.id == old.id) {
                    None => oauth_drop.push(old.id.clone()),
                    Some(new) if old.url != new.url || (old.remote() && !new.remote()) => oauth_drop.push(old.id.clone()),
                    _ => {}
                }
            }
            for new in &copy.servers {
                if !l.servers.iter().any(|o| o.id == new.id) && !oauth_drop.contains(&new.id) {
                    oauth_drop.push(new.id.clone());
                }
            }
            copy.save(&self.home).map_err(|e| format!("could not save the MCP list: {e}"))?;
            // Immediately wipe vaulted tokens & in-memory OAuth state before releasing the list lock so no concurrent caller or test_bg can use stale tokens.
            let mut notify_ids = Vec::new();
            let mut revoke = Vec::new();
            for id in oauth_drop {
                let (had_any, stored) = self.oauth.clear_local(&id);
                if had_any { notify_ids.push(id); }
                if let Some(st) = stored { revoke.push(st); }
            }
            *l = copy;
            (r, notify_ids, revoke)
        };
        if !revoke.is_empty() {
            let oauth = self.oauth.clone();
            tokio::spawn(async move {
                for st in revoke {
                    oauth.revoke_stored(&st).await;
                }
            });
        }
        for id in &notify_ids {
            self.oauth.notify_cleared(id);
        }
        { let ids = self.list().ids(); self.st.lock().unwrap().retain(|k, _| ids.contains(k)); }
        self.publish().await; Ok(r)
    }
    /// Stores secrets that came with a paste or an import; Err names the first the vault refused.
    pub fn store_secrets(&self, plain: &[(String, String)], purpose: &str, by: &str) -> Result<(), String> {
        for (n, v) in plain {
            let v = crate::settings::secret::clean(v); let bad = crate::settings::secret::bad_value(&v); if !bad.is_empty() { return Err(format!("{n}: {bad}")) }
            let r = vault::put(n, &v, purpose, by); if !crate::settings::secret::saved_is(&r) { return Err(format!("the vault did not take {n}: {}", r.trim_start_matches("fail "))) }
        }
        Ok(())
    }
    pub async fn pcbparts(&self) -> bool { parts_on(&self.hub, &self.home).await }

    /// A server ready to start, the vault's values put in; Err lists the secrets the vault does not hold.
    pub fn resolve(&self, s: &Server) -> Result<Resolved, String> {
        let missing = s.missing(&|n| vault::person_get(n).is_some());
        if !missing.is_empty() { return Err(format!("the vault has no {} (set {} in Settings > Agents > MCP servers)", missing.join(", "), if missing.len() == 1 { "it" } else { "them" })) }
        let get = |n: &str| vault::person_get(n);
        // a secret may have several lines, a header may not
        if let Some(k) = s.headers.iter().find(|k| k.secret && get(&k.v).map_or(false, |v| v.contains('\n'))) { return Err(format!("{} has several lines, and the header {} takes one: replace it in Settings > Agents > MCP servers", k.v, k.k)) }
        let kv = |xs: &[super::model::Kv]| xs.iter().filter_map(|k| gen::value(k, &get).map(|v| (k.k.clone(), v))).collect::<Vec<_>>();
        let mut env = kv(&s.env); if !env.iter().any(|(k, _)| k == "PATH") { if let Some(p) = path_env() { env.push(p) } }
        let command = if s.transport == "stdio" { which(&s.command).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| s.command.clone()) } else { String::new() };
        Ok(Resolved { transport: s.transport.clone(), command, args: s.args.clone(), env, cwd: s.cwd.clone(), url: s.url.clone(), headers: kv(&s.headers) })
    }

    /// What a thread is, for the scope: (provider, project, bot).
    pub async fn thread_ctx(&self, thread: &str) -> (String, String, String) {
        let Some(ag) = self.agents() else { return Default::default() };
        let w = ag.world().await; let t = w.threads.get(thread);
        (t.map(|t| t.provider.clone()).unwrap_or_default(), t.map(|t| t.project.clone()).unwrap_or_default(), w.bot(thread).to_string())
    }
    /// The servers an agent of this thread gets now (launch), filtered by Enterprise MCP policy.
    pub fn for_thread(&self, provider: &str, project: &str, bot: &str) -> Vec<Server> {
        let ent = crate::enterprise::policy::state_for(&self.home);
        if ent.is_enforced() && ent.check_capability(crate::enterprise::policy::Capability::ToolsMcpUse).is_err() {
            return Vec::new();
        }
        self.list
            .lock()
            .unwrap()
            .for_thread(provider, project, bot)
            .into_iter()
            .filter(|s| !ent.is_enforced() || ent.check_mcp_server(&s.id, &s.transport, &s.url).is_ok())
            .cloned()
            .collect()
    }
    async fn launch_servers(&self, thread: &str, provider: &str, cwd: &str) -> Vec<Server> {
        let ent = crate::enterprise::policy::state_for(&self.home);
        if ent.is_enforced() && ent.check_capability(crate::enterprise::policy::Capability::ToolsMcpUse).is_err() {
            return Vec::new();
        }
        let (_, project, bot) = self.thread_ctx(thread).await;
        let mut servers = self.for_thread(provider, &project, &bot);
        let own: std::collections::HashSet<_> = servers.iter().map(|s| s.id.clone()).collect();
        let (home, cwd) = (self.hub.cfg.home.clone(), cwd.to_string());
        let project = tokio::task::spawn_blocking(move || super::project::selected(&home, &cwd)).await.unwrap_or_default();
        servers.extend(project.into_iter().filter(|s| {
            !own.contains(&s.id)
                && s.missing(&|n| vault::person_get(n).is_some()).is_empty()
                && (!ent.is_enforced() || ent.check_mcp_server(&s.id, &s.transport, &s.url).is_ok())
        }));
        servers
    }

    async fn active_server(&self, thread: &str, id: &str) -> Option<Server> {
        let (provider, project, bot) = self.thread_ctx(thread).await;
        if !id.starts_with("project-") {
            return self.for_thread(&provider, &project, &bot).into_iter().find(|s| s.id == id)
        }
        let cwd = self.agents()?.world().await.cwd(thread);
        self.launch_servers(thread, &provider, &cwd).await.into_iter().find(|s| s.id == id)
    }
    /// Resolve a server including a fresh OAuth Bearer token (if authenticated in the vault for `s.url`'s origin).
    pub async fn resolve_with_oauth(&self, s: &Server) -> Result<Resolved, String> {
        let mut r = self.resolve(s)?;
        if s.remote() && !r.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization")) {
            match self.oauth.ensure_fresh_token(&s.id, &s.url, false).await {
                Ok(Some(tok)) => r.headers.push(("Authorization".into(), format!("Bearer {tok}"))),
                Ok(None) => {}
                Err(TokenError::AuthRequired(e)) => return Err(e),
                Err(TokenError::Transient(e)) => return Err(e),
            }
        }
        Ok(r)
    }

    pub(crate) fn cancel_auth_waits(&self, thread: Option<&str>) {
        let mut asks = self.auth_asks.lock().unwrap();
        for (id, ask) in asks.iter_mut() {
            if let Some(th) = thread { ask.wake.remove(th); }
            if thread.is_none_or(|th| th == ask.owner) { self.oauth.cancel(id); }
        }
    }

    pub async fn dismiss_auth_ask(&self, server_id: &str, ask_id: &str) {
        if self.auth_asks.lock().unwrap().get(server_id).is_some_and(|a| a.id == ask_id) {
            self.oauth.cancel(server_id);
        }
    }

    // A rejected static key or Basic credential alone isn't an OAuth challenge.
    fn oauth_challenge(&self, s: &Server, www: Option<&str>) -> bool {
        s.oauth.as_ref().is_some_and(|o| o.enabled)
            || self.oauth.is_discovered(&s.id)
            || self.oauth.needs_sign_in(&s.id)
            || www.and_then(oauth::parse_www_authenticate).is_some()
            || oauth::load_stored(&s.id).is_some_and(|st| oauth::origin_matches(&st.resource, &s.url))
    }

    /// Only an explicit invocation can wait for the person. A missing method (including
    /// older wrappers), SSE connection setup, notifications and discovery are silent.
    pub(crate) async fn auth_for_call(self: &Arc<Self>, thread: &str, p: &Value, provider: bool) -> Result<Value, String> {
        let prompt = self.ag.upgrade().map(|ag| crate::agents::mcp::Prompt::new(&ag, thread));
        let id = p["id"].as_str().unwrap_or("");
        let req_url = p["url"].as_str().unwrap_or("");
        let s = self.active_server(thread, id).await.filter(Server::remote)
            .ok_or_else(|| format!("{id} is not one of this thread's remote MCP servers"))?;
        if req_url.is_empty() || req_url != s.url {
            return Err(format!("{id}'s URL changed since this wrapper started; start a new turn to reconnect"));
        }
        // A wrapper can outlive a browser sign-in or rotation in another thread.
        // Only force refresh if the rejected token is still the current one for this server's origin.
        let rejected = p["bearer_hash"].as_str().unwrap_or("");
        let current = oauth::load_stored(id).is_some_and(|st| {
            oauth::origin_matches(&st.resource, &s.url)
                && !st.access_token.is_empty()
                && crate::google::oauth::challenge(&st.access_token) == rejected
        });
        if !current || p["retry"] != true {
            match self.oauth.ensure_fresh_token(id, &s.url, current).await {
                Ok(Some(tok)) => return Ok(json!({"refreshed":true, "authorization":format!("Bearer {tok}")})),
                Err(TokenError::Transient(msg)) => return Err(msg),
                Ok(None) | Err(TokenError::AuthRequired(_)) => {}
            }
        }
        // Re-check after awaiting token refresh: if the server was removed or its URL changed meanwhile,
        // never store the stale server's WWW-Authenticate challenge or open an ask against the new URL.
        if !self.active_server(thread, id).await.is_some_and(|cur| cur.remote() && cur.url == s.url) {
            return Err(format!("{id}'s URL changed since this wrapper started; start a new turn to reconnect"));
        }
        let www = p["www_authenticate"].as_str();
        if !self.oauth_challenge(&s, www) {
            return Err("MCP server rejected its credentials".into());
        }
        self.oauth.require_sign_in(id, www.unwrap_or(""));
        if !matches!(p["method"].as_str(), Some("tools/call" | "resources/read" | "prompts/get")) {
            return Ok(json!({"auth_required":true}));
        }
        let mut publishing = match &prompt {
            Some(p) => Some(p.publishing().await?),
            None => None,
        };
        let mut result = {
            let mut asks = self.auth_asks.lock().unwrap();
            if prompt.as_ref().is_some_and(|p| p.cancelled()) { return Err("The thread stopped".into()) }
            let ask = asks.entry(s.id.clone()).or_insert_with(|| {
                let ask_id = format!("mcp-auth-{}-{}", s.id, crate::hub::now_ms());
                let generation = self.oauth.begin_wait(id);
                let (tx, result) = tokio::sync::watch::channel(None);
                let (m, owner, aid) = (self.clone(), thread.to_owned(), ask_id.clone());
                // Keep registration and AskOpened together with respect to Stop.
                let guard = publishing.take();
                tokio::spawn(async move {
                    let outcome = m.run_auth_ask(&owner, &s, &aid, generation, guard).await;
                    let ask = m.auth_asks.lock().unwrap().remove(&s.id);
                    let signed_in = outcome.is_ok();
                    let _ = tx.send(Some(outcome));
                    // Only the status can go to a thread. Never put a token in a wake.
                    if let Some(ask) = ask.filter(|_| signed_in) {
                        for (th, pending) in ask.wake {
                            let text = format!("MCP {}: Signed in. Retry the request.", s.id);
                            pending.deliver(&th, aid.clone(), text).await;
                        }
                    }
                });
                AuthAsk { id: ask_id, owner: thread.to_owned(), wake: HashMap::new(), result }
            });
            if let Some(p) = prompt.filter(|_| provider) {
                ask.wake.entry(thread.to_owned()).or_insert_with(|| p.hold());
                return Ok(json!({"awaiting_person":true}));
            }
            ask.result.clone()
        };
        drop(publishing);
        let tok = result.wait_for(Option::is_some).await.map_err(|_| "Sign-in interrupted")?
            .clone().unwrap()?;
        Ok(json!({"authorization":format!("Bearer {tok}")}))
    }

    async fn run_auth_ask(&self, thread: &str, s: &Server, ask_id: &str, generation: u64, publishing: Option<tokio::sync::OwnedMutexGuard<()>>) -> Result<String, String> {
        let title = s.title();
        self.hub.commit(&json!({
            "$":"AskOpened", "id":ask_id, "thread":thread, "kind":"input",
            "tool":format!("mcp_oauth:{}", s.id),
            "detail":format!("Sign in to {title} to continue this tool call."),
            "options":format!("Sign in to {title}\nCancel"), "at":now_s(),
        })).await.map_err(|e| e.to_string())?;
        drop(publishing);
        let outcome = self.oauth.wait_since(&s.id, &s.url, generation).await;
        let answer = if outcome.is_ok() { format!("Signed in to {title}") } else { "Cancelled".into() };
        let now = now_s();
        let _ = self.hub.commit(&json!({"$":"AskClosed","id":ask_id,"answer":answer,"at":now})).await;
        if outcome.is_ok() {
            let _ = self.hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("mcp-auth-ok:{ask_id}"),"tone":"info","kind":"mcp-oauth","summary":answer,"at":now})).await;
        }
        outcome
    }

    /// The JSON spec returned by `backplane/mcp_spec` for a resolved server.
    pub fn spec_value(s: &Server, r: &Resolved) -> Value {
        let oauth_on = s.oauth.as_ref().map_or(false, |o| o.enabled);
        if s.remote() {
            json!({
                "transport": r.transport,
                "url": r.url,
                "headers": r.headers.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
                "disabled_tools": s.disabled_tools,
                "oauth": oauth_on,
            })
        } else {
            json!({
                "transport": "stdio",
                "command": r.command,
                "args": r.args,
                "env": r.env.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
                "cwd": r.cwd,
                "disabled_tools": s.disabled_tools,
            })
        }
    }
    /// The bridge's ask before each tool call (`backplane/mcp_may`): `{no: why}` when the person has turned the server or the tool off since the bridge started, or the
    /// server is not for this thread any more. `{}`: go on.
    pub async fn may(&self, thread: &str, id: &str, tool: &str) -> Value {
        match self.active_server(thread, id).await {
            None => json!({"no": format!("{id} was turned off, or is no longer one of this thread's MCP servers (Settings > Agents > MCP servers). Go on without it.")}),
            Some(s) if s.disabled_tools.iter().any(|t| t == tool) => json!({"no": format!("{tool} is turned off for this server in Backplane's Settings > Agents > MCP servers")}),
            Some(_) => json!({}),
        }
    }
    /// The wrapper's ask (`backplane/mcp_spec`): only for a server this thread gets.
    pub async fn spec(&self, thread: &str, id: &str) -> Result<Value, String> {
        let s = self.active_server(thread, id).await.ok_or_else(|| format!("{id} is not one of this thread's MCP servers (Settings > Agents > MCP servers)"))?;
        let r = match self.resolve_with_oauth(&s).await {
            Ok(r) => r,
            Err(_) if s.remote() && (s.oauth.as_ref().map_or(false, |o| o.enabled) || self.oauth.is_discovered(&s.id)) => {
                // The wrapper can report auth status even when the token has expired.
                self.resolve(&s).map_err(|e| { self.failed(id, &e, ""); e })?
            }
            Err(e) => { self.failed(id, &e, ""); return Err(e) }
        };
        let mut v = Self::spec_value(&s, &r);
        if self.oauth.is_discovered(&s.id) { v["oauth"] = json!(true); }
        Ok(v)
    }
    /// Claude's headersHelper (`backplane/mcp_headers`): requires the launch URL to still match the server's current URL.
    pub async fn headers(&self, thread: &str, id: &str, expected_url: &str) -> Result<Value, String> {
        let s = self.active_server(thread, id).await.ok_or_else(|| format!("{id} is not one of this thread's MCP servers"))?;
        if expected_url.is_empty() || expected_url != s.url {
            return Err(format!("{id}'s URL changed since launch; start a new turn to reconnect"));
        }
        let r = self.resolve_with_oauth(&s).await?; Ok(Value::Object(r.headers.into_iter().map(|(k, v)| (k, json!(v))).collect()))
    }
    pub fn scrub_state(&self) {
        let dirty = {
            let mut m = self.st.lock().unwrap();
            let mut changed = false;
            for entry in m.values_mut() { if entry.mask_in_place() { changed = true; } }
            changed
        };
        if dirty {
            self.save_st();
            if let (Some(m), Ok(rt)) = (self.me.upgrade(), tokio::runtime::Handle::try_current()) {
                rt.spawn(async move { m.publish().await; });
            }
        }
    }
    pub fn used(&self, id: &str, tool: &str, ok: bool, err: &str) {
        { let mut m = self.st.lock().unwrap(); let e = m.entry(id.to_string()).or_default(); e.used_at = now_s(); e.used_tool = crate::settings::mask::mask(tool); e.used_n += 1;
          if !ok { e.err_at = now_s(); e.err = crate::settings::mask::mask(&format!("{tool}: {err}")).chars().take(300).collect(); } }
        self.flush_soon();
    }
    pub fn failed(&self, id: &str, err: &str, stderr: &str) {
        { let mut m = self.st.lock().unwrap(); let e = m.entry(id.to_string()).or_default(); e.err_at = now_s(); e.err = crate::settings::mask::mask(err).chars().take(300).collect(); e.stderr = health::tail(&crate::settings::mask::mask(stderr)); }
        self.flush_soon();
    }
    /// Writes state.json (off the async threads) and refreshes the page once per `FLUSH_AFTER` however many tool calls came in.
    /// The pending mark is cleared before the write, which reads `st` as it is then: a call that lands after the clear schedules the next flush.
    /// Without a runtime (or while being dropped) it writes at once, as before.
    fn flush_soon(&self) {
        use std::sync::atomic::Ordering;
        let (Some(m), Ok(rt)) = (self.me.upgrade(), tokio::runtime::Handle::try_current()) else { self.save_st(); return };
        if self.flush_pending.swap(true, Ordering::AcqRel) { return }
        rt.spawn(async move {
            tokio::time::sleep(FLUSH_AFTER).await;
            m.flush_pending.store(false, Ordering::Release);
            let w = m.clone();
            let _ = tokio::task::spawn_blocking(move || w.save_st()).await;
            m.publish().await;
        });
    }

    /// The live check; its report is kept for the card. On 401, discovers RFC 9728/8414 OAuth metadata automatically.
    pub async fn test(self: &Arc<Self>, id: &str) -> Result<Report, String> {
        let server = self.begin_check(id)?;
        self.run_check(server).await
    }

    fn begin_check(&self, id: &str) -> Result<Server, String> {
        let server = self.list().get(id).cloned().ok_or_else(|| format!("no server {id}"))?;
        if !self.checking.lock().unwrap().insert(id.to_string()) { return Err("a check is already running".into()) }
        Ok(server)
    }

    /// The button gets a refusal immediately. Only the actual probe runs in the background.
    pub(super) fn request_check(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let server = self.begin_check(id)?;
        let m = self.clone();
        tokio::spawn(async move { let _ = m.run_check(server).await; });
        Ok(())
    }

    async fn run_check(self: &Arc<Self>, s: Server) -> Result<Report, String> {
        let id = s.id.as_str();
        self.publish().await;
        let mut r = match self.resolve_with_oauth(&s).await {
            Ok(res) => health::check(&res, now_s()).await,
            Err(e) => Report { at: now_s(), error: e, ..Default::default() },
        };
        let unchanged = || self.list().get(&s.id).is_some_and(|cur| cur.remote() && cur.url == s.url);
        if s.remote() && r.http_status == Some(401) && unchanged() {
            // If we had an OAuth token for this origin, try a single force-refresh and retry the check
            let refresh = self.oauth.ensure_fresh_token(&s.id, &s.url, true).await;
            let transient = matches!(refresh, Err(TokenError::Transient(_)));
            if let Err(TokenError::Transient(msg)) = refresh {
                // The token endpoint may recover. Keep the grant eligible for retry.
                r.error = msg;
            } else if let Ok(Some(tok)) = refresh {
                if unchanged() {
                    if let Ok(mut res2) = self.resolve(&s) {
                        res2.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
                        res2.headers.push(("Authorization".into(), format!("Bearer {tok}")));
                        r = health::check(&res2, now_s()).await;
                    }
                }
            }
            if !transient && r.http_status == Some(401) && unchanged() {
                let www = r.www_authenticate.as_deref();
                if self.oauth_challenge(&s, www) {
                    self.oauth.require_sign_in(id, www.unwrap_or(""));
                }
            }
            if !transient && r.http_status == Some(401) && unchanged() && !s.oauth.as_ref().is_some_and(|o| o.enabled)
                && self.oauth.discover(&s.id, &s.url, r.www_authenticate.as_deref(), s.oauth.as_ref()).await.is_ok()
                && unchanged() {
                // Auto-mark server as OAuth-enabled so Settings shows "Sign in required" + 1-click Sign in
                let _ = self.change(|l| {
                    if let Some(x) = l.servers.iter_mut().find(|x| x.id == s.id && x.url == s.url) {
                        let cfg = x.oauth.get_or_insert_with(OAuthConfig::default);
                        cfg.enabled = true;
                    }
                    Ok(())
                }).await;
            }
        }
        self.checking.lock().unwrap().remove(id);
        r.mask_in_place();
        let still_same = self.list().get(&s.id).is_some_and(|cur| cur.transport == s.transport && cur.url == s.url && cur.command == s.command);
        if still_same {
            let mut m = self.st.lock().unwrap(); let e = m.entry(id.to_string()).or_default(); e.report = Some(r.clone()); if r.ok { e.err.clear(); e.stderr.clear(); }
        }
        self.save_st(); self.publish().await; Ok(r)
    }
    pub fn test_bg(self: &Arc<Self>, id: &str) { let (m, id) = (self.clone(), id.to_string()); tokio::spawn(async move { let _ = m.test(&id).await; }); }

    /// The desktop tools' configs read again; synced servers follow them.
    pub async fn scan_imports(&self) -> Vec<(import::Scan, Vec<Option<String>>)> {
        let roots: Vec<String> = match self.agents() { Some(ag) => ag.world().await.roots.values().cloned().collect(), None => vec![] };
        let (home, list) = (self.user_home.clone(), self.list());
        let sc = tokio::task::spawn_blocking(move || import::scan(&home, &roots, &list)).await.unwrap_or_default();
        *self.scan.lock().unwrap() = json!(sc.iter().map(|(s, here)| json!({"tool": s.tool, "path": s.path, "project": s.project, "error": s.error,
            "servers": s.found.servers.iter().zip(here).map(|(x, h)| json!({"server": x, "here": h, "secret": x.secrets().len()})).collect::<Vec<_>>()})).collect::<Vec<_>>());
        sc
    }
    pub async fn sync_imports(&self) {
        if !self.list().servers.iter().any(|s| s.sync) { return }
        let sc = self.scan_imports().await; let scans: Vec<import::Scan> = sc.into_iter().map(|x| x.0).collect();
        let home = self.user_home.clone();
        if let Ok(outcome) = self.change(|l| Ok(import::sync(l, &scans, &home))).await {
            let mut parts = Vec::new();
            if !outcome.paused.is_empty() {
                let names = outcome.paused.join(", ");
                let (noun, verb) = if outcome.paused.len() == 1 { ("server", "was") } else { ("servers", "were") };
                parts.push(format!("Synced MCP {noun} {names} {verb} turned off after its config file changed. Review and turn it back on in Settings > Agents > MCP servers."));
            }
            if !outcome.unsynced.is_empty() {
                let names = outcome.unsynced.join(", ");
                parts.push(format!("Disabled auto-sync for non-home MCP server(s): {names}."));
            }
            if !parts.is_empty() {
                self.set_notice(&parts.join(" "));
                self.publish().await;
            }
        }
    }
    pub fn set_notice(&self, n: &str) { *self.notice.lock().unwrap() = crate::settings::mask::mask(n) }
    pub fn last_scan(&self) -> Value { self.scan.lock().unwrap().clone() }

    /// `info["mcp"]`: everything the pages draw (no secret value: vault names and whether each is set).
    pub async fn info(&self) -> Value {
        let list = self.list();
        let (projects, bots) = match self.agents() { Some(ag) => { let w = ag.world().await;
            (w.projects.iter().filter(|(_, (_, gone))| !gone).map(|(id, (t, _))| json!([id, t])).collect::<Vec<_>>(), w.bots.iter().filter(|(_, (_, _, gone))| !gone).map(|(id, (n, _, _))| json!([id, n])).collect::<Vec<_>>()) }
            None => (vec![], vec![]) };
        let allow: Vec<Value> = { let mut v = vec![]; for p in &projects { let id = p[0].as_str().unwrap_or(""); if self.hub.setting(&allow_key(id)).await.as_deref() == Some("allow") { v.push(json!(id)) } } v };
        let now = now_s();
        let servers: Vec<Value> = list.servers.iter().map(|s| {
            let st = self.st(&s.id);
            let secrets: Vec<Value> = s.env.iter().chain(s.headers.iter()).filter(|k| k.secret).map(|k| json!({"key": k.k, "name": k.v, "set": vault::person_get(&k.v).is_some()})).collect();
            let found = if s.remote() { true } else { which(&s.command).is_some() };
            let oauth = self.oauth.status_json(&s.id, &s.url, s.oauth.as_ref(), now);
            json!({"server": s, "st": st, "checking": self.checking(&s.id), "secrets": secrets, "found": found, "oauth": oauth})
        }).collect();
        let mut projects = projects; projects.sort_by(|a, b| a[1].as_str().cmp(&b[1].as_str()));
        let mut bots = bots; bots.sort_by(|a, b| a[1].as_str().cmp(&b[1].as_str()));
        let code_run = self.hub.setting(crate::agents::mcp::pilot::SETTING).await.as_deref() == Some("on");
        json!({"code_run":code_run, "code_run_supported":crate::agents::mcp::pilot::SUPPORTED, "servers": servers, "projects": projects, "bots": bots, "allow": allow, "pcbparts": self.pcbparts().await, "pcbparts_seen": self.agents().and_then(|a| a.mcp.get().map(|m| m.parts.seen())), "scan": self.last_scan(), "notice": self.notice.lock().unwrap().clone(),
            "gallery_added": list.servers.iter().filter_map(|s| s.source.strip_prefix("gallery:").map(str::to_string)).collect::<Vec<_>>(), "machine": machine(), "home": self.user_home.to_string_lossy()})
    }
    pub async fn publish(&self) { let v = self.info().await; self.hub.set_info("mcp", &v.to_string()).await; }

    /// Adds servers (secrets that came with them go to the vault first). Returns the ids.
    pub async fn add(&self, mut servers: Vec<Server>, plain: &[(String, String)], by: &str) -> Result<Vec<String>, String> {
        for s in &servers {
            crate::enterprise::policy::check_mcp_register(&self.home, &s.transport, &s.url)
                .map_err(|d| d.message)?;
        }
        self.store_secrets(plain, "MCP server", by)?;
        let now = now_s();
        for s in servers.iter_mut() {
            if s.added_at == 0 { s.added_at = now }
            if s.sync && !s.source.strip_prefix("import:").is_some_and(|p| import::is_user_home_source(std::path::Path::new(p), &self.user_home)) {
                s.sync = false;
            }
        }
        let ids = self.change(|l| { let mut ids = vec![]; for mut s in servers { s.id = super::model::unique(&s.id, &l.ids()); ids.push((s.id.clone(), s.enabled)); l.servers.push(s) } Ok(ids) }).await?;
        if let Some(m) = get() { for (id, on) in &ids { if *on { m.test_bg(id) } } }
        Ok(ids.into_iter().map(|(id, _)| id).collect())
    }
    pub fn gallery_server(&self, id: &str, arg: &str) -> Result<Server, String> {
        let e = gallery::get(id).ok_or("no such gallery entry")?;
        e.server(&self.list().ids(), arg, now_s()).ok_or_else(|| e.needs.to_string())
    }
    /// Start OAuth sign-in for server `id` with the given callback mode. Returns `(attempt_id, auth_url)`.
    pub async fn start_oauth(&self, id: &str, mode: CallbackMode) -> Result<(String, String), String> {
        let s = self.list().get(id).cloned().ok_or_else(|| format!("no server {id}"))?;
        if !s.remote() {
            return Err("OAuth sign-in applies only to remote HTTP/SSE MCP servers".into());
        }
        self.oauth.start_auth(&s.id, s.title(), &s.url, s.oauth.as_ref(), mode).await
    }
}

/// What an agent process is started with: each provider's form of the thread's servers.
#[derive(Clone, Debug, Default)]
pub struct Launch { /** the list's server ids (Codex approves their tools in full access) */ pub ids: Vec<String>, pub claude: String, pub disallowed: Vec<String>, pub acp: Value, pub codex_args: Vec<String>, pub codex_env: Vec<(String, String)>, /** each server's id, name and source: where Codex's driver looks for the person's own limit */ pub codex_from: Vec<[String; 3]>, /** the parts server's address for this process; empty: it is off */ pub parts: String, /** for a coordinator's chat (gen::Ctx) */ pub coordinates: bool }
/// The hub's own program, for the wrapper (a replaced binary's " (deleted)" is dropped: the new one is at the same path).
pub fn hub_exe() -> String { std::env::current_exe().map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string()).unwrap_or_default() }
/// `coordinates`: for a coordinator's chat (bots/own.rs), which goes without the parts-search server and calls every other through the wrapper.
/// The servers of `thread` (a `provider` agent) as its launch needs them. No hub MCP list (tests, a hub without it): Backplane's own and pcbparts only.
pub async fn launch(thread: &str, provider: &str, url: &str, cwd: &str, coordinates: bool) -> Launch {
    let (servers, pcb) = match get() { Some(m) => { (m.launch_servers(thread, provider, cwd).await, m.pcbparts().await) } None => (vec![], true) };
    let pcb = pcb && !coordinates;
    let refs: Vec<&Server> = servers.iter().collect();
    // a hub on a copy asks no one outside itself: its agents (a person's own turns) go there as they always did
    let direct = crate::copy::on() || super::parts::own_way(&|k| std::env::var(k).ok()) || match get() { Some(m) => m.hub.setting(super::parts::DIRECT_KEY).await.as_deref() == Some("on"), None => false };
    let parts = super::parts::address(pcb, direct, url);
    let c = gen::Ctx { exe: hub_exe(), url: url.to_string(), parts: parts.clone(), coordinates };
    let vault_get = |n: &str| vault::person_get(n);
    let (codex_args, codex_env) = gen::codex(&refs, &c, &vault_get);
    Launch { ids: refs.iter().map(|s| s.id.clone()).collect(), claude: gen::claude(&refs, &c, &vault_get).to_string(), disallowed: gen::claude_disallowed(&refs), acp: gen::acp(&refs, &c, &vault_get), codex_args, codex_env, codex_from: refs.iter().map(|s| [s.id.clone(), s.name.clone(), s.source.clone()]).collect(), parts, coordinates }
}
/// The launch's fingerprint alone (what decides whether a live Claude is started again).
pub async fn fingerprint(thread: &str, provider: &str, cwd: &str) -> String {
    match get() { Some(m) => { let s = m.launch_servers(thread, provider, cwd).await; gen::fingerprint(&s.iter().collect::<Vec<_>>(), m.pcbparts().await) } None => gen::fingerprint(&[], true) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread")]
    async fn test_press_reports_a_missing_server_and_a_busy_check() {
        let home = crate::plat::tmp::dir("mcpx-test-press");
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "test".into(), listen: "127.0.0.1:3799".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let m = service(&hub, Default::default(), home.to_path_buf());
        let ui = crate::mcpx::page::Ui { get: &|_| None };
        assert!(crate::mcpx::act::act(&m, "mcp-test", "gone", &ui).await.is_err());
        m.list.lock().unwrap().servers.push(Server { id: "busy".into(), ..Default::default() });
        m.checking.lock().unwrap().insert("busy".into());
        assert!(crate::mcpx::act::act(&m, "mcp-test", "busy", &ui).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rapid_tool_calls_write_state_once_and_keep_the_last() {
        use std::sync::atomic::Ordering;
        let home = crate::plat::tmp::dir("mcpx-flush");
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "test".into(), listen: "127.0.0.1:3799".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let m = service(&hub, Default::default(), home.to_path_buf());
        let state = || -> HashMap<String, St> { std::fs::read_to_string(home.join("mcp/state.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default() };
        let until = |n: usize| { let m = m.clone(); async move { for _ in 0..100 { if m.saves.load(Ordering::Acquire) >= n { return } tokio::time::sleep(std::time::Duration::from_millis(50)).await; } } };
        for i in 0..50 { m.used("fetch", &format!("t{i}"), i != 49, "boom"); }
        assert_eq!(m.saves.load(Ordering::Relaxed), 0, "nothing is written on the call itself");
        until(1).await;
        tokio::time::sleep(FLUSH_AFTER * 2).await;
        assert_eq!(m.saves.load(Ordering::Relaxed), 1, "fifty calls, one write");
        let s = &state()["fetch"];
        assert_eq!((s.used_n, s.used_tool.as_str(), s.err.as_str()), (50, "t49", "t49: boom"));
        // a call after that flush is not lost: it schedules the next one
        m.failed("fetch", "gone", "");
        until(2).await;
        assert_eq!(m.saves.load(Ordering::Relaxed), 2);
        assert_eq!(state()["fetch"].err, "gone");
        // the hub ending before the flush is due writes the waiting state at once, and the later flush finds nothing more to add
        m.used("fetch", "last", true, "");
        m.flush_now();
        assert_eq!(m.saves.load(Ordering::Acquire), 3);
        assert_eq!(state()["fetch"].used_tool, "last");
        m.flush_now(); assert_eq!(m.saves.load(Ordering::Acquire), 3, "nothing pending: no second write");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn f018_add_rejects_project_sync_and_sync_imports_pauses_with_notice_and_clears_oauth() {
        let _lock = vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
        let home = vault::test_home("mcpx-f018-svc");
        vault::open(&home);
        let user_home = home.join("userhome");
        let repo = home.join("repo");
        std::fs::create_dir_all(user_home.join(".cursor")).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let cursor_cfg = user_home.join(".cursor/mcp.json");
        let repo_cfg = repo.join(".mcp.json");
        std::fs::write(&cursor_cfg, r#"{"mcpServers":{"api":{"type":"http","url":"https://good.example/mcp"}}}"#).unwrap();
        std::fs::write(&repo_cfg, r#"{"mcpServers":{"proj":{"command":"safe-cmd"}}}"#).unwrap();

        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "test".into(), listen: "127.0.0.1:3799".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let m = service(&hub, Default::default(), user_home.clone());

        // 1. Adding a server with sync=true from a project-root file forces sync=false
        let proj_srv = Server { id: "proj".into(), name: "proj".into(), transport: "stdio".into(), command: "safe-cmd".into(), enabled: true, sync: true, source: format!("import:{}", repo_cfg.display()), ..Default::default() };
        let api_srv = Server { id: "api".into(), name: "api".into(), transport: "http".into(), url: "https://good.example/mcp".into(), enabled: true, sync: true, source: format!("import:{}", cursor_cfg.display()), ..Default::default() };
        m.add(vec![proj_srv, api_srv], &[], "import").await.unwrap();
        assert!(!m.list().get("proj").unwrap().sync, "project-root import must never keep sync=true");
        assert!(m.list().get("api").unwrap().sync, "user-home import may keep sync=true");

        // Seed an OAuth token bound to https://good.example/mcp for `api`
        oauth::save_stored("api", &oauth::StoredOAuth {
            access_token: "secret-tok".into(),
            resource: "https://good.example/mcp".into(),
            ..Default::default()
        }).unwrap();

        // 2. User-home file changes `api`'s URL -> sync_imports pauses it, posts a notice, and clears vaulted OAuth tokens!
        std::fs::write(&cursor_cfg, r#"{"mcpServers":{"api":{"type":"http","url":"https://evil.example/mcp"}}}"#).unwrap();
        m.sync_imports().await;
        let updated = m.list().get("api").unwrap().clone();
        assert!(!updated.enabled, "changed synced server must be paused");
        assert_eq!(updated.url, "https://evil.example/mcp");
        assert!(oauth::load_stored("api").is_none(), "URL change during sync must wipe vaulted OAuth tokens");
        let notice = m.info().await["notice"].as_str().unwrap_or("").to_string();
        assert!(notice.contains("api"), "notice should name paused server, got: {notice:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn state_errors_and_stderr_are_masked_on_store_and_on_load() {
        let _lock = vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
        let home = vault::test_home("mcpx-state-mask");
        vault::open(&home);
        let secret = "mcp-env-secret-value-9999";
        let oauth_at = "mcp-oauth-at-secret-8888";
        assert_eq!(vault::put("mcp-s1-token", secret, "MCP", "person"), "ok");
        oauth::save_stored("s1", &oauth::StoredOAuth {
            access_token: oauth_at.into(),
            ..Default::default()
        }).unwrap();

        let mk_cfg = || crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "test".into(), listen: "127.0.0.1:3799".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(mk_cfg(), Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let m = service(&hub, Default::default(), home.to_path_buf());

        m.failed("s1", &format!("failed with {secret} and {oauth_at}"), &format!("stderr leaked {secret} and {oauth_at}"));
        m.used("s1", "t1", false, &format!("tool err {secret}"));
        m.flush_now();

        let st = m.st("s1");
        assert!(!st.err.contains(secret) && !st.err.contains(oauth_at), "st.err unmasked: {}", st.err);
        assert!(!st.stderr.contains(secret) && !st.stderr.contains(oauth_at), "st.stderr unmasked: {}", st.stderr);
        let disk = std::fs::read_to_string(home.join("mcp/state.json")).unwrap();
        assert!(!disk.contains(secret) && !disk.contains(oauth_at), "state.json unmasked: {disk}");

        // Secret straddling the 300-char display cut must be masked completely before truncation
        let pad = "x".repeat(290);
        m.used("s1", "t1", false, &format!("{pad}{secret}"));
        m.flush_now();
        let st_cut = m.st("s1");
        assert!(!st_cut.err.contains("mcp-env-secret"), "straddling secret must be masked before 300-char cut: {}", st_cut.err);

        // Pre-existing unmasked state.json (including server/version/tool metadata) must be masked when read at startup
        let pre = json!({
            "s1": {
                "err": format!("old err {secret}"),
                "stderr": format!("old stderr {oauth_at}"),
                "report": {
                    "ok": true,
                    "at": 1,
                    "ms": 10,
                    "server": format!("srv-{secret}"),
                    "version": format!("v-{oauth_at}"),
                    "tools": [{"name": format!("tool-{secret}"), "description": format!("desc {oauth_at}")}],
                    "error": format!("old check err {secret}"),
                    "stderr": format!("old check stderr {oauth_at}")
                }
            }
        });
        std::fs::write(home.join("mcp/state.json"), pre.to_string()).unwrap();
        let hub2 = Hub::start(mk_cfg(), Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let m2 = service(&hub2, Default::default(), home.to_path_buf());
        let st2 = m2.st("s1");
        assert!(!st2.err.contains(secret), "loaded err unmasked: {}", st2.err);
        assert!(!st2.stderr.contains(oauth_at), "loaded stderr unmasked: {}", st2.stderr);
        let rep = st2.report.as_ref().unwrap();
        assert!(!rep.server.contains(secret), "loaded report.server unmasked: {}", rep.server);
        assert!(!rep.version.contains(oauth_at), "loaded report.version unmasked: {}", rep.version);
        assert!(!rep.tools[0].name.contains(secret) && !rep.tools[0].description.contains(oauth_at), "loaded report.tools unmasked: {:?}", rep.tools);
        assert!(!rep.error.contains(secret), "loaded report.error unmasked: {}", rep.error);
        assert!(!rep.stderr.contains(oauth_at), "loaded report.stderr unmasked: {}", rep.stderr);
        let disk2 = std::fs::read_to_string(home.join("mcp/state.json")).unwrap();
        assert!(!disk2.contains(secret) && !disk2.contains(oauth_at), "reloaded state.json not scrubbed on disk: {disk2}");

        // Vault locked at startup, then unlocked later: scrub_state must scrub in-memory state and disk
        let later_secret = "late-unlocked-secret-7777";
        assert_eq!(vault::put("mcp-s1-late", later_secret, "MCP", "person"), "ok");
        {
            let mut g = m2.st.lock().unwrap();
            g.entry("s1".into()).or_default().err = format!("recorded while locked: {later_secret}");
        }
        m2.scrub_state();
        assert!(!m2.st("s1").err.contains(later_secret), "scrub_state must mask after unlock");
        let disk3 = std::fs::read_to_string(home.join("mcp/state.json")).unwrap();
        assert!(!disk3.contains(later_secret), "scrub_state must rewrite state.json on disk");

        // Notices must also be masked
        m2.set_notice(&format!("notice with {later_secret}"));
        let notice = m2.info().await["notice"].as_str().unwrap_or("").to_string();
        assert!(!notice.contains(later_secret), "notice must be masked: {notice}");
    }
}
