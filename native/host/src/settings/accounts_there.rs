//! Sign in there (docs/ALWAYS-ON.md, section 3): the person, on the client they are using, signs another of their machines (an always-on Boat) in to
//! each provider. The sign-in runs on that machine: each provider's own login command on a pty of its hub (term/), its link, its code and its last lines
//! sent back over the signed far link (net/rpc.rs, owner machines only) as `signin.state` and driven by `signin.act`. Claude also has the sync token,
//! made here and sent to every linked machine by itself (accounts_sync.rs). Account files are never copied between machines: only sync tokens travel.
//!
//! The machine asked (`serve`): `signin.state {fresh?}` -> `{providers, sync}`; `signin.act {provider, action, text?}` with action `start` (its login
//! command), `shell` (a login shell, for a provider with no command of its own), `keys` (a line typed, then Enter), `key` (one of KEYS), `stop`,
//! `install` (tools_install.rs) or `check`, answered with the state after it.
//! The machine asking (`act`, from Settings, Machines and setup through `machines.page.act`): which machine's panel is open, the last answer and the
//! Claude sync token, kept in the info `signin.there` that present/signin_there.rs draws; asked again every 2 s while something there runs.
use crate::hub::{now_ms, Hub};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::{Arc, Mutex}, time::Duration};

/// One provider a machine can be signed in to: its CLI, the arguments of its own login, and what the person does in it when that is not obvious.
pub struct Provider { pub id: &'static str, pub title: &'static str, pub login: &'static [&'static str], pub hint: &'static str }
pub const PROVIDERS: &[Provider] = &[
    Provider { id: "claude", title: "Claude", login: &["auth", "login", "--claudeai"], hint: "Open the link, sign in, then paste the code the page shows." },
    Provider { id: "codex", title: "Codex", login: &["login", "--device-auth"], hint: "Open the link, sign in with ChatGPT and enter the code." },
    Provider { id: "agy", title: "Antigravity", login: &[], hint: "Open the link, sign in with Google, then paste the code the page shows." },
    Provider { id: "grok", title: "Grok", login: &["login"], hint: "" },
    Provider { id: "muse", title: "Muse", login: &["login"], hint: "" },
    Provider { id: "opencode", title: "OpenCode", login: &["auth", "login"], hint: "" },
    Provider { id: "pi", title: "Pi", login: &[], hint: "Type /login, then follow it." },
    Provider { id: "omp", title: "Oh My Pi", login: &[], hint: "Type /login, then follow it." },
];
pub fn provider(id: &str) -> Option<&'static Provider> { PROVIDERS.iter().find(|p| p.id == id) }
/// The keys a press sends, by name.
pub const KEYS: &[(&str, &str)] = &[("enter", "\r"), ("up", "\x1b[A"), ("down", "\x1b[B"), ("esc", "\x1b"), ("tab", "\t"), ("ctrl-c", "\x03")];
/// The terminal a provider's sign-in runs in on the machine asked: a quiet one (term/mod.rs `quiet`), whose bytes reach no client there, since
/// what it echoes may be a key; only `session` reads it, redacted.
pub fn key_of(provider: &str) -> String { format!("q:signin-{provider}") }
/// The vault name a key typed for a provider's sign-in is kept under on the machine asked (the hub masks every vault value everywhere).
pub fn vault_name(provider: &str) -> String { format!("hub.signin.{provider}") }
/// Wide enough that a sign-in link is one line (Claude's is a few hundred characters); `link_in` joins one that wraps all the same.
const COLS: u16 = 500;
const ROWS: u16 = 30;
/// The lines of a sign-in's screen sent back: its end, where the prompt is.
const LINES: usize = 12;
/// A typed line at most this long.
const TYPED_MAX: usize = 4096;
/// How long after typing/pasting a line into a remote sign-in terminal its Enter is sent:
/// as a separate PTY write, never in one go with the text (Claude Code's Ink TUI treats
/// a long code + `\r` in one write as pasted text and never submits).
const ENTER_AFTER: Duration = Duration::from_millis(150);

/// One line typed or pasted into a remote sign-in box: trims leading/trailing whitespace and newlines
/// (e.g. a pasted OAuth code or URL with a trailing `\r\n`), and refuses embedded newlines, NUL bytes, or overlong input.
pub fn clean_line(text: &str) -> Result<&str, &'static str> {
    if text.len() > TYPED_MAX { return Err("type one line") }
    let trimmed = text.trim();
    if trimmed.contains(['\r', '\n', '\0']) { return Err("type one line") }
    Ok(trimmed)
}

/// The PTY writes that submit `line` into a sign-in terminal: the text itself (as a bracketed paste
/// when the CLI enabled `?2004`, with ESC stripped), followed by `\r` as its own write so TUI prompts
/// like Claude Code's Ink input do not treat text + `\r` in one write as pasted text that never submits.
pub fn submit_writes(line: &str, bracketed_paste: bool) -> Vec<Vec<u8>> {
    if line.is_empty() { return vec![b"\r".to_vec()] }
    let payload = if bracketed_paste {
        let mut w = b"\x1b[200~".to_vec();
        w.extend(line.bytes().filter(|&b| b != 0x1b));
        w.extend_from_slice(b"\x1b[201~");
        w
    } else {
        line.as_bytes().to_vec()
    };
    vec![payload, b"\r".to_vec()]
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }

// ---- reading a sign-in's screen (pure) ----

fn is_box_border(c: char) -> bool {
    matches!(c, '─' | '━' | '│' | '┃' | '╭' | '╮' | '╰' | '╯' | '┌' | '┐' | '└' | '┘' | '═' | '║')
}
/// The sign-in link on a screen: the last https link, joined across lines where it filled a line to the edge (`cols`, allowing small TUI padding).
pub fn link_in(text: &str, cols: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = String::new();
    for (i, l) in lines.iter().enumerate() {
        let trimmed = l.trim_end();
        let Some(at) = trimmed.find("https://") else { continue };
        let indent = trimmed.chars().take_while(|c| *c == ' ').count();
        let mut u: String = trimmed[at..].chars().take_while(|c| !c.is_whitespace()).collect();
        let mut j = i;
        let mut cur_reached_end = at + u.len() >= trimmed.len();
        let margin = indent.min(4) + 4;
        // the link reached near the edge (exact wrap or TUI-padded wrap like agy's 1-col margin): join continuations
        while cur_reached_end && lines[j].trim_end().chars().count() >= cols.saturating_sub(margin) && j + 1 < lines.len() {
            let next_raw = lines[j + 1].trim_end();
            let rest = if indent > 0 && next_raw.starts_with(&" ".repeat(indent)) {
                &next_raw[indent..]
            } else {
                next_raw
            };
            if rest.is_empty() || rest.starts_with(char::is_whitespace) || rest.starts_with("https://") || rest.starts_with("http://") || rest.chars().next().is_some_and(is_box_border) {
                break
            }
            let more: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
            if more.is_empty() { break }
            u.push_str(&more);
            j += 1;
            cur_reached_end = more.len() >= rest.len();
            if next_raw.chars().count() < cols.saturating_sub(margin) { break }
        }
        let u = u.trim_end_matches(|c: char| matches!(c, '.' | ',' | ')' | ']' | '>' | '"' | '\'')).to_string();
        if u.len() > "https://".len() { found = u }
    }
    found.chars().take(4096).collect()
}
/// A device code on a screen: a word of capitals and digits in two or three groups joined by `-` ("ABCD-1234", "AB12-CD34-EF"), the last one shown.
pub fn code_in(text: &str) -> String {
    let mut found = String::new();
    for w in text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ':' | '(' | ')')) {
        let w = w.trim_end_matches(['.', ',']);
        let parts: Vec<&str> = w.split('-').collect();
        let ok = (2..=3).contains(&parts.len()) && parts.iter().all(|p| (3..=6).contains(&p.len()) && p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
            && w.chars().any(|c| c.is_ascii_uppercase()) && !w.starts_with("HTTP");
        if ok { found = w.to_string() }
    }
    found
}
/// The end of a screen: its last `n` lines that are not blank, each cut to a readable length (a link is shown on its own).
pub fn tail(text: &str, n: usize) -> Vec<String> {
    let ls: Vec<String> = text.lines().map(|l| l.trim_end()).filter(|l| !l.trim().is_empty()).map(|l| if l.chars().count() > 160 { format!("{}…", l.chars().take(159).collect::<String>()) } else { l.to_string() }).collect();
    ls[ls.len().saturating_sub(n)..].to_vec()
}
const HIDDEN: &str = "[hidden]";
/// Prefixes of the keys providers hand out: a word starting with one, and 8 or more key characters after it, is hidden.
const KEY_PREFIXES: &[&str] = &["sk-ant-", "sk-", "xai-", "ghp_", "gho_", "ghs_", "ghu_", "github_pat_", "glpat-", "AIza", "xoxb-", "xoxp-"];
fn key_char(c: char) -> bool { c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '/' | '.') }
fn run_char(c: char) -> bool { c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '/') }
/// A sign-in's screen with what may be a secret hidden before it leaves the machine: each line typed there (`typed`, 4 characters or more),
/// a key of a known shape, what follows `Bearer`, and any run of 32 or more key characters (base64, hex, a token of no known shape).
pub fn redact(text: &str, typed: &[String]) -> String {
    let mut t = text.to_string();
    for v in typed.iter().filter(|v| v.chars().count() >= 4) { t = t.replace(v.as_str(), HIDDEN) }
    let mut out = String::with_capacity(t.len());
    let cs: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        // a run of key characters, as a word
        if run_char(cs[i]) && (i == 0 || !key_char(cs[i - 1])) {
            let mut j = i; while j < cs.len() && key_char(cs[j]) { j += 1 }
            let w: String = cs[i..j].iter().collect();
            let known = KEY_PREFIXES.iter().any(|p| w.starts_with(p) && w.len() >= p.len() + 8);
            let long = w.split('.').any(|part| part.chars().count() >= 32);
            if known || long { out.push_str(HIDDEN) } else { out.push_str(&w) }
            i = j; continue
        }
        out.push(cs[i]); i += 1;
    }
    // Bearer <token>, whatever its shape
    let mut res = String::with_capacity(out.len()); let mut rest = out.as_str();
    while let Some(at) = rest.find("Bearer ") {
        res.push_str(&rest[..at + 7]); let after = &rest[at + 7..];
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        if end > 0 && &after[..end] != HIDDEN { res.push_str(HIDDEN) } else { res.push_str(&after[..end]) }
        rest = &after[end..];
    }
    res.push_str(rest);
    crate::settings::mask::mask(&res)
}
/// What a sign-in's terminal says, as the client draws it, redacted (`redact`). `state` is the terminal's ("running", "exited 0", "stopped").
/// The link is read from the screen as it is (a long sign-in link would be hidden as a run), with only the typed lines and the vault's values taken out.
pub fn session(text: &str, state: &str, running: bool, cols: usize, typed: &[String]) -> Value {
    let url = if running { let mut u = link_in(text, cols); for v in typed.iter().filter(|v| v.chars().count() >= 4) { if u.contains(v.as_str()) { u.clear() } } crate::settings::mask::mask(&u) } else { String::new() };
    let clean = redact(text, typed);
    json!({"state": state, "running": running, "url": url, "code": if running { code_in(&clean) } else { String::new() }, "lines": tail(&clean, LINES)})
}

/// The lines typed into each sign-in here (per home and provider, the newest few), so its screen never shows them back.
static TYPED: Mutex<Vec<(PathBuf, String, Vec<String>)>> = Mutex::new(Vec::new());
fn typed_of(hub: &Hub, prov: &str) -> Vec<String> { TYPED.lock().unwrap().iter().find(|(h, p, _)| *h == hub.cfg.home && p == prov).map(|x| x.2.clone()).unwrap_or_default() }
fn remember_typed(hub: &Hub, prov: &str, line: &str) {
    let mut g = TYPED.lock().unwrap();
    if !g.iter().any(|(h, p, _)| *h == hub.cfg.home && p == prov) { g.push((hub.cfg.home.clone(), prov.to_string(), vec![])) }
    let v = &mut g.iter_mut().find(|(h, p, _)| *h == hub.cfg.home && p == prov).unwrap().2;
    if !v.iter().any(|x| x == line) { v.push(line.to_string()) } while v.len() > 16 { v.remove(0); }
}

// ---- the machine asked ----

/// The checks of the machine asked, per home: (when, providers). Kept a minute: `--version` and `auth status` take a while.
static CHECKED: Mutex<Vec<(PathBuf, u64, Value)>> = Mutex::new(Vec::new());
const CHECK_FOR_MS: u64 = 60_000;
const TIMEOUT: Duration = Duration::from_secs(15);

async fn run(cmd: &std::path::Path, args: &[&str]) -> Option<(i32, String, String)> {
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Agent, cmd);
    c.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(TIMEOUT, c.output()).await.ok()?.ok()?;
    Some((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
}
/// One provider here: where its CLI is, its version, whether it is signed in and as whom (Claude and Codex say; the others cannot be asked).
async fn check_one(cli: &crate::agents::proc::Cli, p: &Provider) -> Value {
    use super::onboard::{claude_signed, codex_signed, probe_agy_signed, version_of};
    let Ok(path) = cli.resolve(p.id) else { return json!({"id": p.id, "path": ""}) };
    let version = run(&path, &["--version"]).await.filter(|r| r.0 == 0).map_or(String::new(), |r| version_of(&r.1));
    let (signed, who) = match p.id {
        "claude" => run(&path, &["auth", "status"]).await.map_or(("unknown", String::new()), |r| claude_signed(r.0, &r.1)),
        "codex" => (run(&path, &["login", "status"]).await.map_or("unknown", |r| codex_signed(r.0, &r.1, &r.2)), String::new()),
        "agy" => (probe_agy_signed(&path, cli.child_path().as_deref(), TIMEOUT).await, String::new()),
        _ => ("unknown", String::new()),
    };
    json!({"id": p.id, "path": path.to_string_lossy(), "version": version, "signed": signed, "who": who})
}
async fn checks(hub: &Arc<Hub>, fresh: bool) -> Value {
    let now = now_ms();
    if !fresh { if let Some(v) = CHECKED.lock().unwrap().iter().find(|(h, at, _)| *h == hub.cfg.home && now < at + CHECK_FOR_MS).map(|x| x.2.clone()) { return v } }
    let cli = crate::agents::proc::Cli::from_env();
    let v = Value::Array(futures_util::future::join_all(PROVIDERS.iter().map(|p| check_one(&cli, p))).await);
    let mut g = CHECKED.lock().unwrap(); g.retain(|(h, _, _)| *h != hub.cfg.home); g.push((hub.cfg.home.clone(), now, v.clone()));
    v
}
fn forget_checks(hub: &Hub) { CHECKED.lock().unwrap().retain(|(h, _, _)| *h != hub.cfg.home) }

/// Only send the structured handoff. Raw PTY lines can repeat a URL, a pasted
/// response or a wrapped token. Apply this on both sides for mixed-version pairs.
fn handoffs(mut data: Value) -> Value {
    for p in data.get_mut("providers").and_then(Value::as_array_mut).into_iter().flatten() {
        let id = s(p, "id");
        if !matches!(id, "claude" | "codex" | "agy") || !p["session"].is_object() { continue }
        let sess = &p["session"];
        let url = s(sess, "url");
        let blocked = sess["blocked"] == true || (!url.is_empty() && !super::signin_remote::provider_link(id, url));
        let active = !blocked && sess["running"] == true && !url.is_empty();
        let code = s(sess, "code");
        p["session"] = json!({
            "running": sess["running"] == true, "state": s(sess, "state"), "blocked": blocked,
            "url": if active { url } else { "" },
            "code": if active && id == "codex" && code.len() <= 20 && code_in(code) == code { code } else { "" },
            "lines": []
        });
    }
    data
}

/// The state of this machine for a client elsewhere: each provider with its check, its install and its sign-in's terminal; the Claude sync tokens here.
pub async fn state(hub: &Arc<Hub>, fresh: bool) -> Value {
    let found = checks(hub, fresh).await;
    let installs: Value = serde_json::from_str(s(&hub.info_now(), "onboard.installs")).unwrap_or(Value::Null);
    let terms = crate::term::get(hub);
    let mut providers = vec![];
    for p in PROVIDERS {
        let c = found.as_array().and_then(|a| a.iter().find(|x| s(x, "id") == p.id)).cloned().unwrap_or(json!({}));
        let typed = typed_of(hub, p.id);
        let sess = match &terms { Some(t) => t.screen(&key_of(p.id)).await.map(|(text, st, running, cols)| session(&text, &st, running, cols, &typed)), None => None };
        providers.push(json!({"id": p.id, "title": p.title, "hint": p.hint, "installed": !s(&c, "path").is_empty(), "version": s(&c, "version"), "signed": if s(&c, "signed").is_empty() { "unknown" } else { s(&c, "signed") },
            "who": s(&c, "who"), "installable": super::tools_install::plan(p.id, &hub.cfg.os, &hub.cfg.arch, false, false).map_or(false, |x| !matches!(x, super::tools_install::Plan::Link(_))),
            "install": installs.get(p.id).cloned().unwrap_or(Value::Null), "session": sess.unwrap_or(Value::Null)}));
    }
    let sync: Vec<Value> = match hub.accounts.get() {
        Some(m) => m.request(&json!({"op": "list"})).await["profiles"].as_array().into_iter().flatten().filter(|x| s(x, "kind") == super::accounts_io::SYNC)
            .map(|x| json!({"id": s(x, "id"), "label": s(x, "label"), "email": s(&x["identity"], "email"), "state": s(x, "state")})).collect(),
        None => vec![],
    };
    // Google for this machine's bots (google/): its own sign-in, a refresh token of its own, never one copied from the machine that asks
    if let Some(g) = google_of(hub) { providers.push(g.there().await) }
    handoffs(json!({"providers": providers, "sync": sync, "os": hub.cfg.os}))
}

/// The id of Google's row (not a CLI: the hub's own OAuth sign-in, google/mod.rs `there`).
pub const GOOGLE: &str = "google";
/// This hub's Google.
fn google_of(hub: &Arc<Hub>) -> Option<Arc<crate::google::Google>> { crate::google::of(hub) }
/// A provider the panel may act on: a CLI of PROVIDERS, or Google.
pub fn known(id: &str) -> bool { id == GOOGLE || provider(id).is_some() }

/// Whether `agy`'s startup screen is waiting on its login-method menu (`> 1. Google OAuth`), before the OAuth URL is shown.
pub fn agy_login_menu(text: &str) -> bool {
    let lower = text.to_lowercase();
    !lower.contains("https://") && lower.contains("google oauth") && (lower.contains("select login method") || lower.contains("navigate"))
}
type TokenStamp = (bool, Option<std::time::SystemTime>);
static AGY_START: Mutex<Vec<(PathBuf, TokenStamp)>> = Mutex::new(Vec::new());
fn agy_token_stamp_in(os: crate::plat::dirs::Os, home: &std::path::Path, env: crate::plat::dirs::Env) -> TokenStamp {
    let p = crate::agents::providers::agy_cli::token_file(home);
    let mut mtime = std::fs::metadata(&p).ok().and_then(|m| m.modified().ok());
    let mut has = std::fs::read_to_string(&p).ok().map_or(false, |t| crate::agents::providers::agy_cli::file_has_token(&t));
    // agy 1.5.22+ stores OAuth tokens in the OS keyring and writes/touches `credential-user-scope`
    for scope in crate::agents::providers::agy_cli::credential_scope_files_in(os, home, env) {
        if let Ok(meta) = std::fs::metadata(&scope) {
            if meta.is_file() && meta.len() > 0 {
                has = true;
                if let Ok(t) = meta.modified() {
                    if mtime.map_or(true, |prev| t > prev) { mtime = Some(t); }
                }
            }
        }
    }
    (has, mtime)
}
fn agy_token_stamp(home: &std::path::Path) -> TokenStamp {
    agy_token_stamp_in(crate::plat::dirs::OS, home, &crate::plat::dirs::process_env)
}
pub fn agy_token_updated(before: TokenStamp, now: TokenStamp) -> bool {
    now.0 && (!before.0 || now.1 != before.1)
}
fn agy_start_set(hub: &Hub, stamp: TokenStamp) {
    let mut g = AGY_START.lock().unwrap();
    g.retain(|(h, _)| *h != hub.cfg.home);
    g.push((hub.cfg.home.clone(), stamp));
}
fn agy_start_get(hub: &Hub) -> TokenStamp {
    AGY_START.lock().unwrap().iter().find(|(h, _)| *h == hub.cfg.home).map(|x| x.1).unwrap_or((false, None))
}

/// A press made on another machine, carried out here.
async fn act_here(hub: &Arc<Hub>, prov: &str, action: &str, text: &str) -> Result<(), String> {
    if crate::copy::on() { return Err(crate::copy::refusal("a sign-in")) }
    if prov == GOOGLE {
        let text = clean_line(text).map_err(|_| "paste one line".to_string())?;
        return google_of(hub).ok_or("Google is not running on that machine")?.there_act(action, text).await
    }
    let p = provider(prov).ok_or("not a provider Backplane signs in")?;
    let key = key_of(p.id);
    let terms = || crate::term::get(hub).ok_or_else(|| "terminals are not running on that machine".to_string());
    match action {
        "start" | "shell" => {
            let t = terms()?;
            let (prog, args): (String, Vec<String>) = if action == "shell" { (String::new(), vec![]) } else {
                let path = crate::agents::proc::Cli::from_env().resolve(p.id).map_err(|_| format!("{} is not installed there", p.title))?;
                // its link is shown on the machine that asked: no browser opens on this one (signin_remote.rs)
                super::signin_remote::quiet_login_for(p.id, &path.to_string_lossy(), &p.login.iter().map(|a| a.to_string()).collect::<Vec<_>>(), cfg!(unix))
            };
            if action == "start" && p.id == "agy" {
                let user_home = PathBuf::from(crate::plat::dirs::home_or_empty());
                let before = agy_token_stamp(&user_home);
                agy_start_set(hub, before);
                // agy enters its interactive chat TUI after saving the token instead of exiting;
                // watch for token file updates right from start so completing sign-in via either the
                // inline terminal or the OAuth code box closes the sign-in PTY and flips status to signed in.
                let (h, t2, k2) = (hub.clone(), t.clone(), key.clone());
                tokio::spawn(async move {
                    for _ in 0..900 {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                        let Some((_, _, running, _)) = t2.screen(&k2).await else { break };
                        if !running { break }
                        if agy_token_updated(before, agy_token_stamp(&user_home)) {
                            t2.kill(&k2).await;
                            forget_checks(&h);
                            break;
                        }
                    }
                });
            }
            let cwd = hub.cfg.home.to_string_lossy().into_owned();
            t.run_alone(&key, &format!("Sign in to {}", p.title), &cwd, &prog, &args, COLS, ROWS).await?;
            // agy starts on a "Select login method: > 1. Google OAuth" menu after ~1.4s of terminal capability probes;
            // automatically press Enter once the menu appears and wait briefly for the OAuth URL so the client gets the link directly.
            if action == "start" && p.id == "agy" {
                let mut sent_enter = false;
                for _ in 0..50 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let Some((screen_text, _, running, cols)) = t.screen(&key).await else { break };
                    if !running || !link_in(&screen_text, cols).is_empty() { break }
                    if !sent_enter && agy_login_menu(&screen_text) {
                        let _ = t.input(&key, b"\r".to_vec()).await;
                        sent_enter = true;
                        break;
                    }
                }
                if sent_enter {
                    for _ in 0..40 {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let Some((screen_text, _, running, cols)) = t.screen(&key).await else { break };
                        if !running || !link_in(&screen_text, cols).is_empty() { break }
                    }
                }
            }
            Ok(())
        }
        // a line typed, or a key: the key is kept in this machine's vault first (so every mask here covers it) and typed from there
        "keys" | "secret" => {
            let clean = clean_line(text).map_err(str::to_string)?;
            let t = terms()?;
            let line = if action == "secret" {
                if clean.is_empty() { return Err("paste the key first".into()) }
                let (name, v) = (vault_name(p.id), clean.to_string());
                let purpose = format!("{} sign-in, typed from another of your machines", p.title);
                let r = { let (n, v) = (name.clone(), v.clone()); tokio::task::spawn_blocking(move || crate::settings::vault::own_put(&n, &v, &purpose)).await.unwrap_or_else(|_| "fail".into()) };
                if r.starts_with("fail") { return Err("the key could not be kept in that machine's vault (is it locked?)".into()) }
                crate::settings::vault::own_get(&name).ok_or("the key could not be read back from that machine's vault")?
            } else { clean.to_string() };
            remember_typed(hub, p.id, line.trim());
            let writes = submit_writes(&line, t.bpaste(&key).await);
            for (i, w) in writes.into_iter().enumerate() {
                if i > 0 { tokio::time::sleep(ENTER_AFTER).await; }
                if !t.input(&key, w).await { return Err("that sign-in is not running".into()) }
            }
            // agy enters its interactive chat TUI after saving the token instead of exiting; stop the sign-in PTY once the token file updates.
            if p.id == "agy" && action == "keys" {
                let before = agy_start_get(hub);
                let user_home = PathBuf::from(crate::plat::dirs::home_or_empty());
                let (h, t2, k2) = (hub.clone(), t.clone(), key.clone());
                tokio::spawn(async move {
                    for _ in 0..75 {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                        let Some((_, _, running, _)) = t2.screen(&k2).await else { break };
                        if !running { break }
                        if agy_token_updated(before, agy_token_stamp(&user_home)) {
                            t2.kill(&k2).await;
                            forget_checks(&h);
                            break;
                        }
                    }
                });
            }
            Ok(())
        }
        "key" => {
            let k = KEYS.iter().find(|(n, _)| *n == text).ok_or("not a key")?;
            if terms()?.input(&key, k.1.as_bytes().to_vec()).await { Ok(()) } else { Err("that sign-in is not running".into()) }
        }
        "stop" => { terms()?.kill(&key).await; forget_checks(hub); Ok(()) }
        "check" => { forget_checks(hub); super::models_probe::refresh_soon(hub); Ok(()) }
        "install" => {
            let checks: Value = hub.setting("onboard.checks").await.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            super::tools_install::start(hub, p.id, checks["winget"] == true, checks["node"] == true, |h| Box::pin(async move { forget_checks(&h) })).await.map(|_| ())
        }
        _ => Err("action: start, shell, keys, secret, key, stop, install or check".into()),
    }
}

/// `signin.state` and `signin.act` from one of the owner's machines (net/rpc.rs checked `link`).
pub async fn serve(hub: &Arc<Hub>, _link: &str, m: &str, p: &Value) -> Value {
    match m {
        "signin.state" => json!({"t":"reply","ok":true,"result": state(hub, p["fresh"] == true).await}),
        "signin.act" => match act_here(hub, s(p, "provider"), s(p, "action"), s(p, "text")).await {
            // a sign-in just started prints its link within a moment: the answer waits for it a little (agy already waited for its menu + URL)
            Ok(()) => { if s(p, "action") == "start" && !matches!(s(p, "provider"), GOOGLE | "agy") { tokio::time::sleep(Duration::from_millis(1200)).await } json!({"t":"reply","ok":true,"result": state(hub, s(p, "action") == "check").await}) }
            Err(e) => json!({"t":"reply","ok":false,"error": e}),
        },
        _ => json!({"t":"reply","ok":false,"error":"not a sign-in request"}),
    }
}

// ---- the machine asking ----

/// The panel open here: the machine (link and name), its last answer, what went wrong, and the Claude sync token being made here.
#[derive(Default, Clone)]
struct Panel { link: String, name: String, data: Value, error: String, at: u64, sync: String, sync_error: String, polling: bool, keymode: Vec<String> }
static PANELS: Mutex<Vec<(PathBuf, Panel)>> = Mutex::new(Vec::new());
fn panel(hub: &Hub) -> Panel { PANELS.lock().unwrap().iter().find(|(h, _)| *h == hub.cfg.home).map(|x| x.1.clone()).unwrap_or_default() }
fn put(hub: &Hub, f: impl FnOnce(&mut Panel)) -> Panel {
    let mut g = PANELS.lock().unwrap();
    if !g.iter().any(|(h, _)| *h == hub.cfg.home) { g.push((hub.cfg.home.clone(), Panel::default())) }
    let p = &mut g.iter_mut().find(|(h, _)| *h == hub.cfg.home).unwrap().1; f(p); p.clone()
}
/// Restore an open panel from persisted `signin.there` info (e.g. after a hub restart where `PANELS` is empty).
fn panel_from_info(info: &Value) -> Option<Panel> {
    let raw = info.get("signin.there").and_then(Value::as_str)?;
    let v: Value = serde_json::from_str(raw).ok()?;
    let link = s(&v, "link").to_string();
    if link.is_empty() { return None }
    Some(Panel {
        link,
        name: s(&v, "name").to_string(),
        data: v.get("data").cloned().unwrap_or(Value::Null),
        error: s(&v, "error").to_string(),
        at: v.get("at").and_then(Value::as_u64).unwrap_or(0),
        sync: s(&v["local"], "making").to_string(),
        sync_error: s(&v, "syncError").to_string(),
        polling: false,
        keymode: v["keymode"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect(),
    })
}
fn hydrate(hub: &Hub) -> Panel {
    let cur = panel(hub);
    if !cur.link.is_empty() { return cur }
    let Some(restored) = panel_from_info(&hub.info_now()) else { return cur };
    put(hub, |x| if x.link.is_empty() {
        let polling = x.polling;
        *x = Panel { polling, ..restored };
    })
}
/// Refresh an already-open sign-in panel in the background (including one restored from persisted `signin.there` after a hub restart).
pub fn refresh_open_soon(hub: &Arc<Hub>) {
    let p = hydrate(hub);
    if p.link.is_empty() { return }
    let hub = hub.clone();
    tokio::spawn(async move { refresh(&hub, true).await; poll(&hub); });
}

/// What a far answer from machine `name` means: the result, or the words for why there is none. Only a hub from before sign-in there means
/// "update it": it answers 501, or 403 with the generic far path's "not something this machine shares" (it does not know `signin.*`). Any other
/// refusal is about access and says so: not counted as the owner's (sync off, not approved), a copy, a signature it did not take.
pub fn answer(name: &str, code: u16, text: &str) -> Result<Value, String> {
    let body = text.trim();
    match code {
        0 => Err("that machine is away".into()),
        200 => { let v: Value = serde_json::from_str(text).map_err(|_| "that machine answered something unreadable".to_string())?;
            if v["ok"] == true { Ok(v["result"].clone()) } else { let e = s(&v, "error"); Err(if e.is_empty() { "that machine refused".into() } else { e.to_string() }) } }
        501 => Err(crate::net::rpc::OLDER.into()),
        403 if body == "not something this machine shares" => Err(crate::net::rpc::OLDER.into()),
        403 if body.contains("copied log") => Err(format!("{name} refused: it runs on a copy of a log and takes no requests")),
        403 => Err(format!("{name} refused: it does not count this computer as yours (check Settings, Machines on it)")),
        401 => Err(format!("{name} refused this computer's signature (pair them again in Settings, Machines)")),
        _ => Err(format!("that machine did not take it ({code})")),
    }
}
async fn ask(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Result<Value, String> {
    let name = hub.far_machines().into_iter().find(|(id, _, _)| id == link).map_or_else(|| "that machine".to_string(), |x| x.1);
    let (code, text) = hub.far_raw(link, m, p).await; answer(&name, code, &text)
}

/// This machine's Claude sync tokens, and the sign-in of the one being made here (accounts_phone.rs words it).
async fn local(hub: &Arc<Hub>, making: &str) -> Value {
    let Some(m) = hub.accounts.get().cloned() else { return json!({"sync": [], "attempt": null}) };
    let snap = m.request(&json!({"op": "list"})).await;
    let sync: Vec<Value> = snap["profiles"].as_array().into_iter().flatten().filter(|x| s(x, "kind") == super::accounts_io::SYNC)
        .map(|x| json!({"id": s(x, "id"), "label": s(x, "label"), "email": s(&x["identity"], "email"), "state": s(x, "state")})).collect();
    let attempt = if making.is_empty() { Value::Null } else { snap["attempts"].as_array().and_then(|a| a.iter().filter(|x| s(x, "profile") == making).last()).map_or(Value::Null, |a| super::accounts_phone::signin(a, "claude")) };
    json!({"sync": sync, "attempt": attempt, "making": making})
}
async fn publish(hub: &Arc<Hub>) {
    let p = panel(hub);
    let v = if p.link.is_empty() { Value::Null } else { json!({"link": p.link, "name": p.name, "data": handoffs(p.data), "error": p.error, "at": p.at, "syncError":p.sync_error,"local": local(hub, &p.sync).await, "keymode": p.keymode}) };
    hub.set_info("signin.there", &v.to_string()).await;
}
// ---- every machine's summary (Settings, Machines' set-up checklist) ----
// What each of the owner's linked machines last said of its agents, kept apart from the open panel: the Machines page says "Signed in: Claude.
// Not signed in yet: Codex." on a machine's row before anyone opens its panel. Asked when the page is opened and when the panel reads that
// machine; an answer is good for SUMMARY_FOR_S. The info `signin.summary` is `{<link>: {at, error, providers: [{id, title, installed, signed}]}}`.
static SUMMARIES: Mutex<Vec<(PathBuf, String, Value)>> = Mutex::new(Vec::new());
static SUMMARIZING: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());
const SUMMARY_FOR_S: u64 = 120;
const SUMMARY_TRIES: u32 = 6;
/// A machine's answer cut down to what the checklist says: no session, no link, no code, no account name.
pub fn summary_of(data: &Value, error: &str, at: u64) -> Value {
    let providers: Vec<Value> = data["providers"].as_array().into_iter().flatten().filter(|p| s(p, "kind") != GOOGLE)
        .map(|p| json!({"id": s(p, "id"), "title": s(p, "title"), "installed": p["installed"] == true, "signed": s(p, "signed")})).collect();
    let synced = data["sync"].as_array().map_or(false, |a| a.iter().any(|x| s(x, "state") == "connected"));
    json!({"at": at, "error": error, "known": data["providers"].is_array(), "providers": providers, "synced": synced})
}
fn keep_summary(hub: &Hub, link: &str, v: Value) {
    let mut g = SUMMARIES.lock().unwrap();
    // an error keeps the last good answer's providers: a machine that is away for a minute does not lose its ticks
    let v = match g.iter().find(|(h, l, _)| *h == hub.cfg.home && l == link) { Some((_, _, old)) if v["known"] != true && old["known"] == true => { let mut o = old.clone(); o["error"] = v["error"].clone(); o["at"] = v["at"].clone(); o } _ => v };
    g.retain(|(h, l, _)| !(*h == hub.cfg.home && l == link)); g.push((hub.cfg.home.clone(), link.to_string(), v));
}
async fn publish_summaries(hub: &Arc<Hub>) {
    let live: Vec<String> = hub.far_machines().into_iter().map(|x| x.0).collect();
    let mut m: serde_json::Map<String, Value> = { let mut g = SUMMARIES.lock().unwrap(); g.retain(|(h, l, _)| *h != hub.cfg.home || live.contains(l)); g.iter().filter(|(h, _, _)| *h == hub.cfg.home).map(|(_, l, v)| (l.clone(), v.clone())).collect() };
    // the provider the uberbot runs on (`@uber`): the one a machine must be signed in to before the uberbot can move there
    m.insert("@uber".into(), json!(crate::net::homemove::uber_provider(hub).await));
    hub.set_info("signin.summary", &Value::Object(m).to_string()).await;
}
/// Ask every linked machine of the owner's whose summary is old (or all of them, `fresh`) what is installed and signed in there. Returns at once.
pub fn summarize_soon(hub: &Arc<Hub>, fresh: bool) { summarize(hub, fresh, false); let hub = hub.clone(); tokio::spawn(async move { publish_summaries(&hub).await }); }
/// The same for the machines never asked yet (one just paired): the finder's pass calls it, so a new machine's set-up list fills by itself.
pub fn summarize_new(hub: &Arc<Hub>) { summarize(hub, false, true) }
fn summarize(hub: &Arc<Hub>, fresh: bool, only_new: bool) {
    let now = now_ms() / 1000;
    for (link, _, _) in hub.far_machines() {
        let (have, young) = { let g = SUMMARIES.lock().unwrap(); let x = g.iter().find(|(h, l, _)| *h == hub.cfg.home && *l == link); (x.is_some(), x.map_or(false, |(_, _, v)| now < v["at"].as_u64().unwrap_or(0) + SUMMARY_FOR_S)) };
        if (only_new && have) || (young && !fresh) { continue }
        { let mut g = SUMMARIZING.lock().unwrap(); if g.iter().any(|(h, l)| *h == hub.cfg.home && *l == link) { continue } g.push((hub.cfg.home.clone(), link.clone())); }
        let hub = hub.clone();
        tokio::spawn(async move {
            // a machine just paired refuses for its first seconds (it has not yet counted this computer as the owner's), and one waking up
            // is away for a few: asked again before the page says it could not be asked
            let mut r = ask(&hub, &link, "signin.state", &json!({"fresh": fresh})).await;
            for _ in 0..SUMMARY_TRIES { if r.is_ok() { break } tokio::time::sleep(Duration::from_secs(4)).await; r = ask(&hub, &link, "signin.state", &json!({"fresh": fresh})).await; }
            let at = now_ms() / 1000;
            keep_summary(&hub, &link, match &r { Ok(d) => summary_of(d, "", at), Err(e) => summary_of(&Value::Null, e, at) });
            SUMMARIZING.lock().unwrap().retain(|(h, l)| !(*h == hub.cfg.home && *l == link));
            publish_summaries(&hub).await;
            if r.is_ok() {
                crate::net::homemove::recheck_preflight_soon(&hub, &link);
            }
        });
    }
}

/// Whether anything shown runs (a sign-in there, an install there, the sync token's sign-in here): then the panel is asked again soon.
pub fn busy(info: &Value) -> bool {
    let running = info["data"]["providers"].as_array().into_iter().flatten().any(|p| p["session"]["running"] == true || s(&p["install"], "state") == "running");
    // the sync token's sign-in is done but its check here has not said connected yet: still busy, or a page in between says "Make a sync token"
    let making = s(&info["local"], "making");
    let checking = info["local"]["attempt"]["done"] == true && info["local"]["sync"].as_array().into_iter().flatten().any(|x| s(x, "id") == making && s(x, "state") != "connected");
    let delivering = !s(info,"link").is_empty() && s(info,"error").is_empty() && !making.is_empty()
        && info["local"]["sync"].as_array().into_iter().flatten().any(|x| s(x,"id") == making && s(x,"state") == "connected")
        && !info["data"]["sync"].as_array().into_iter().flatten().any(|x| s(x,"id") == making);
    running || info["local"]["attempt"]["busy"] == true || checking || delivering
}
/// Whether something that ran in `before` (a sign-in, an install) has ended in `after`: its end changes who is signed in, which the answer
/// read with the minute's cached checks does not say yet.
pub fn ended(before: &Value, after: &Value) -> bool {
    let ran = |d: &Value, id: &str| d["providers"].as_array().into_iter().flatten().find(|p| s(p, "id") == id).map_or(false, |p| p["session"]["running"] == true || s(&p["install"], "state") == "running");
    before["providers"].as_array().into_iter().flatten().any(|p| ran(before, s(p, "id")) && !ran(after, s(p, "id")))
}
/// The machine's answer, made whole: when something that ran has just ended, it is asked again with fresh checks before anyone is shown it,
/// so no page says "not busy" with the status from before the run.
async fn settled(hub: &Arc<Hub>, link: &str, before: &Value, r: Result<Value, String>) -> Result<Value, String> {
    match r { Ok(d) if ended(before, &d) => ask(hub, link, "signin.state", &json!({"fresh": true})).await.or(Ok(d)), r => r }
}
async fn refresh(hub: &Arc<Hub>, fresh: bool) {
    let p = panel(hub); if p.link.is_empty() { return }
    let r = ask(hub, &p.link, "signin.state", &json!({"fresh": fresh})).await;
    let r = settled(hub, &p.link, &p.data, r).await;
    if let Ok(d) = &r { keep_summary(hub, &p.link, summary_of(d, "", now_ms() / 1000)); publish_summaries(hub).await; }
    put(hub, |x| if x.link == p.link { match r { Ok(d) => { x.data = d; x.error.clear(); x.at = now_ms() / 1000 } Err(e) => x.error = e } });
    publish(hub).await;
}
/// Asked again every 2 s while something runs, then once more (fresh: a sign-in that ended changes who is signed in), then left.
fn poll(hub: &Arc<Hub>) {
    if put(hub, |_| {}).polling { return }
    put(hub, |x| x.polling = true);
    let h = Arc::downgrade(hub);
    tokio::spawn(async move {
        let mut was = true;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let Some(hub) = h.upgrade() else { return };
            let open = !panel(&hub).link.is_empty();
            let now: Value = serde_json::from_str(s(&hub.info_now(), "signin.there")).unwrap_or(Value::Null);
            let b = open && busy(&now);
            if !b { if was && open { refresh(&hub, true).await; let again: Value = serde_json::from_str(s(&hub.info_now(), "signin.there")).unwrap_or(Value::Null); if busy(&again) { continue } } put(&hub, |x| x.polling = false); return }
            was = b; refresh(&hub, false).await;
        }
    });
}

/// A masked box's Send (`secret-save`, its value packed `@signin\u{1f}<link>\u{1f}<provider>`, `@signin-key\u{1f}...` or `@signin-sync`): the typed
/// text is in `fields` only, for this one request; it is never a draft, never in the panel's state and never in an error.
pub fn is_save(value: &str) -> bool { value == "@signin-sync" || value.starts_with("@signin\u{1f}") || value.starts_with("@signin-key\u{1f}") }
pub async fn save(hub: &Arc<Hub>, value: &str, fields: &Value) -> Result<Value, String> {
    if value == "@signin-sync" { return act(hub, "machine-signin-sync-code", "", fields).await }
    if let Some(v) = value.strip_prefix("@signin-key\u{1f}") { return act(hub, "machine-signin-secret", v, fields).await }
    act(hub, "machine-signin-keys", value.strip_prefix("@signin\u{1f}").unwrap_or(""), fields).await
}

fn parts(value: &str) -> (String, String, String) { let mut i = value.split('\u{1f}'); (i.next().unwrap_or("").into(), i.next().unwrap_or("").into(), i.next().unwrap_or("").into()) }

/// A press on the panel (`machine-signin*`, through `machines.page.act`). `fields` carries `sikeys` (a line to type there) and `sicode` (the sync token's code).
pub async fn act(hub: &Arc<Hub>, action: &str, value: &str, fields: &Value) -> Result<Value, String> {
    let (link, prov, extra) = parts(value);
    match action {
        "machine-signin-open" => {
            let Some((id, name, _)) = hub.far_machines().into_iter().find(|(id, _, _)| *id == link) else { return Err("that machine is not linked".into()) };
            put(hub, |x| { if x.link != id { *x = Panel { polling: x.polling, ..Panel::default() } } x.link = id.clone(); x.name = name.clone(); x.error.clear() });
            publish(hub).await; refresh(hub, true).await; poll(hub); Ok(json!({}))
        }
        "machine-signin-close" => { put(hub, |x| { let polling = x.polling; *x = Panel { polling, ..Panel::default() } }); publish(hub).await; Ok(json!({})) }
        // the Claude sync token, made here: one approval in the browser, then it reaches every linked machine (accounts_sync.rs)
        "machine-signin-sync" => {
            hydrate(hub);
            let target = panel(hub).link;
            let result = async {
                let m = hub.accounts.get().cloned().ok_or("Accounts are unavailable on this computer".to_string())?;
                let before = m.request(&json!({"op":"list"})).await;
                let label = super::accounts_phone::new_sync_label(&before, "");
                let r = m.request(&json!({"op":"add","provider":"claude","label":label,"kind":super::accounts_io::SYNC,"start":true})).await;
                if s(&r,"made").is_empty() || !s(&r,"error").is_empty() { return Err("Claude sync sign-in could not start. Check Accounts on this computer and try again.".into()); }
                Ok(s(&r,"made").to_owned())
            }.await;
            put(hub, |x| if x.link == target { match &result {
                Ok(id) => { x.sync.clone_from(id); x.sync_error.clear(); },
                Err(error) => x.sync_error.clone_from(error),
            } });
            publish(hub).await;
            result?; poll(hub); Ok(json!({}))
        }
        // "This is a key": the box's next Send keeps the line in that machine's vault and types it from there
        "machine-signin-keymode" => { hydrate(hub); put(hub, |x| if x.keymode.contains(&prov) { x.keymode.retain(|k| *k != prov) } else { x.keymode.push(prov.clone()) }); publish(hub).await; Ok(json!({})) }
        "machine-signin-sync-code" | "machine-signin-sync-cancel" => {
            hydrate(hub);
            let m = hub.accounts.get().cloned().ok_or("accounts are not running here")?;
            let id = panel(hub).sync; if id.is_empty() { return Err("no sync token is being made".into()) }
            let snap = m.request(&json!({"op": "list"})).await;
            let att = snap["attempts"].as_array().and_then(|a| a.iter().filter(|x| s(x, "profile") == id).last()).map(|x| s(x, "id").to_string()).unwrap_or_default();
            let q = if action.ends_with("code") { json!({"op": "respond", "profile": id, "attempt": att, "code": s(fields, "sicode").trim()}) } else { json!({"op": "cancel", "profile": id, "attempt": att}) };
            let r = m.request(&q).await;
            put(hub, |x| x.error = s(&r, "error").to_string()); publish(hub).await; poll(hub);
            if !s(&r, "error").is_empty() { return Err(s(&r, "error").into()) } Ok(json!({}))
        }
        "machine-signin" | "machine-signin-shell" | "machine-signin-keys" | "machine-signin-secret" | "machine-signin-key" | "machine-signin-stop" | "machine-signin-install" | "machine-signin-check" => {
            if link.is_empty() || !known(&prov) { return Err("which machine and which agent?".into()) }
            let (a, text) = match action {
                // Google sends the browser back to a loopback address: this hub's own, so a browser on this machine lands here and the address is relayed (`relay`)
                "machine-signin" if prov == GOOGLE => ("start", google_of(hub).map(|g| g.own_redirect()).unwrap_or_default()),
                "machine-signin" => ("start", String::new()), "machine-signin-shell" => ("shell", String::new()), "machine-signin-stop" => ("stop", String::new()),
                "machine-signin-install" => ("install", String::new()), "machine-signin-check" => ("check", String::new()),
                "machine-signin-key" => ("key", extra), "machine-signin-secret" => ("secret", s(fields, "sikeys").trim().to_string()), _ => ("keys", s(fields, "sikeys").trim().to_string()),
            };
            let before = hydrate(hub).data;
            let r = ask(hub, &link, "signin.act", &json!({"provider": prov, "action": a, "text": text})).await;
            let r = settled(hub, &link, &before, r).await;
            if prov == GOOGLE && a == "start" { if let Ok(d) = &r { relay_note(hub, &link, d) } }
            if let Ok(d) = &r { keep_summary(hub, &link, summary_of(d, "", now_ms() / 1000)); publish_summaries(hub).await; }
            let name = hub.far_machines().into_iter().find(|(id, _, _)| *id == link).map(|x| x.1);
            put(hub, |x| if x.link.is_empty() || x.link == link {
                if x.link.is_empty() { x.link = link.clone(); }
                if x.name.is_empty() { if let Some(n) = &name { x.name = n.clone(); } }
                match &r { Ok(d) => { x.data = d.clone(); x.error.clear(); x.at = now_ms() / 1000 } Err(e) => x.error = e.clone() }
            });
            publish(hub).await; poll(hub);
            r.map(|_| json!({}))
        }
        _ => Err("not a sign-in press".into()),
    }
}

// ---- Google's way back (the machine asking) ----
// Google sends the browser to a loopback address, which is the machine the browser runs on, never the machine being signed in. A sign-in started
// there from here names this hub's own `/oauth/google` as that address; when the browser lands on it, the state is one this hub relayed, and the
// whole address goes to the machine that waits for it, over the signed far link. That machine checks the state and PKCE and keeps its own refresh
// token; this hub keeps nothing of it. A browser on yet another device (a phone) never lands here: the person pastes the address in the panel.

/// How long a relayed sign-in is remembered (as long as the machine there waits for its browser).
const RELAY_S: u64 = 900;
/// (home, state, link, when)
static RELAYS: Mutex<Vec<(PathBuf, String, String, u64)>> = Mutex::new(Vec::new());
/// The `state` of the Google sign-in waiting in a machine's answer ("" when none waits).
pub fn google_state(data: &Value) -> String {
    let url = data["providers"].as_array().into_iter().flatten().find(|p| s(p, "id") == GOOGLE).filter(|p| p["session"]["running"] == true).map(|p| s(&p["session"], "url").to_string()).unwrap_or_default();
    crate::google::oauth::param(crate::google::oauth::query(&url), "state")
}
fn relay_put(home: &std::path::Path, state: &str, link: &str, now: u64) {
    if state.is_empty() || link.is_empty() { return }
    let mut g = RELAYS.lock().unwrap();
    g.retain(|(h, st, _, at)| now < at + RELAY_S && !(h == home && st == state));
    g.push((home.to_path_buf(), state.to_string(), link.to_string(), now)); if g.len() > 32 { g.remove(0); }
}
/// The machine a state was relayed for, once: a second landing with the same state finds nothing.
fn relay_take(home: &std::path::Path, state: &str, now: u64) -> Option<String> {
    if state.is_empty() { return None }
    let mut g = RELAYS.lock().unwrap();
    let at = g.iter().position(|(h, st, _, t)| h == home && st == state && now < t + RELAY_S)?;
    Some(g.remove(at).2)
}
fn relay_note(hub: &Hub, link: &str, data: &Value) { relay_put(&hub.cfg.home, &google_state(data), link, now_ms() / 1000) }
/// The browser came back to this hub with a state it relayed: the address is sent to the machine that started the sign-in. None: not one of ours.
/// Some(Ok(name)): signed in on `name`; Some(Err): why not.
pub async fn relay(hub: &Arc<Hub>, state: &str, address: &str) -> Option<Result<String, String>> {
    let link = relay_take(&hub.cfg.home, state, now_ms() / 1000)?;
    let name = hub.far_machines().into_iter().find(|(id, _, _)| *id == link).map_or_else(|| "that machine".to_string(), |x| x.1);
    let r = ask(hub, &link, "signin.act", &json!({"provider": GOOGLE, "action": "keys", "text": address})).await;
    put(hub, |x| if x.link == link { match &r { Ok(d) => { x.data = d.clone(); x.error.clear(); x.at = now_ms() / 1000 } Err(e) => x.error = e.clone() } });
    publish(hub).await;
    Some(r.map(|_| name))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_google_sign_in_started_there_is_relayed_once_to_the_machine_that_waits() {
        let home = std::path::Path::new("/tmp/relay-home-a");
        let data = json!({"providers":[{"id":"claude","session":{"running":true,"url":"https://claude.ai/oauth?state=CL"}},
            {"id":"google","session":{"running":true,"url":"https://accounts.google.com/o/oauth2/v2/auth?client_id=c&state=N0nce.aGk&access_type=offline"}}]});
        assert_eq!(google_state(&data), "N0nce.aGk", "Google's own state, not another provider's link");
        assert_eq!(google_state(&json!({"providers":[{"id":"google","session":{"running":false,"url":"https://x/?state=old"}}]})), "", "nothing waits");
        relay_put(home, &google_state(&data), "p1", 1000);
        assert_eq!(relay_take(std::path::Path::new("/tmp/relay-home-b"), "N0nce.aGk", 1001), None, "another hub's home relays nothing of it");
        assert_eq!(relay_take(home, "other", 1001), None); assert_eq!(relay_take(home, "", 1001), None);
        assert_eq!(relay_take(home, "N0nce.aGk", 1001).as_deref(), Some("p1"));
        assert_eq!(relay_take(home, "N0nce.aGk", 1002), None, "once");
        relay_put(home, "late", "p1", 1000); assert_eq!(relay_take(home, "late", 1000 + RELAY_S), None, "a sign-in that waited too long");
        relay_put(home, "", "p1", 1000); relay_put(home, "s", "", 1000); assert_eq!(relay_take(home, "s", 1001), None, "no state or no machine: nothing kept");
    }
    #[test] fn google_is_a_provider_of_the_panel_beside_the_clis() { assert!(known("google") && known("claude") && known("codex") && !known("nope") && provider("google").is_none()); }
    #[test] fn a_link_is_found_whole_even_when_it_wraps() {
        let screen = "Browser didn't open? Use the url below to sign in:\n\nhttps://claude.com/cai/oauth/authorize?code=true&client_id=abc&state=XYZ\n\nPaste code here if prompted >";
        assert_eq!(link_in(screen, 500), "https://claude.com/cai/oauth/authorize?code=true&client_id=abc&state=XYZ");
        let wrapped = "Visit https://auth.example.com/abcdefgh\nijklmnop and sign in."; // 39 columns, the link filling the first line to its edge
        assert_eq!(link_in(wrapped, 39), "https://auth.example.com/abcdefghijklmnop");
        assert_eq!(link_in("Visit https://a.example.com/x.\nnext", 80), "https://a.example.com/x", "the full stop after it is not the link's");
        assert_eq!(link_in("nothing to open", 80), "");
        // agy's TUI wraps its Google OAuth URL inside a 1-space-padded box just under `cols`
        let pad_url_1 = format!(" https://accounts.google.com/o/oauth2/auth?{}userinf", "a".repeat(448));
        let agy_screen = format!("Open the URL below in your browser:\n {}\n{pad_url_1}\n o.profile+openid&state=ST123\n {}\nAfter authenticating, copy the code displayed in the browser and paste it below:", "─".repeat(498), "─".repeat(498));
        let got = link_in(&agy_screen, 500);
        assert!(got.starts_with("https://accounts.google.com/o/oauth2/auth?") && got.ends_with("userinfo.profile+openid&state=ST123"), "{got}");
        let agy_sess = session(&agy_screen, "running", true, 500, &[]);
        assert_eq!(agy_sess["url"].as_str().unwrap(), got);
        assert_eq!(agy_sess["code"].as_str().unwrap(), "", "agy uses paste-code OAuth, not a device code");
    }
    #[test] fn a_device_code_is_told_from_other_words() {
        let codex = "Welcome to Codex [v0.171.0]\nOpenAI's command-line coding agent\n\nFollow these steps to sign in with ChatGPT using device code authorization:\n\n1. Open this link in your browser and sign in to your account\n   https://auth.openai.com/codex/device\n\n2. Enter this one-time code (expires in 15 minutes)\n   OOCR-D14Y8\n\nContinue only if you started this login in Codex.\n";
        assert_eq!(link_in(codex, 500), "https://auth.openai.com/codex/device");
        assert_eq!(code_in(codex), "OOCR-D14Y8");
        let sess = session(codex, "running", true, 500, &[]);
        assert_eq!((sess["url"].as_str().unwrap(), sess["code"].as_str().unwrap()), ("https://auth.openai.com/codex/device", "OOCR-D14Y8"));
        assert_eq!(code_in("Your code: WDJB-MJHT."), "WDJB-MJHT");
        assert_eq!(code_in("HTTP-200 and x-ray and 2026-11-11"), "", "a date or a word with lower case is no code");
        assert_eq!(code_in("no code at all"), "");
    }
    #[test] fn a_session_shows_its_link_and_code_only_while_it_runs() {
        let t = "Open https://auth.openai.com/codex/device\nEnter ABCD-EFGH";
        let on = session(t, "running", true, 500, &[]); assert_eq!((on["url"].as_str().unwrap(), on["code"].as_str().unwrap()), ("https://auth.openai.com/codex/device", "ABCD-EFGH"));
        let off = session(t, "exited 0", false, 500, &[]); assert_eq!((off["url"].as_str().unwrap(), off["code"].as_str().unwrap(), off["state"].as_str().unwrap()), ("", "", "exited 0"));
        assert_eq!(off["lines"].as_array().unwrap().len(), 2);
    }
    #[test] fn what_may_be_a_secret_never_leaves_the_screen() {
        let keys = ["sk-ant-api03-abcdefghijklmnopqrstuv", "sk-proj-ABCDEFGH12345678", "xai-0123456789abcdef", "ghp_ABCDEFGHIJKLMNOP1234", "gho_abcdefgh1234", "AIzaSyA-1234567890abcdefgh"];
        for k in keys { let r = redact(&format!("Your key {k} was saved."), &[]); assert!(!r.contains(k) && r.contains(HIDDEN) && r.starts_with("Your key "), "{k}: {r}") }
        let b64 = "dGhpcyBpcyBhIHZlcnkgbG9uZyBzZWNyZXQgdG9rZW4gaW4gYmFzZTY0"; assert_eq!(redact(&format!("token={b64}"), &[]), format!("token={HIDDEN}"));
        let hex = "0123456789abcdef0123456789abcdef"; assert!(!redact(hex, &[]).contains(hex));
        assert_eq!(redact("Authorization: Bearer abc.def", &[]), format!("Authorization: Bearer {HIDDEN}"));
        assert_eq!(redact("> my-own-word\nok", &["my-own-word".into()]), format!("> {HIDDEN}\nok"), "the line just typed, echoed");
        assert_eq!(redact("Enter this code QWER-TY123, then sk- and ask-me", &[]), "Enter this code QWER-TY123, then sk- and ask-me", "ordinary words stay");
        assert_eq!(redact("1", &["1".into()]), "1", "a short answer (a menu's 1) is not hidden everywhere");
    }
    #[test] fn a_session_hides_an_echoed_key_but_keeps_the_sign_in_link() {
        let screen = "Visit https://claude.com/cai/oauth/authorize?code_challenge=abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ&state=S\nAPI key: sk-ant-api03-SECRETSECRETSECRET\n> typed-secret-value";
        let v = session(screen, "running", true, 500, &["typed-secret-value".into()]);
        let all = v.to_string();
        assert!(!all.contains("SECRETSECRET") && !all.contains("typed-secret-value"), "{all}");
        assert!(v["url"].as_str().unwrap().ends_with("&state=S"), "the link is whole: {}", v["url"]);
    }
    #[test] fn a_masked_send_is_told_by_its_value() {
        assert!(is_save("@signin\u{1f}p1\u{1f}codex") && is_save("@signin-key\u{1f}p1\u{1f}grok") && is_save("@signin-sync"));
        assert!(!is_save("@apikey\u{1f}OPENAI") && !is_save("signin"));
    }
    #[test] fn the_tail_is_the_last_lines_that_say_something() {
        let t = (1..=20).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n\n");
        let v = tail(&t, 3); assert_eq!(v, ["line 18", "line 19", "line 20"]);
        assert!(tail(&"x".repeat(400), 1)[0].ends_with('…'));
    }
    #[test] fn a_far_answer_says_why_it_is_none() {
        assert_eq!(answer("boat-hub", 0, ""), Err("that machine is away".into()));
        assert_eq!(answer("boat-hub", 501, "uber.sync is not ported on this hub yet"), Err(crate::net::rpc::OLDER.into()), "an unknown method: the update");
        assert_eq!(answer("boat-hub", 403, "not something this machine shares"), Err(crate::net::rpc::OLDER.into()), "a hub from before signin.* answers the generic path's 403");
        assert_eq!(answer("boat-hub", 403, "threads are shared with the owner's own machines"), Err("boat-hub refused: it does not count this computer as yours (check Settings, Machines on it)".into()), "access, not an old build");
        assert_eq!(answer("boat-hub", 403, "a hub on a copied log does not take /far/rpc"), Err("boat-hub refused: it runs on a copy of a log and takes no requests".into()));
        assert_eq!(answer("boat-hub", 401, "bad or stale signature"), Err("boat-hub refused this computer's signature (pair them again in Settings, Machines)".into()));
        for (c, b) in [(403, "threads are shared with the owner's own machines"), (401, "unknown sender")] { assert_ne!(answer("x", c, b), Err(crate::net::rpc::OLDER.into()), "{c} {b}: never 'update it'") }
        assert_eq!(answer("boat-hub", 200, r#"{"t":"reply","ok":true,"result":{"providers":[]}}"#), Ok(json!({"providers":[]})));
        assert_eq!(answer("boat-hub", 200, r#"{"t":"reply","ok":false,"error":"Grok is not installed there"}"#), Err("Grok is not installed there".into()));
    }
    #[test] fn a_run_that_ended_asks_for_fresh_checks_before_it_is_shown() {
        let run = json!({"providers":[{"id":"codex","session":{"running":true}},{"id":"grok","install":{"state":"running"}}]});
        let over = json!({"providers":[{"id":"codex","session":{"running":false,"state":"exited 0"}},{"id":"grok","install":{"state":"running"}}]});
        assert!(ended(&run, &over), "the sign-in ended: busy goes false only with the status read after it");
        assert!(!ended(&run, &run) && !ended(&over, &over) && !ended(&json!(null), &over));
        let installed = json!({"providers":[{"id":"codex","session":{"running":true}},{"id":"grok","install":{"state":"done"}}]});
        assert!(ended(&run, &installed), "an install that finished too");
    }
    #[test] fn busy_while_a_sign_in_or_an_install_runs_there_or_the_token_here() {
        assert!(!busy(&json!({"data":{"providers":[{"session":{"running":false}}]}})));
        assert!(busy(&json!({"data":{"providers":[{"session":{"running":true}}]}})));
        assert!(busy(&json!({"data":{"providers":[{"install":{"state":"running"}}]}})));
        assert!(busy(&json!({"local":{"attempt":{"busy":true}}})));
        assert!(busy(&json!({"local":{"making":"s1","attempt":{"done":true},"sync":[{"id":"s1","state":"unchecked"}]}})), "made, not checked yet");
        assert!(!busy(&json!({"local":{"making":"s1","attempt":{"done":true},"sync":[{"id":"s1","state":"connected"}]}})));
    }
    #[test] fn every_provider_has_one_terminal_and_no_key_is_free_text() {
        let keys: std::collections::HashSet<String> = PROVIDERS.iter().map(|p| key_of(p.id)).collect(); assert_eq!(keys.len(), PROVIDERS.len());
        assert!(crate::term::quiet(&key_of("claude")), "no client there sees its bytes");
        assert!(KEYS.iter().all(|(_, b)| b.len() <= 3));
    }
    #[test] fn clean_line_trims_pasted_newlines_and_refuses_multiline_or_nul() {
        assert_eq!(clean_line("  CODE#STATE\r\n"), Ok("CODE#STATE"));
        assert_eq!(clean_line("\nCODE#STATE\n"), Ok("CODE#STATE"));
        assert_eq!(clean_line("   "), Ok(""));
        assert_eq!(clean_line("line1\nline2"), Err("type one line"));
        assert_eq!(clean_line("line1\rline2"), Err("type one line"));
        assert_eq!(clean_line("bad\0nul"), Err("type one line"));
        assert_eq!(clean_line(&"a".repeat(TYPED_MAX + 1)), Err("type one line"));
    }
    #[test] fn submit_writes_splits_text_and_enter_and_uses_bracketed_paste_when_enabled() {
        let code = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_AbCdEfGhIjKlMnOp#StateToken1234567890AbCdEfGhIjKlMn";
        let bp = submit_writes(code, true);
        assert_eq!(bp.len(), 2, "text and Enter must be separate PTY writes");
        assert_eq!(bp[0], format!("\x1b[200~{code}\x1b[201~").into_bytes());
        assert_eq!(bp[1], b"\r".to_vec());

        let bp_esc = submit_writes("abc\x1b[201~def", true);
        assert_eq!(bp_esc[0], b"\x1b[200~abc[201~def\x1b[201~".to_vec(), "ESC is stripped inside bracketed paste");
        assert_eq!(bp_esc[1], b"\r".to_vec());

        let plain = submit_writes(code, false);
        assert_eq!(plain.len(), 2, "even without bracketed paste, Enter is sent as a separate write");
        assert_eq!(plain[0], code.as_bytes().to_vec());
        assert_eq!(plain[1], b"\r".to_vec());

        assert_eq!(submit_writes("", true), vec![b"\r".to_vec()]);
        assert_eq!(submit_writes("", false), vec![b"\r".to_vec()]);
    }
    #[test] fn provider_handoffs_strip_raw_screens_and_callback_credentials_before_publication() {
        let data = json!({"providers":[
            {"id":"claude","session":{"running":true,"url":"https://claude.ai/oauth/authorize?code=secret","lines":["secret"]}},
            {"id":"codex","session":{"running":true,"url":"https://auth.openai.com/codex/device","code":"TEST-1234","lines":["secret"]}},
            {"id":"agy","session":{"running":true,"url":"https://accounts.google.com/o/oauth2/auth?redirect_uri=https://antigravity.google/oauth-callback","code":"secret","lines":["secret"]}}
        ]});
        let out = handoffs(data);
        assert_eq!(out, handoffs(out.clone()));
        assert!(!out.to_string().contains("secret"));
        assert_eq!(out["providers"][0]["session"]["blocked"], true);
        assert_eq!(out["providers"][1]["session"]["code"], "TEST-1234");
        assert_eq!(out["providers"][2]["session"]["blocked"], false);
    }
    #[test] fn agy_real_pty_menu_and_oauth_url_parse_through_vt() {
        // Real agy 1.5.25 startup login-method menu in a 500x30 PTY (alternate screen + bracketed paste + kitty kbd)
        let mut vt = crate::term::vt::Vt::new(COLS as usize, ROWS as usize);
        vt.feed(b"\x1b[?1049h\x1b[?25l\x1b[?2004h\x1b[H\x1b[2J\r\n Welcome to the Antigravity CLI. You are currently not signed in.\r\n\r\n Select login method:\r\n > 1. Google OAuth\r\n   2. Use a Google Cloud project\r\n\r\n   \x1b[1m\xe2\x86\x91/\xe2\x86\x93\x1b[m Navigate \xc2\xb7 \x1b[1menter\x1b[m Select");
        let menu = crate::term::emb::text(&vt);
        assert!(agy_login_menu(&menu), "startup menu must be detected: {menu}");
        assert!(vt.bpaste(), "agy enables bracketed paste");

        // Real agy 1.5.25 OAuth screen after pressing Enter: 1-col indent, OSC 8 hyperlink, 498-char wrap at 500 cols
        let url_part1 = "https://accounts.google.com/o/oauth2/auth?access_type=offline&client_id=1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com&code_challenge=KsOWVNdTxXk0ABfuciPW4eawD0HSNaEm37Ezaxh5bVY&code_challenge_method=S256&prompt=consent&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fcloud-platform+https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fuserinfo.email+https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fuserinf";
        let url_part2 = "o.profile+https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fcclog+https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fexperimentsandconfigs+https%3A%2F%2Fwww.googleapis.com%2Fauth%2Faicode+openid&state=6FNSnIZvFBEfFVE5o4IBfg";
        let full_url = format!("{url_part1}{url_part2}");
        let rule = "─".repeat(498);
        let oauth_raw = format!(
            "\x1b[H\x1b[2J Open the URL below in your browser:\r\n {rule}\r\n \x1b]8;;{full_url}\x07\x1b[4m{url_part1}\x1b[m\r\n \x1b[4m{url_part2}\x1b[m\x1b]8;;\x07\r\n {rule}\r\n After authenticating, copy the code displayed in the browser and paste it below:\r\n\r\n \x1b[7ma\x1b[muthorization code..."
        );
        vt.feed(oauth_raw.as_bytes());
        let screen = crate::term::emb::text(&vt);
        assert!(!agy_login_menu(&screen), "OAuth URL screen is not the login menu");
        let s = session(&screen, "running", true, COLS as usize, &[]);
        assert_eq!(s["url"], full_url, "wrapped agy OAuth URL must be joined whole");
        assert_eq!(s["code"], "", "agy uses code-paste OAuth, not a device code");

        let row = crate::present::signin_there::provider_row("p1", "bot-home", &json!({"id":"agy","title":"Antigravity","installed":true,"signed":"no","session":s}), false);
        let actions: Vec<&str> = row["buttons"].as_array().unwrap().iter().filter_map(|b| b["action"].as_str()).collect();
        assert_eq!(actions, ["open-url", "copy", "secret-save", "machine-signin-stop"]);
        assert_eq!(row["fields"][0]["name"], "sikeys");
    }
    #[test] fn agy_token_update_detects_new_or_refreshed_file_token() {
        let t1 = std::time::UNIX_EPOCH + std::time::Duration::from_secs(100);
        let t2 = std::time::UNIX_EPOCH + std::time::Duration::from_secs(200);
        assert!(agy_token_updated((false, None), (true, Some(t1))));
        assert!(agy_token_updated((true, Some(t1)), (true, Some(t2))));
        assert!(!agy_token_updated((true, Some(t1)), (true, Some(t1))));
        assert!(!agy_token_updated((false, None), (false, Some(t1))));

        // agy 1.5.22+ keyring sign-in writes credential-user-scope without antigravity-oauth-token
        let h = crate::plat::tmp::dir("acct-there-agy-scope");
        let before = agy_token_stamp_in(crate::plat::dirs::Os::Linux, h.path(), &|_| None);
        assert!(!before.0);
        let scope = h.path().join(".config/Antigravity/credential-user-scope");
        std::fs::create_dir_all(scope.parent().unwrap()).unwrap();
        std::fs::write(&scope, "").unwrap();
        assert!(!agy_token_stamp_in(crate::plat::dirs::Os::Linux, h.path(), &|_| None).0, "0-byte scope marker is ignored");
        std::fs::write(&scope, "scope").unwrap();
        let after = agy_token_stamp_in(crate::plat::dirs::Os::Linux, h.path(), &|_| None);
        assert!(agy_token_updated(before, after));
    }
    #[test] fn persisted_signin_panel_hydrates_after_hub_restart() {
        assert!(panel_from_info(&json!({})).is_none());
        assert!(panel_from_info(&json!({"signin.there": "null"})).is_none());
        let info = json!({"signin.there": json!({"link":"p9","name":"bot-home","data":{"providers":[]},"error":"","at":42,"local":{"making":"s1"},"keymode":["grok"]}).to_string()});
        let p = panel_from_info(&info).expect("hydrated panel");
        assert_eq!((p.link.as_str(), p.name.as_str(), p.at, p.sync.as_str()), ("p9", "bot-home", 42, "s1"));
        assert_eq!(p.keymode, vec!["grok"]);
        assert!(!p.polling);
    }
}
