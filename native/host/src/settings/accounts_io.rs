//! The provider-owned account lifecycle: named logins ("profiles") of Claude and Codex, each in a private
//! store of its own under `<home>/providers/accounts-v1/<profile>[/<store>]`. Ops (`request`): list, add, status, login (a sign-in attempt that shows a link, and for
//! Claude takes the pasted code), respond, cancel, rename, disconnect, remove. No inference request is ever made: status asks the CLI who is signed in
//! (`claude auth status`, Codex's `account/read`), the allowance reads are the providers' own read-only usage requests, and nothing but allowlisted metadata
//! leaves this module (raw CLI output is never kept, logged or sent, except the one line a failed sync sign-in's CLI showed, never a token: `said_line`; a profile's credentials never leave the CLI's store, except its access token read for the
//! usage request: claude_usage.rs).
//! Every child is a provider CLI resolved like the agents' (the stand-in folder in a test hub, else PATH) and made through the process gate (Kind::Agent).
//! Any failure of an op answers the same generic message the JS hub gives; what a sign-in failed on is one of a few fixed sentences.
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration}; use crate::plat::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, process::{Child, ChildStdin}, sync::{mpsc, oneshot}};

pub const GENERIC: &str = "Account operation failed. Check its current status before retrying.";
/// How many accounts can be added here, and what the next one is told.
const MOST: usize = 12;
pub const FULL: &str = "This computer already has 12 accounts, the most it can keep. Delete one you no longer use, then add this one.";
/// Why an op was refused because something else runs on the account (#1108), instead of GENERIC.
pub const SIGNING_IN: &str = "A sign-in is already in progress on this account. Finish or cancel it first.";
pub const CHECKING: &str = "A verification is already running on this account. Try again in a moment.";
pub const STARTING: &str = "A turn is starting on this account. Try again in a moment.";
pub const TURN_RUNNING: &str = "A turn is running on this account. Try again when it ends.";
/// The whole of a one-shot CLI call (`Accounts::cli`): its output and its exit.
const CLI_LIMIT: Duration = Duration::from_secs(12);
/// The same for the one check right after a sign-in (`finish`). A routine check that is late is only made again; a late one here threw the login the person had
/// just made away: a CLI that answered after 13 s ended a good sign-in as "could not be verified".
const SIGNED_IN_LIMIT: Duration = Duration::from_secs(60);
/// How long an ended sign-in waits for the exit of the programs its check had started, before its store is removed.
const CHECK_GONE: Duration = Duration::from_secs(5);
/// How long `claude_read` waits after closing stdin for Claude CLI to flush/exit cleanly before killing it.
const CLAUDE_EXIT_GRACE: Duration = Duration::from_secs(15);
/// How long `oauth_read` waits after `initialize` for Claude CLI to finish an in-flight OAuth refresh and exit cleanly.
const CLAUDE_REFRESH_GRACE: Duration = Duration::from_secs(20);
/// A Codex sign-in's store is looked at this often for the login Codex saved (#1162), and the login is taken once it has been there [`SAVED_GRACE`].
const SAVED_POLL: Duration = Duration::from_secs(1);
const SAVED_GRACE: Duration = Duration::from_secs(3);
const FAILURES: &[(&str, &str)] = &[
    ("code_rejected", "Claude did not accept that authentication code. It may be incomplete, expired, already used, or from an earlier sign-in. Choose Connect / Login and copy the new code from that sign-in page."),
    ("network", "Claude could not reach its sign-in service. Check the connection and try Connect / Login again."),
    ("storage", "Claude could not save the sign-in in this account's private store. Check its directory permissions and try again."),
    ("cli_start", "Claude Code could not start. Check the provider CLI installation and try again."),
    ("directory", "Claude did not report this account's private directory. Update Claude Code and try again."),
    ("verification", "The provider sign-in finished, but the saved subscription account could not be verified. Try Connect / Login again."),
];
/// Why a usage read has no windows: the CLI says the account has no plan limits, or the answer had none.
const NO_LIMITS: &str = "Claude does not report limits for this account (it may not be a subscription plan).";
const NO_WINDOWS: &str = "Claude reported no limit windows for this account.";
const SIGNIN_DEFAULT: &str = "Sign-in could not be verified. Retry or check the provider CLI installation.";
const DIRECTORY_ERR: &str = "Claude must report its isolated account directory (Claude Code 2.1.268 or later)";

fn fb_auth(s: &str) -> bool { super::fallback::auth_text(s) }
/// The latest of these looks, for how long ago it was. One that lies ahead was made before the clock was set back and says nothing: counted, it would put the next look off
/// until the clock has caught up. (A minute ahead is no such thing: clocks are nudged.)
fn latest(looks: &[u64], now: u64) -> u64 { looks.iter().copied().filter(|at| *at <= now + 60).max().unwrap_or(0) }
fn last_of(inner: &Mutex<Inner>, key: &str) -> u64 { latest(&[inner.lock().unwrap().refresh_at.get(key).copied().unwrap_or(0)], now_s()) }
fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) }
/// A name shown to the person: no control characters, at most 64, trimmed.
/// The name an account added with none has (Settings › Accounts' Add with the box left empty) until its sign-in says who it is: then it is the email.
pub const UNNAMED: &str = "New account";
pub fn label(v: &str) -> String { v.chars().filter(|c| !c.is_control()).take(64).collect::<String>().trim().to_string() }
pub fn valid_id(s: &str) -> bool { s.len() == 36 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase() || b == b'-') }
pub fn new_id() -> String {
    let mut b = [0u8; 16]; let _ = crate::plat::fs::random(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40; b[8] = (b[8] & 0x3f) | 0x80; let h = hex::encode(b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}
fn fingerprint(profile: &str, identity: &Value) -> String { use sha2::{Digest, Sha256}; hex::encode(Sha256::digest(json!([profile, identity]).to_string().as_bytes())) }
fn failure_text(reason: &str) -> String { FAILURES.iter().find(|(k, _)| *k == reason).map_or(SIGNIN_DEFAULT, |(_, v)| *v).to_string() }

/// `application/x-www-form-urlencoded` decoding of one query component: `+` is a space, `%XX` a byte (what `URL.searchParams` does before keys are compared).
fn form_decode(c: &str) -> String {
    let b = c.as_bytes(); let mut out = Vec::with_capacity(b.len()); let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => { out.push(b' '); i += 1 }
            b'%' if i + 2 < b.len() + 0 && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => { out.push(u8::from_str_radix(&c[i + 1..i + 3], 16).unwrap_or(b'%')); i += 3 }
            x => { out.push(x); i += 1 }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
/// The decoded query pairs of a link (the fragment is not part of the query).
pub fn query_pairs(url: &str) -> Vec<(String, String)> {
    let q = url.split_once('?').map(|(_, q)| q.split('#').next().unwrap_or("")).unwrap_or("");
    q.split('&').filter(|s| !s.is_empty()).map(|kv| { let (k, v) = kv.split_once('=').unwrap_or((kv, "")); (form_decode(k), form_decode(v)) }).collect()
}
/// A sign-in link the person may be sent to: https on the provider's own hosts, no credentials in it (accounts.js `url`).
pub fn sign_in_url(value: &str, provider: &str) -> String {
    let Some(rest) = value.strip_prefix("https://") else { return String::new() };
    let (host_port, path_q) = match rest.find(['/', '?', '#']) { Some(i) => (&rest[..i], &rest[i..]), None => (rest, "") };
    if host_port.contains('@') || host_port.contains(':') || value.len() > 8192 || value.chars().any(|c| c.is_whitespace() || c.is_control()) { return String::new() }
    let hosts: &[&str] = if provider == "codex" { &["auth.openai.com", "chatgpt.com"] } else { &["claude.ai", "claude.com", "platform.claude.com", "console.anthropic.com"] };
    if !hosts.contains(&host_port) { return String::new() }
    let pairs = query_pairs(value);
    if pairs.iter().any(|(k, _)| k == "access_token" || k == "refresh_token") { return String::new() }
    let codes: Vec<&String> = pairs.iter().filter(|(k, _)| k == "code").map(|(_, v)| v).collect();
    let path = path_q.split(['?', '#']).next().unwrap_or("");
    // Claude Code's authorization link uses code=true to request its code entry flow; that boolean is not an OAuth callback's code.
    let claude_flow = provider == "claude"
        && matches!((host_port, path), ("claude.com", "/cai/oauth/authorize") | ("claude.ai", "/oauth/authorize"))
        && codes.len() == 1 && codes[0].as_str() == "true";
    if !codes.is_empty() && !claude_flow { return String::new() }
    value.to_string()
}

/// Checks a pasted Claude `CODE#STATE` against the attempt's sign-in link; returns `""` when it may be forwarded to the CLI.
/// Claude Code 2.1.331+ prints shortened sign-in links with no `state=` query parameter (#1656): when `state` is absent, skip the
/// local state comparison and let the Claude CLI validate its own OAuth state.
fn claude_code_error(url: &str, code: &str) -> &'static str {
    let parts: Vec<&str> = code.trim().split('#').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return "Paste the complete authentication code from Claude's sign-in page, including # and everything after it. API keys and setup-tokens cannot complete this sign-in.";
    }
    let state = query_pairs(url).into_iter().find(|(k, _)| k == "state").map(|(_, v)| v).unwrap_or_default();
    if !state.is_empty() && parts[1] != state {
        return "That code belongs to a different sign-in attempt. Open this attempt's provider sign-in link and copy its new authentication code.";
    }
    ""
}

/// A provider CLI's spawn, again for a moment when exec says ETXTBSY: a CLI written just before it runs (an update in place, a test's stand-in) is "busy" while any
/// fork made in that instant still holds the writer's descriptor, until that fork execs or exits. Under load other threads fork all the time, and the sign-in
/// failed with "could not start" (accounts_io tests in parallel: 3 of 24 runs before, 0 of 88 after, one ETXTBSY retry seen).
async fn spawn(mut c: tokio::process::Command) -> std::io::Result<Child> {
    let mut n = 0;
    let started = STARTED.try_with(Clone::clone).ok();
    let handle = tokio::runtime::Handle::current();
    loop {
        let h = handle.clone();
        let note = started.clone();
        let (cmd, res) = tokio::task::spawn_blocking(move || {
            let _g = h.enter();
            let r = c.spawn();
            if let (Some(l), Some(pid)) = (&note, r.as_ref().ok().and_then(Child::id)) { l.lock().unwrap().push(pid) }
            (c, r)
        })
        .await
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        c = cmd;
        match res {
            Err(e) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) && n < 40 => { n += 1; if cfg!(test) { eprintln!("accounts_io: ETXTBSY on spawn, retry {n}") } tokio::time::sleep(Duration::from_millis(25)).await }
            r => { if let Err(e) = &r { if cfg!(test) { eprintln!("accounts_io: spawn {:?} failed: {e} (os {:?})", c.as_std().get_program(), e.raw_os_error()) } } return r }
        }
    }
}
tokio::task_local! {
    /// The programs [`spawn`] started for a sign-in's check, so a cancel can wait for their exit. A start still under way holds a clone of it.
    static STARTED: Arc<Mutex<Vec<u32>>>;
}
/// `pid`, a child of this hub, has exited (reaped or not).
fn exited(pid: u32) -> bool {
    #[cfg(unix)] { crate::plat::proc::poll_child_nowait(pid) != crate::plat::proc::ChildWait::Running }
    #[cfg(not(unix))] { !crate::plat::proc::alive(pid) }
}
/// Why a provider CLI gave no usable answer, for the hub's log: never the answer, an email, a token or a path.
#[derive(Clone, Debug, PartialEq)]
enum How { NotFound, NoStore, NotStarted(String), Limit(Duration), Ended(String), Unreadable, Refused, Answer }
impl How {
    /// Nobody said anything about the login: the program did not answer. Such a check changes nothing of an account.
    fn silent(&self) -> bool { matches!(self, How::NotFound | How::NoStore | How::NotStarted(_) | How::Limit(_) | How::Ended(_) | How::Unreadable) }
    /// What an `auth status` answer that names no usable login is: one that does not say whether anybody is signed in is no answer. (Signed out, the CLI
    /// answers `loggedIn: false` and exits with 1.)
    fn status(data: &Value) -> How { if data["loggedIn"].is_boolean() { How::Answer } else { How::Unreadable } }
    /// The system's own words for the error, and only those: an error made elsewhere may name a path.
    fn not_started(e: &std::io::Error) -> How { How::NotStarted(e.raw_os_error().map_or_else(|| e.kind().to_string(), |n| std::io::Error::from_raw_os_error(n).to_string())) }
    fn ended(st: std::process::ExitStatus) -> How { How::Ended(st.code().map_or_else(|| st.to_string(), |c| format!("code {c}"))) }
}
impl std::fmt::Display for How {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            How::NotFound => f.write_str("the CLI was not found"),
            How::NoStore => f.write_str("the account's folder could not be prepared"),
            How::NotStarted(e) => write!(f, "the CLI did not start: {e}"),
            How::Limit(d) => write!(f, "no answer within the limit of {} s", d.as_secs_f64()),
            How::Ended(w) => write!(f, "the CLI ended with {w}"),
            How::Unreadable => f.write_str("its answer was not readable"),
            How::Refused => f.write_str("it answered with an error"),
            How::Answer => f.write_str("it answered, but not with this sign-in"),
        }
    }
}
/// Why `verify` did not take a login: `said` for the person, `how` for the log.
#[derive(Debug)]
struct Unverified { said: String, how: How }
impl Unverified { fn new(said: &str, how: How) -> Unverified { Unverified { said: said.into(), how } } }
impl From<String> for Unverified { fn from(said: String) -> Self { Unverified { said, how: How::Answer } } }
impl From<&str> for Unverified { fn from(said: &str) -> Self { said.to_string().into() } }
fn unset_env(k: &str) -> bool {
    const EXACT: &[&str] = &["CODEX_HOME", "CODEX_SQLITE_HOME", "CODEX_ACCESS_TOKEN", "CODEX_API_KEY", "OPENAI_API_KEY", "OPENAI_BASE_URL", "ACCESS_TOKEN", "OPENAI_IDENTITY_TOKEN_FILE", "OPENAI_FEDERATION_RULE_ID", "OPENAI_ORGANIZATION_ID", "CODEX_AUTH_TOKEN",
        "CLAUDE_CONFIG_DIR", "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CODE_OAUTH_REFRESH_TOKEN", "CLAUDE_CODE_OAUTH_SCOPES", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "ANTHROPIC_CUSTOM_HEADERS",
        "ANTHROPIC_PROFILE", "ANTHROPIC_CONFIG_DIR", "ANTHROPIC_FEDERATION_RULE_ID", "ANTHROPIC_ORGANIZATION_ID", "ANTHROPIC_IDENTITY_TOKEN_FILE", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX", "CLAUDE_CODE_USE_FOUNDRY",
        "CLAUDE_CODE_USE_ANTHROPIC_AWS", "ANTHROPIC_AWS_API_KEY", "CLAUDE_CODE_API_KEY_HELPER", "CLAUDE_CODE_PROJECT_DIR_NAME",
        // where Claude Code keeps its credentials and the lock its refreshes take; inherited, every profile would share one login and one lock
        "CLAUDE_SECURESTORAGE_CONFIG_DIR"];
    EXACT.contains(&k) || k.starts_with("OPENAI_") || k.starts_with("ANTHROPIC_") || k.starts_with("CLAUDE_CODE_USE_")
        || (k.starts_with("CODEX_") && (k.contains("TOKEN") || k.contains("AUTH") || k.contains("WIF")))
        || ["CLAUDE_CODE_OAUTH", "CLAUDE_CODE_API_KEY", "CLAUDE_CODE_AUTH", "CLAUDE_CODE_PROFILE", "CLAUDE_CODE_SESSION"].iter().any(|p| k.starts_with(p))
}

enum ClaudeReply { Api(Value), Cli(Value) }

/// One usage reading of a Claude login.
#[derive(Debug)]
pub struct Usage { pub windows: Vec<Value>, pub extra: Option<Value>, pub source: &'static str }
impl Usage {
    /// The allowance a reading makes (`email`: the login it was read with, for the CLI's own login whose email is not in a profile).
    pub fn allowance(self, at: u64, email: &str) -> Value {
        let mut a = json!({"provider":"claude","state":"ok","at":at,"attempted_at":at,"auth":"claude.ai","source":self.source,"windows":self.windows});
        if let Some(x) = self.extra { a["extra"] = x }
        if !email.is_empty() { a["email"] = json!(email) }
        a
    }
}
#[derive(Clone, Debug, Default)]
pub struct Profile { pub id: String, pub provider: String, pub label: String, pub epoch: u64, pub fingerprint: String, pub store: String, pub state: String, pub identity: Value, pub catalog: Vec<Value>, pub allowance: Option<Value>, pub checked_at: u64, pub message: String,
    /// When its sign-in was found dead (0: it was not): kept in the registry, so a restart still knows it must be signed in again.
    pub expired_at: u64,
    /// When the provider last answered a request made with this login (its usage read): the proof a dead sign-in works again. Not kept.
    pub proven_at: u64,
    /// "" a CLI login in its own store; [`SYNC`] Claude Code's long-lived token (`claude setup-token`), kept in the vault ([`token_name`]) and shared with the owner's linked machines.
    pub kind: String,
    /// A sync account another machine made: that machine's link id here ("" made here). Only the machine that made one announces it (accounts_sync.rs).
    pub origin: String,
    /// A sync token's issue and end (seconds; 0 unknown): its end raises the renewal alert a month ahead (accounts_hub.rs `renew_alert`).
    pub made_at: u64, pub expires_at: u64,
    /// A [`GATEWAY`] account's base URL (`ANTHROPIC_BASE_URL`); "" for every other kind.
    pub base_url: String,
    /// Who the provider says this epoch's login is (`Accounts::who_of`): one hash of its account id and organisation, "" when it did not say both. Kept in the registry.
    pub who: String,
    /// The epochs before this one whose login was known, each with its `who`: what was bound to one of them may go on when this login is proven the same ([`same_epochs`](Profile::same_epochs)).
    pub past: Vec<(u64, String)> }
/// How many earlier epochs an account remembers.
const PAST: usize = 16;
/// The account kind of a Claude Code long-lived token.
pub const SYNC: &str = "sync";
/// The vault name of a sync account's token (`hub.`: the hub's own, never listed, run or set through the secret box).
pub fn token_name(id: &str) -> String { format!("hub.account.{id}.token") }
/// The account kind of a gateway (OpenRouter, a local proxy): a base URL and an API key, no sign-in and no usage limits to read. Claude Code
/// runs on an Anthropic-compatible gateway through `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`, and Codex runs on an OpenAI-compatible
/// gateway through `OPENAI_BASE_URL`, `OPENAI_API_KEY` and `model_providers.gateway`, each in a store of its own; the key is kept in the vault
/// under [`token_name`], as a sync token is, never in the registry, the snapshot, an event or a log.
pub const GATEWAY: &str = "gateway";
/// The base URL a Claude gateway account gets when none is given.
pub const GATEWAY_URL: &str = "https://openrouter.ai/api";
/// The base URL a Codex gateway account gets when none is given.
pub const CODEX_GATEWAY_URL: &str = "https://openrouter.ai/api/v1";
/// Default gateway base URL for a provider when the caller omits `baseUrl`.
pub fn default_gateway_url(provider: &str) -> &'static str { if provider == "codex" { CODEX_GATEWAY_URL } else { GATEWAY_URL } }
/// Why a gateway account cannot run: its key is not in the vault (a locked vault, or it was removed).
pub const GATEWAY_NO_KEY: &str = "This gateway account's API key is not available (the vault may be locked). Delete the account and add it again with its key.";
/// A gateway's base URL as it is kept: https, or http to this machine only (a local proxy); no credentials, query, fragment, quote or space; no trailing slash.
/// "" when `v` is not one (curl reads it from a quoted config line, so nothing in it may end that quote).
pub fn gateway_url(v: &str) -> String {
    let v = v.trim().trim_end_matches('/');
    if v.len() > 512 || !v.bytes().all(|b| b.is_ascii_graphic()) || v.contains(['"', '\\', '@', '?', '#']) { return String::new() }
    let (rest, local_only) = match (v.strip_prefix("https://"), v.strip_prefix("http://")) { (Some(r), _) => (r, false), (None, Some(r)) => (r, true), _ => return String::new() };
    let host = gateway_host_of(rest);
    if host.is_empty() || (local_only && !matches!(host, "localhost" | "127.0.0.1" | "[::1]")) { return String::new() }
    v.to_string()
}
fn gateway_host_of(rest: &str) -> &str {
    let hp = rest.split('/').next().unwrap_or("");
    if hp.starts_with('[') { return hp.split_once(']').map_or("", |(h, _)| &hp[..h.len() + 1]) }
    hp.split(':').next().unwrap_or("")
}
/// The host a gateway URL names ("openrouter.ai"), for its card.
pub fn gateway_host(url: &str) -> String { gateway_host_of(url.split_once("://").map_or("", |(_, r)| r)).to_string() }
/// An API key a gateway account may keep: printable ASCII with no quote, backslash or space (it goes into curl's quoted config and a child's environment).
pub fn gateway_key_ok(k: &str) -> bool { (8..=512).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\') }
/// Who a gateway account is: no person, its host.
fn gateway_identity(url: &str) -> Value { json!({"auth":"gateway","host":gateway_host(url)}) }
/// How long `claude setup-token` says its token lasts: one year.
pub const TOKEN_LIFE: u64 = 365 * 86400;
/// A token's life in the CLI's words ("Your OAuth token (valid for 1 year):", "valid for 364 days"), in seconds; None when it said none.
pub fn valid_for(text: &str) -> Option<u64> {
    let i = text.find("valid for")?; let rest = text[i + 9..].trim_start();
    let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: u64 = if n.is_empty() { if rest.starts_with("a ") || rest.starts_with("an ") { 1 } else { return None } } else { n.parse().ok()? };
    let unit = rest.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start().trim_start_matches("an ").trim_start_matches("a ");
    let per = [("year", 365 * 86400), ("month", 30 * 86400), ("week", 7 * 86400), ("day", 86400), ("hour", 3600)].iter().find(|(u, _)| unit.starts_with(u)).map(|(_, s)| *s)?;
    Some(n * per)
}
/// The terminal's escape sequences (colour, cursor moves) out of what a CLI on a pty printed.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len()); let mut it = s.chars().peekable(); let mut row: Option<u32> = None;
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            if c == '\n' { row = row.map(|r| r + 1); }
            out.push(c); continue
        }
        match it.peek() {
            // Claude Code's Ink places words by column (`Paste\e[8Gcode`), and Windows ConPTY positions rows/cols with `H`/`f`/`A`/`B`/`E`/`F`.
            // Same-row moves insert a space; row changes insert a newline so line-based checks (`refusal`, `last_said`, whole-token) stay accurate.
            Some('[') => {
                it.next(); let mut params = String::new();
                while let Some(&d) = it.peek() {
                    it.next();
                    if ('@'..='~').contains(&d) {
                        let sep = match d {
                            'H' | 'f' => {
                                let r = params.split(';').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
                                let changed = row != Some(r); row = Some(r);
                                if changed { Some('\n') } else { Some(' ') }
                            }
                            'A' | 'B' | 'E' | 'F' => { row = None; Some('\n') }
                            'G' | 'C' => Some(' '),
                            _ => None,
                        };
                        if let Some(ch) = sep {
                            if !out.is_empty() && (ch == '\n' && !out.ends_with(['\n', '\r']) || ch == ' ' && !out.ends_with([' ', '\n', '\r'])) { out.push(ch); }
                        }
                        break
                    }
                    params.push(d);
                }
            }
            Some(']') => { it.next(); while let Some(d) = it.next() { if d == '\u{7}' { break } if d == '\u{1b}' { it.next(); break } } }
            Some(_) => { it.next(); }
            None => {}
        }
    }
    out
}
/// The long-lived token in what `claude setup-token` printed (`sk-ant-oat01-...`), or None.
pub fn catch_token(text: &str) -> Option<String> {
    let i = text.find("sk-ant-oat")?;
    let t: String = text[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    (t.len() >= 40 && t.len() <= 512).then_some(t)
}
/// Where a sync account's token is kept. The hub's is its vault; a test's is memory.
pub trait Tokens: Send + Sync {
    fn get(&self, id: &str) -> Option<String>;
    /// false when it could not be kept
    fn put(&self, id: &str, label: &str, token: &str) -> bool;
    fn del(&self, id: &str);
    /// whether the store can be read now (a locked vault cannot: nothing is announced from it then)
    fn open(&self) -> bool;
}
pub struct VaultTokens;
impl Tokens for VaultTokens {
    fn get(&self, id: &str) -> Option<String> { super::vault::own_get(&token_name(id)) }
    fn put(&self, id: &str, label: &str, token: &str) -> bool { !super::vault::own_put(&token_name(id), token, &format!("Account credential: {label}")).starts_with("fail") }
    fn del(&self, id: &str) { if super::vault::own_get(&token_name(id)).is_some() { let _ = super::vault::own_del(&token_name(id)); } }
    fn open(&self) -> bool { super::vault::status()["locked"] != true }
}
#[cfg(test)]
#[derive(Default)]
pub struct MemTokens(pub Mutex<HashMap<String, String>>);
#[cfg(test)]
impl Tokens for MemTokens {
    fn get(&self, id: &str) -> Option<String> { self.0.lock().unwrap().get(id).cloned() }
    fn put(&self, id: &str, _label: &str, token: &str) -> bool { self.0.lock().unwrap().insert(id.into(), token.into()); true }
    fn del(&self, id: &str) { self.0.lock().unwrap().remove(id); }
    fn open(&self) -> bool { true }
}
/// How many accounts the five-minute check looks at at once, by the memory there is (MB): each look runs the provider's CLI, and four of them can take several hundred MB,
/// which on a small computer a working agent may need. Not known: as on a small one.
fn at_once(mb: Option<u64>) -> usize { if mb.is_some_and(|m| m >= 6 << 10) { 4 } else { 2 } }
/// How long before a profile's allowance reading is marked `"stale"` in `Profile::public`.
/// Kept above the 300s background refresh interval so an in-flight poll never races the
/// staleness boundary and flickers `'ok' -> 'stale' -> 'ok'`.
pub const ALLOWANCE_STALE_S: u64 = 360;

impl Profile {
    /// The account's next number: a new login, or none. The number it had stays known with who it was, if that was proven.
    fn next_epoch(&mut self) {
        let who = std::mem::take(&mut self.who);
        if !who.is_empty() { self.past.push((self.epoch, who)); if self.past.len() > PAST { self.past.remove(0); } }
        self.epoch += 1;
    }
    /// The earlier epochs whose login the provider named as the same one (account id and organisation). An unknown login, then or now, is never the same.
    fn same_epochs(&self) -> Vec<u64> { if self.who.is_empty() { vec![] } else { self.past.iter().filter(|(_, w)| *w == self.who).map(|(e, _)| *e).collect() } }
    fn public(&self) -> Value {
        self.public_at(now_s())
    }
    fn public_at(&self, now: u64) -> Value {
        let allowance = self.allowance.as_ref().map(|a| { let mut a = a.clone(); if now.saturating_sub(a["at"].as_u64().unwrap_or(0)) > ALLOWANCE_STALE_S { a["state"] = json!("stale") } a });
        let mut o = json!({"id":self.id,"provider":self.provider,"label":self.label,"epoch":self.epoch,"state":self.state,"identity":self.identity,"checkedAt":self.checked_at,"catalog":self.catalog,"allowance":allowance,"message":self.message,"expiredAt":self.expired_at,
            "kind":self.kind,"origin":self.origin,"madeAt":self.made_at,"tokenExpiresAt":self.expires_at,"baseUrl":self.base_url});
        let same = self.same_epochs(); if !same.is_empty() { o["sameEpochs"] = json!(same) }
        o
    }
}
// ---- the sign-in state: what a profile's state becomes on each fact ----

/// What was learned of a profile's login.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fact {
    /// A turn's provider said the login is dead (an expired or revoked OAuth session, a 401, "please run /login").
    TurnRefused,
    /// The status check: the CLI says who is signed in, and the provider answered a request made with the login (its usage read).
    Proven,
    /// The CLI says who is signed in, and the provider refused the request with words of a dead login.
    Refused,
    /// The CLI says who is signed in, and nothing proves the login works or is dead (no request was made, or it failed for another reason).
    Unproven,
    /// The CLI says nobody is signed in, or could not say.
    NoLogin,
    /// A sign-in attempt finished and was verified.
    #[cfg_attr(not(test), allow(dead_code))]
    SignedIn,
}
/// The sign-in state machine. A login found dead stays "expired" until a sign-in or a request the provider answered says otherwise: `claude auth status` only reads the
/// credentials file, which still names the account after its session died (on Nov 7 the inventory said "connected" for hours while every turn failed).
pub fn after(state: &str, f: Fact) -> &'static str {
    match (state, f) {
        (_, Fact::SignedIn) => "connected",
        ("connecting", _) => "connecting",
        ("disconnected", Fact::TurnRefused) => "disconnected",
        (_, Fact::TurnRefused) | (_, Fact::Refused) => "expired",
        ("expired", Fact::Unproven) | ("expired", Fact::NoLogin) => "expired",
        (_, Fact::NoLogin) => "disconnected",
        (_, Fact::Proven) | (_, Fact::Unproven) => "connected",
    }
}
/// Said beside an account whose last check got no answer: its state, its identity, its models and its limits stay.
pub const NO_ANSWER: &str = "The last check got no answer. The sign-in is kept as it was.";
/// How long an account not checked yet waits after such a check before a page's reading asks again by itself.
const ASK_AGAIN_S: u64 = 60;
/// What the person is told of an expired login, and what a turn that cannot start on it fails with (the failover reads "failed to authenticate" as a dead login).
pub const EXPIRED_SHORT: &str = "Sign-in expired. Sign in again.";
pub const EXPIRED: &str = "Failed to authenticate: this account's sign-in expired. Sign in again in Settings, Accounts.";
/// A checked profile replaces the one in the registry, unless it was found dead while the check ran and the check proved nothing newer.
fn merge_checked(slot: &Profile, mut np: Profile) -> Profile {
    if slot.state == "expired" && np.state != "expired" && np.proven_at <= slot.expired_at { np.state = "expired".into(); np.expired_at = slot.expired_at; np.message = EXPIRED_SHORT.into(); }
    np
}

#[derive(Clone)]
struct Attempt { id: String, profile: String, state: String, url: String, user_code: String, expires_at: u64, message: String, previous_state: String, store: String,
    /// the provider's part is done and the login is being checked (`finish`): nothing is asked of the person now
    checking: bool }

enum Cmd { Respond(String), Cancel }
#[derive(Default)]
struct Inner { profiles: Vec<Profile>,
    /// a sync token a sign-in caught, by profile, while it is checked (never kept here longer, never in the registry)
    caught: HashMap<String, String>, attempts: Vec<Attempt>, jobs: HashMap<String, String>,
    /// Profiles with an in-flight background initial reverification (`spawn_reverify_unchecked`).
    reverify: std::collections::HashSet<String>,
    cmds: HashMap<String, mpsc::UnboundedSender<Cmd>>, revision: u64, load_error: String, default_allowance: Option<Value>, default_identity: String,
    /// the Codex CLI login's usage (`default_allowance_codex`), read with who it is; none until a reading
    default_codex_allowance: Option<Value>,
    /// who each provider's CLI login is, by provider (`default_login`); none until it was asked
    default_login: HashMap<String, Value>, refresh_at: HashMap<String, u64>, busy: HashMap<String, usize>, launching: HashMap<String, usize>, launch_locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>, runs_on: HashMap<String, (String, u64)>, runs_seq: u64,
    #[cfg(test)] waiting_check: HashMap<String, usize> }

/// A launch waiting or running on a profile; dropped (finished, refused or its future dropped) it leaves the queue, so the profile is never stranded.
struct Queued { me: Arc<Accounts>, id: String }
impl Drop for Queued { fn drop(&mut self) { let mut g = self.me.inner.lock().unwrap(); if let Some(n) = g.launching.get_mut(&self.id) { *n = n.saturating_sub(1); if *n == 0 { g.launching.remove(&self.id); } } } }
#[cfg(test)] struct WaitingCheck { me: Arc<Accounts>, id: String }
#[cfg(test)] impl Drop for WaitingCheck { fn drop(&mut self) { let mut g = self.me.inner.lock().unwrap(); if let Some(n) = g.waiting_check.get_mut(&self.id) { *n = n.saturating_sub(1); if *n == 0 { g.waiting_check.remove(&self.id); } } } }
pub struct Accounts { root: PathBuf, inner: Mutex<Inner>, resolve: Arc<dyn Fn(&str) -> Result<PathBuf, String> + Send + Sync>,
    /// Claude's usage read with each login's own token (claude_usage.rs): the request, and the CLI's own store. None in a test hub, a stand-in hub and a copy:
    /// the stand-in CLI's `get_usage` is read instead.
    usage: Mutex<Option<(super::claude_usage::Get, Option<PathBuf>)>>,
    /// The models-list request (the real hub's only: a test hub asks no API).
    models_get: Mutex<Option<super::claude_usage::Get>>,
    /// One usage read (and the token refresh it may need) at a time per login ("" is the CLI's own).
    usage_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Single-flight gate for background `refresh()` passes so overlapping 1-second ticks never duplicate checks.
    refresh_lock: tokio::sync::Mutex<()>,
    /// The five-minute checks write the list one after the other (`update_checked`).
    writing: tokio::sync::Mutex<()>,
    /// Where sync accounts' tokens and gateway accounts' keys are kept (the vault; memory in a test).
    tokens: Mutex<Arc<dyn Tokens>>,
    /// A gateway account's models list request (claude_usage.rs `curl_gateway`); None in a unit test and a copy (the CLI's own list is all a test reads).
    gateway_get: Mutex<Option<super::claude_usage::GatewayGet>>,
    /// Wakes `accounts_hub`'s watch loop immediately whenever `revision` advances (e.g. background reverification completes).
    rev_notify: Arc<tokio::sync::Notify>,
    /// How long a check waits for the CLI's answer: a routine one, and the one right after a sign-in. Shorter in a test.
    check_limits: Mutex<(Duration, Duration)> }

fn private_dir(dir: &Path) -> std::io::Result<()> {
    if let Some(parent) = dir.parent() { if !parent.exists() { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?; } }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) { Ok(()) => {} Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {} Err(e) => return Err(e) }
    let m = std::fs::symlink_metadata(dir)?;
    use crate::plat::fs::MetadataExt;
    if !m.is_dir() || m.file_type().is_symlink() || m.uid() != crate::plat::fs::uid() { return Err(std::io::Error::new(std::io::ErrorKind::Other, "Unsafe provider directory")) }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// What goes before a Claude child's own arguments: the person's settings only, and a CLI login must be a claude.ai one. A sync account's token is a claude.ai
/// subscription's too, but comes from the environment, which that setting is not about.
fn claude_pre(p: Option<&Profile>) -> &'static [&'static str] {
    // a gateway's key is no claude.ai login either: forcing one would make the CLI refuse it
    if p.map_or(false, |p| p.kind == SYNC || p.kind == GATEWAY) { &["--setting-sources", "user"] } else { &["--setting-sources", "user", "--settings", "{\"forceLoginMethod\":\"claudeai\"}"] }
}
/// What goes before a Codex child's own arguments: file-backed auth store, and either the built-in `openai` provider (ChatGPT login)
/// or an explicit `gateway` provider pointing at the account's base URL with its API key read from `OPENAI_API_KEY` (never in argv).
pub fn codex_pre(p: &Profile) -> Vec<String> {
    if p.kind == GATEWAY {
        let base = Value::String(p.base_url.clone()).to_string();
        return vec![
            "-c".into(), "cli_auth_credentials_store=\"file\"".into(),
            "-c".into(), "model_provider=\"gateway\"".into(),
            "-c".into(), "model_providers.gateway.name=\"gateway\"".into(),
            "-c".into(), format!("model_providers.gateway.base_url={base}"),
            "-c".into(), "model_providers.gateway.env_key=\"OPENAI_API_KEY\"".into(),
            "-c".into(), "model_providers.gateway.wire_api=\"responses\"".into(),
            "-c".into(), "model_providers.gateway.supports_websockets=false".into(),
        ];
    }
    vec!["-c".into(), "cli_auth_credentials_store=\"file\"".into(), "-c".into(), "model_provider=\"openai\"".into()]
}
/// A registry entry's kind is one this hub knows: a CLI login, a Claude sync token, or a Claude/Codex gateway with a base URL it can use.
fn kind_ok(p: &Value) -> bool { match p["kind"].as_str().unwrap_or("") { "" => true, SYNC => p["provider"] == "claude" && p["origin"].as_str().map_or(true, |o| o.len() <= 128),
    GATEWAY => matches!(p["provider"].as_str(), Some("claude" | "codex")) && !gateway_url(p["baseUrl"].as_str().unwrap_or("")).is_empty(), _ => false } }
/// What a registry entry keeps of its kind (the rest of a profile is the caller's).
fn saved_kind(p: &Value) -> Profile {
    if p["kind"] == GATEWAY { let url = gateway_url(p["baseUrl"].as_str().unwrap_or("")); return Profile { kind: GATEWAY.into(), identity: gateway_identity(&url), base_url: url, ..Profile::default() } }
    if p["kind"] != SYNC {
        let hash = |v: &Value| v.as_str().filter(|w| w.len() == 32 && w.bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or("").to_string();
        let past = p["past"].as_array().into_iter().flatten().filter_map(|x| Some((x[0].as_u64()?, hash(&x[1])))).filter(|(_, w)| !w.is_empty()).take(PAST).collect();
        return Profile { identity: json!({}), who: hash(&p["who"]), past, ..Profile::default() }
    }
    Profile { kind: SYNC.into(), origin: p["origin"].as_str().unwrap_or("").into(), made_at: p["madeAt"].as_u64().unwrap_or(0), expires_at: p["expiresAt"].as_u64().unwrap_or(0),
        identity: json!({"email":label(p["email"].as_str().unwrap_or("")),"plan":label(p["plan"].as_str().unwrap_or("")),"auth":"oauth_token"}), ..Profile::default() }
}

/// Where a gateway account keeps the models it last read (its own private folder; no key in it).
const GATEWAY_MODELS: &str = "gateway-models.json";
fn read_gateway_models(dir: &Path) -> Vec<Value> {
    let f = dir.join(GATEWAY_MODELS);
    if std::fs::symlink_metadata(&f).map_or(true, |m| !m.is_file() || m.len() > 1 << 20) { return vec![] }
    std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_array().cloned()).unwrap_or_default().into_iter()
        .filter(|c| c["id"].as_str().map_or(false, |i| !i.is_empty() && i.len() <= 96)).take(super::models_probe::GATEWAY_MAX_MODELS)
        .map(|c| json!({"id":label(c["id"].as_str().unwrap_or("")),"label":label(c["label"].as_str().unwrap_or("")),"efforts":c["efforts"].as_array().map(|a| a.iter().take(12).filter_map(Value::as_str).map(|e| json!(label(e))).collect::<Vec<_>>()).unwrap_or_default()})).collect()
}
fn write_gateway_models(dir: &Path, rows: &[Value]) {
    let tmp = dir.join(format!("{GATEWAY_MODELS}.{}.tmp", new_id()));
    let w = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, Value::Array(rows.to_vec()).to_string().as_bytes())).and_then(|_| crate::plat::fs::rename(&tmp, dir.join(GATEWAY_MODELS)));
    if w.is_err() { let _ = std::fs::remove_file(&tmp); }
}

/// #1162: a Codex sign-in that finished while the hub never took it (the hub stopped, or it missed the end) left the login in the attempt's store and the
/// profile on none. On open such a profile takes that store (the newest, if several); the check after a restart then verifies it like any saved login.
fn stranded_store(root: &Path, p: &Profile) -> Option<String> {
    if p.provider != "codex" || !p.store.is_empty() || p.kind == SYNC || p.kind == GATEWAY { return None }
    let base = root.join(&p.id);
    if std::fs::symlink_metadata(&base).map_or(true, |m| !m.is_dir() || m.file_type().is_symlink()) { return None }
    std::fs::read_dir(&base).ok()?.flatten().filter_map(|e| {
        let name = e.file_name().to_str().filter(|n| valid_id(n))?.to_string();
        if !e.file_type().ok()?.is_dir() { return None }
        let auth = std::fs::symlink_metadata(e.path().join("auth.json")).ok().filter(|m| m.is_file())?;
        Some((auth.modified().ok()?, name))
    }).max().map(|(_, n)| n)
}

// ---- child processes ----

/// On Windows, unwrap npm `.cmd` / `#!/bin/sh` shims directly to their target `.exe` or `node.exe <script>` so probes never go through `cmd.exe` or `sh.exe`.
pub(crate) fn unshim_cmd_with(cmd: &Path, path: Option<&std::ffi::OsStr>) -> (PathBuf, Vec<String>) {
    if cfg!(windows) {
        let find_node = || {
            path.and_then(|p| {
                let dirs: Vec<PathBuf> = std::env::split_paths(p).collect();
                crate::agents::proc::find_in(&dirs, "node", true)
            })
            .or_else(|| crate::agents::proc::find_in(crate::agents::proc::search_dirs(), "node", true))
        };
        if let Some((prog, pre)) = crate::agents::proc::unshim(cmd, &find_node) {
            return (prog, pre);
        }
    }
    (cmd.to_path_buf(), vec![])
}
fn unshim_cmd(cmd: &Path) -> (PathBuf, Vec<String>) { unshim_cmd_with(cmd, None) }

/// Codex's app-server over JSON lines on stdio: requests with ids, notifications to a channel. Closed after its timeout.
struct Rpc { stdin: ChildStdin, next: u64, pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, How>>>>>, notes: mpsc::UnboundedReceiver<Value>, child: Child }
impl Rpc {
    async fn open(prog: &Path, env: &[(String, String)], named: bool) -> Result<Rpc, How> {
        let (prog, pre) = unshim_cmd(prog);
        let mut c = crate::proc::tokio_cmd_probe(crate::proc::Kind::Agent, &prog);
        c.args(&pre);
        if named { c.args(["-c", "cli_auth_credentials_store=\"file\""]); }
        apply_env(&mut c, env, named);
        Self::start(c).await
    }
    /// The app-server of the Codex command `c`, which has its environment and any settings of its own.
    async fn start(mut c: tokio::process::Command) -> Result<Rpc, How> {
        c.args(["-c", "features.daemon_auto_start=false", "-c", "analytics.enabled=false", "app-server", "--listen", "stdio://"]);
        c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        let mut child = spawn(c).await.map_err(|e| How::not_started(&e))?;
        let (stdin, stdout) = (child.stdin.take().ok_or(How::Unreadable)?, child.stdout.take().ok_or(How::Unreadable)?);
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, How>>>>> = Default::default();
        let (tx, notes) = mpsc::unbounded_channel();
        let p2 = pending.clone();
        tokio::spawn(async move {
            let mut r = BufReader::new(stdout); let mut line = String::new(); let mut total = 0usize;
            loop {
                line.clear();
                match r.read_line(&mut line).await { Ok(0) | Err(_) => break, Ok(n) => { total += n; if total > 4_000_000 { break } } }
                let Ok(m) = serde_json::from_str::<Value>(line.trim()) else { continue }; // non-protocol output carries no authority
                if let Some(id) = m.get("id").and_then(Value::as_u64) {
                    if let Some(s) = p2.lock().unwrap().remove(&id) { let _ = s.send(if m.get("error").is_some() { Err(How::Refused) } else { Ok(m.get("result").cloned().unwrap_or(Value::Null)) }); }
                } else if m.get("method").and_then(Value::as_str).is_some() { let _ = tx.send(m); }
            }
            p2.lock().unwrap().clear(); // each asker sees its channel close: the app-server ended
        });
        Ok(Rpc { stdin, next: 0, pending, notes, child })
    }
    async fn request(&mut self, method: &str, params: Value, secs: u64) -> Result<Value, ()> { self.request_in(method, params, Duration::from_secs(secs)).await.map_err(|_| ()) }
    async fn request_in(&mut self, method: &str, params: Value, limit: Duration) -> Result<Value, How> {
        self.next += 1; let id = self.next; let (tx, rx) = oneshot::channel(); self.pending.lock().unwrap().insert(id, tx);
        if self.stdin.write_all(format!("{}\n", json!({"id":id,"method":method,"params":params})).as_bytes()).await.is_err() { return Err(self.ended().await) }
        match tokio::time::timeout(limit, rx).await { Err(_) => Err(How::Limit(limit)), Ok(Err(_)) => Err(self.ended().await), Ok(Ok(r)) => r }
    }
    /// It answers no more: how it ended, when that is known in a moment.
    async fn ended(&mut self) -> How { match tokio::time::timeout(Duration::from_secs(1), crate::proc::wait(&mut self.child)).await { Ok(Ok(st)) => How::ended(st), _ => How::Ended("its output closed".into()) } }
    async fn initialize(&mut self) -> Result<(), ()> { self.initialize_in(CLI_LIMIT).await.map_err(|_| ()) }
    async fn initialize_in(&mut self, limit: Duration) -> Result<(), How> {
        self.request_in("initialize", json!({"clientInfo":{"name":"backplane_accounts","version":"1"},"capabilities":{"experimentalApi":true}}), limit).await?;
        if self.stdin.write_all(b"{\"method\":\"initialized\",\"params\":{}}\n").await.is_err() { return Err(self.ended().await) }
        Ok(())
    }
    /// Killed, and its exit waited for a moment only: a missed exit (#1108) must not hold the op that closes it.
    async fn close(self) { crate::proc::kill_wait(self.child, Duration::from_secs(3)).await }
}
/// Codex's `account/read` for the person's own login, their settings as they are (credential store, provider, minus inherited `STORE_ENV`):
/// `account`, null when there is none, and `requiresOpenaiAuth`, whether their provider needs one. None when it does not answer within `limit`.
pub async fn codex_account(prog: &Path, path: Option<&std::ffi::OsStr>, limit: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + limit;
    let (prog, pre) = unshim_cmd_with(prog, path);
    let mut c = crate::proc::tokio_cmd_probe(crate::proc::Kind::Agent, &prog);
    if let Some(p) = path { c.env("PATH", p); }
    apply_env(&mut c, &[], false);
    c.args(&pre);
    let mut rpc = tokio::time::timeout_at(deadline, Rpc::start(c)).await.ok()?.ok()?;
    let r = tokio::time::timeout_at(deadline, async {
        rpc.initialize().await?;
        rpc.request("account/read", json!({"refreshToken":false}), 12).await
    }).await;
    rpc.close().await;
    r.ok()?.ok()
}
/// What a gateway account's child gets on top of its store, by provider:
/// - Claude: `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN`, empty `ANTHROPIC_API_KEY`, and `CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1`.
/// - Codex: `OPENAI_BASE_URL`, `OPENAI_API_KEY`, and `CODEX_API_KEY`.
/// The hub's own `ANTHROPIC_*` / `OPENAI_*` / `CODEX_*` are removed first (`scrub_for`, `env_plan`), so only these reach the child.
pub fn gateway_env_for(provider: &str, url: &str, key: &str) -> Vec<(String, String)> {
    if provider == "codex" {
        return vec![("OPENAI_BASE_URL".into(), url.into()), ("OPENAI_API_KEY".into(), key.into()), ("CODEX_API_KEY".into(), key.into())];
    }
    vec![("ANTHROPIC_BASE_URL".into(), url.into()), ("ANTHROPIC_AUTH_TOKEN".into(), key.into()), ("ANTHROPIC_API_KEY".into(), String::new()), ("CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY".into(), "1".into())]
}
/// The variables that point a CLI at one profile's store (`environment` sets them). The default login never inherits them: a hub started from a shell that
/// ran under a profile (an agent's own Bash, after failover moved it) would otherwise run every default-login thread, and read its usage, under that profile.
pub const STORE_ENV: &[&str] = &["CLAUDE_CONFIG_DIR", "CODEX_HOME"];
/// The host's environment, minus every provider credential variable when the child is a NAMED profile's (its own store is then put in). The CLI's own login
/// (`named` false) keeps the host's environment, as the JS hub's `environment(null)` does, except a profile's store ([`STORE_ENV`]).
fn apply_env(c: &mut tokio::process::Command, env: &[(String, String)], named: bool) {
    let (remove, set) = env_plan(std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()), env, named);
    for k in remove { c.env_remove(k); } for (k, v) in set { c.env(k, v); }
}
/// `apply_env` as what to remove of the host's variables (`host`) and what to set.
pub fn env_plan(host: impl Iterator<Item = String>, env: &[(String, String)], named: bool) -> (Vec<String>, Vec<(String, String)>) {
    let remove = if named { host.filter(|k| unset_env(k)).collect() } else { STORE_ENV.iter().map(|k| k.to_string()).collect() };
    (remove, env.to_vec())
}
/// A provider child's own variables name a profile's store (a named account's child): every provider credential it would inherit from the hub goes, so only
/// its own login reaches it (agents/proc.rs `spawn_with`: a turn, a title). A sync account's token is set again after, from its own environment.
pub fn scrub_for(env: &[(String, String)]) -> Vec<String> {
    if !env.iter().any(|(k, _)| STORE_ENV.contains(&k.as_str())) { return vec![] }
    std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).filter(|k| unset_env(k)).collect()
}

/// Minimum retention period (days) written into Backplane-managed per-account CLI stores so
/// isolated stores (e.g. `CLAUDE_CONFIG_DIR` with `--setting-sources user`) do not fall back to
/// short CLI defaults like Claude Code's 30-day transcript cleanup.
pub const MIN_HISTORY_RETENTION_DAYS: u64 = 365;

fn write_private_file(path: &Path, body: &str) {
    let Some(dir) = path.parent() else { return };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!("{name}.{}.tmp", new_id()));
    let w = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)
        .and_then(|mut f| { std::io::Write::write_all(&mut f, body.as_bytes())?; f.sync_all() })
        .and_then(|_| crate::plat::fs::rename(&tmp, path));
    if w.is_err() { let _ = std::fs::remove_file(&tmp); }
}

/// Ensures a Backplane-managed Claude store's `settings.json` keeps transcripts for at least
/// [`MIN_HISTORY_RETENTION_DAYS`] days without lowering a higher value or disturbing other keys.
fn ensure_claude_store_retention(dir: &Path) {
    let path = dir.join("settings.json");
    let mut val = match std::fs::read_to_string(&path) {
        Ok(s) => match serde_json::from_str::<Value>(&s) { Ok(v) if v.is_object() => v, _ => return },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(_) => return,
    };
    if val.get("cleanupPeriodDays").and_then(Value::as_u64).map_or(false, |d| d >= MIN_HISTORY_RETENTION_DAYS) { return }
    val["cleanupPeriodDays"] = json!(MIN_HISTORY_RETENTION_DAYS);
    if let Ok(mut s) = serde_json::to_string_pretty(&val) { s.push('\n'); write_private_file(&path, &s); }
}

/// Seeds a Backplane-managed Codex store's `config.toml` (only when absent) so prompt history
/// persistence and memory retention stay at or above [`MIN_HISTORY_RETENTION_DAYS`] days.
fn ensure_codex_store_retention(dir: &Path) {
    let path = dir.join("config.toml");
    if path.exists() { return }
    let body = format!(
        "[history]\npersistence = \"save-all\"\n\n[memories]\nmax_rollout_age_days = {MIN_HISTORY_RETENTION_DAYS}\nmax_unused_days = {MIN_HISTORY_RETENTION_DAYS}\n"
    );
    write_private_file(&path, &body);
}

impl Accounts {
    pub fn open(home: &Path, resolve: Arc<dyn Fn(&str) -> Result<PathBuf, String> + Send + Sync>) -> Accounts {
        let canon = crate::plat::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
        let root = canon.join("providers").join("accounts-v1");
        let mut inner = Inner::default();
        if private_dir(&canon.join("providers")).and_then(|_| private_dir(&root)).is_err() { inner.load_error = "The private account registry could not be verified.".into() }
        else {
            let index = root.join("profiles.json");
            match std::fs::symlink_metadata(&index) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => inner.load_error = "The private account registry could not be verified.".into(),
                Ok(m) => {
                    let ok = m.is_file() && !m.file_type().is_symlink() && m.len() <= 131072 && m.permissions().mode() & 0o077 == 0;
                    let parsed = if ok { std::fs::read_to_string(&index).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) } else { None };
                    let list = parsed.as_ref().filter(|s| s["version"] == 1).and_then(|s| s["profiles"].as_array()).filter(|a| a.len() <= 40);
                    match list {
                        Some(a) if a.iter().all(|p| valid_id(p["id"].as_str().unwrap_or("")) && matches!(p["provider"].as_str(), Some("claude" | "codex")) && p["epoch"].as_u64().map_or(false, |e| e >= 1) && kind_ok(p)) => {
                            for p in a { inner.profiles.push(Profile { id: p["id"].as_str().unwrap().into(), provider: p["provider"].as_str().unwrap().into(), label: label(p["label"].as_str().unwrap_or("")), epoch: p["epoch"].as_u64().unwrap(),
                                fingerprint: p["fingerprint"].as_str().unwrap_or("").into(), store: p["store"].as_str().filter(|s| valid_id(s)).unwrap_or("").into(), state: if p["expiredAt"].as_u64().unwrap_or(0) > 0 { "expired".into() } else { "unchecked".into() }, identity: saved_kind(p).identity, catalog: vec![], allowance: None, checked_at: 0,
                                message: if p["expiredAt"].as_u64().unwrap_or(0) > 0 { EXPIRED_SHORT.into() } else { String::new() }, expired_at: p["expiredAt"].as_u64().unwrap_or(0), proven_at: 0, ..saved_kind(p) }) }
                        }
                        _ => inner.load_error = "The private account registry could not be verified.".into(),
                    }
                }
            }
            for p in inner.profiles.iter_mut() { if let Some(s) = stranded_store(&root, p) { p.store = s } }
            // a gateway's models as last read: a thread on it keeps its model from the start (settings/models.rs `accepts`), before the first check reads them again
            for p in inner.profiles.iter_mut().filter(|p| p.kind == GATEWAY) { p.catalog = read_gateway_models(&root.join(&p.id)); }
        }
        // the usage read with the login's own token, on a real hub only (a test's, a stand-in's and a copy's read the CLI)
        // (BACKPLANE_USAGE_READ=1: a rig with stand-in agents reads the logins copied into its temp home for real; a copy never does)
        let real = !cfg!(test) && (std::env::var_os("BACKPLANE_AGENTS").map_or(true, |v| v.is_empty()) || std::env::var("BACKPLANE_USAGE_READ").map_or(false, |v| v == "1")) && std::env::var("BACKPLANE_COPY").map_or(true, |v| v != "1");
        let usage = real.then(|| (super::claude_usage::curl(), super::claude_usage::default_dir()));
        // a gateway is the person's own endpoint: its list is read on a test hub too (a stand-in rig's fake gateway), never in a unit test or on a copy
        let gateway = !cfg!(test) && std::env::var("BACKPLANE_COPY").map_or(true, |v| v != "1");
        Accounts { root, inner: Mutex::new(inner), resolve, models_get: Mutex::new(real.then(super::claude_usage::curl_models)), usage: Mutex::new(usage), usage_locks: Mutex::new(HashMap::new()), refresh_lock: tokio::sync::Mutex::new(()), writing: tokio::sync::Mutex::new(()), tokens: Mutex::new(Arc::new(VaultTokens)),
            gateway_get: Mutex::new(gateway.then(super::claude_usage::curl_gateway)), rev_notify: Arc::new(tokio::sync::Notify::new()), check_limits: Mutex::new((CLI_LIMIT, SIGNED_IN_LIMIT)) }
    }
    /// The registry's folder (`<home>/providers/accounts-v1`).
    #[cfg(test)]
    pub fn root(&self) -> &Path { &self.root }
    /// Profile ids in the registry now.
    pub fn ids(&self) -> Vec<String> { self.inner.lock().unwrap().profiles.iter().map(|p| p.id.clone()).collect() }
    /// The 0.14 import: profiles of another home's registry (its `profiles.json` entries) whose folders were copied under `root` first. Each valid
    /// one whose id is not here yet is added; with `signed_in` false its login was not copied, so it reads expired and asks for a sign-in.
    /// Ok(how many were added); Err when the registry is locked or could not be written (nothing changed then).
    pub fn adopt(&self, list: &[Value], signed_in: bool) -> Result<usize, ()> {
        if !self.inner.lock().unwrap().load_error.is_empty() { return Err(()) }
        let now = now_s(); let mut n = 0;
        self.mutate_save(|g| {
            for p in list {
                let (id, provider, epoch) = (p["id"].as_str().unwrap_or(""), p["provider"].as_str().unwrap_or(""), p["epoch"].as_u64().unwrap_or(0));
                // one here already: with its login now copied, a sign-in it was asked for is no longer owed (the next check says how it stands)
                if let Some(x) = g.profiles.iter_mut().find(|x| x.id == id) { if signed_in && x.state == "expired" { x.state = "unchecked".into(); x.expired_at = 0; x.message = String::new(); n += 1; } continue }
                if !valid_id(id) || !matches!(provider, "claude" | "codex") || epoch < 1 || g.profiles.len() >= 40 { continue }
                let store = p["store"].as_str().filter(|s| valid_id(s)).unwrap_or("").to_string();
                let (state, expired_at, message) = if signed_in { ("unchecked".to_string(), 0, String::new()) } else { ("expired".to_string(), now, EXPIRED_SHORT.to_string()) };
                if !kind_ok(p) { continue }
                g.profiles.push(Profile { id: id.into(), provider: provider.into(), label: label(p["label"].as_str().unwrap_or("")), epoch, fingerprint: p["fingerprint"].as_str().unwrap_or("").into(), store, state, identity: saved_kind(p).identity, catalog: vec![], allowance: None, checked_at: 0, message, expired_at, proven_at: 0, ..saved_kind(p) });
                n += 1;
            }
        })?;
        Ok(n)
    }
    /// Serializes the persisted registry fields (`profiles.json`); volatile check fields (`checkedAt`, `catalog`, `allowance`) are excluded.
    fn registry_body(profiles: &[Profile]) -> String {
        json!({"version":1,"profiles":profiles.iter().map(|p| { let mut o = json!({"id":p.id,"provider":p.provider,"label":p.label,"epoch":p.epoch,"fingerprint":p.fingerprint,"store":p.store}); if p.expired_at > 0 && p.state == "expired" { o["expiredAt"] = json!(p.expired_at) }
            if !p.who.is_empty() { o["who"] = json!(p.who) }
            if !p.past.is_empty() { o["past"] = json!(p.past) }
            // a sync account's identity is what it was made with (its token cannot ask who it is): kept, as are where it came from and its token's dates. Never the token.
            if p.kind == SYNC { o["kind"] = json!(SYNC); o["origin"] = json!(p.origin); o["madeAt"] = json!(p.made_at); o["expiresAt"] = json!(p.expires_at); o["email"] = p.identity["email"].clone(); o["plan"] = p.identity["plan"].clone(); }
            // a gateway: its base URL (never its key)
            if p.kind == GATEWAY { o["kind"] = json!(GATEWAY); o["baseUrl"] = json!(p.base_url); }
            o }).collect::<Vec<_>>()}).to_string()
    }
    fn write_registry_file(root: &Path, body: &str) -> Result<(), ()> {
        let tmp = root.join(format!("profiles.json.{}.tmp", new_id()));
        let w = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).and_then(|mut f| { std::io::Write::write_all(&mut f, body.as_bytes())?; f.sync_all() }).and_then(|_| crate::plat::fs::rename(&tmp, root.join("profiles.json")));
        if w.is_err() { let _ = std::fs::remove_file(&tmp); return Err(()) }
        Ok(())
    }
    /// Writes the registry (temp file, then rename). The revision moves only when the file is good; a failure is the op's failure.
    fn save(&self, g: &mut Inner) -> Result<(), ()> {
        let body = Self::registry_body(&g.profiles);
        Self::write_registry_file(&self.root, &body)?;
        g.revision += 1;
        self.rev_notify.notify_waiters();
        Ok(())
    }
    /// Notifier woken whenever `revision` advances (used by `accounts_hub` to publish immediately).
    pub fn rev_notify(&self) -> Arc<tokio::sync::Notify> { Arc::clone(&self.rev_notify) }
    /// Applies a background `refresh()` check result to one profile: skips the synchronous `profiles.json` rewrite + `fsync`
    /// when none of the persisted registry fields changed, and offloads disk `fsync` to `spawn_blocking` when they did.
    async fn update_checked(&self, id: &str, np: Profile) -> Result<(), ()> {
        let _one = self.writing.lock().await; // checks end side by side: each writes the list with what the one before it changed
        let needs_write = {
            let mut g = self.inner.lock().unwrap();
            let before = Self::registry_body(&g.profiles);
            let mut next_profiles = g.profiles.clone();
            if let Some(slot) = next_profiles.iter_mut().find(|p| p.id == id) {
                *slot = merge_checked(slot, np.clone());
            }
            let after = Self::registry_body(&next_profiles);
            if before == after {
                g.profiles = next_profiles;
                g.revision += 1;
                None
            } else {
                Some((self.root.clone(), after))
            }
        };
        if let Some((root, body)) = needs_write {
            let ok = tokio::task::spawn_blocking(move || Self::write_registry_file(&root, &body)).await.unwrap_or(Err(()));
            ok?;
            let mut g = self.inner.lock().unwrap();
            if let Some(slot) = g.profiles.iter_mut().find(|p| p.id == id) {
                *slot = merge_checked(slot, np);
            }
            g.revision += 1;
        }
        self.rev_notify.notify_waiters();
        Ok(())
    }
    /// One profile changed and the registry written.
    fn update(&self, id: &str, f: impl FnOnce(&mut Profile)) -> Result<(), ()> { self.mutate_save(|g| { if let Some(p) = g.profiles.iter_mut().find(|p| p.id == id) { f(p) } }) }
    /// Change the profiles and write them; if the write fails the profiles are as they were.
    fn mutate_save(&self, f: impl FnOnce(&mut Inner)) -> Result<(), ()> {
        let mut g = self.inner.lock().unwrap(); let backup = g.profiles.clone(); let (rev, atts, jobs, cmds) = (g.revision, g.attempts.clone(), g.jobs.clone(), g.cmds.clone());
        f(&mut g);
        if self.save(&mut g).is_err() { g.profiles = backup; g.revision = rev; g.attempts = atts; g.jobs = jobs; g.cmds = cmds; return Err(()) }
        Ok(())
    }
    /// The profile's private directory (made 0700): its store inside when it has one.
    pub fn directory(&self, p: &Profile) -> std::io::Result<PathBuf> {
        let base = self.root.join(&p.id); private_dir(&base)?;
        if p.store.is_empty() { return Ok(base) }
        if !valid_id(&p.store) { return Err(std::io::Error::new(std::io::ErrorKind::Other, "Invalid account store")) }
        let d = base.join(&p.store); private_dir(&d)?; Ok(d)
    }
    /// Who the provider says is signed in to `p`'s store: one hash of its account id and its organisation (Claude), or of its user id and its account (Codex, where an account
    /// can be a team's). Both are what the provider gave the CLI at the sign-in, in the CLI's own files; they count only when those files name the login the last check
    /// verified (`fingerprint`). "" when the provider did not say both: an email alone proves nobody. Nothing of it is kept or shown but the hash.
    fn who_of(&self, p: &Profile) -> String { self.store_identity(p, &p.fingerprint) }
    fn store_identity(&self, p: &Profile, verified: &str) -> String {
        if !p.kind.is_empty() || verified.is_empty() || (!p.store.is_empty() && !valid_id(&p.store)) { return String::new() }
        let mut dir = self.root.join(&p.id); if !p.store.is_empty() { dir.push(&p.store) }
        let read = |name: &str| -> Value {
            let f = dir.join(name);
            if std::fs::symlink_metadata(&f).map_or(true, |m| !m.is_file() || m.len() > 16 << 20) { return Value::Null }
            std::fs::read(&f).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
        };
        let s = |v: &Value| label(v.as_str().unwrap_or(""));
        let (user, org) = if p.provider == "codex" {
            let auth = read("auth.json"); let claims = jwt_claims(auth["tokens"]["id_token"].as_str().unwrap_or("")); let ids = &claims["https://api.openai.com/auth"];
            let account = s(&ids["chatgpt_account_id"]);
            if account != s(&auth["tokens"]["account_id"]) || fingerprint(&p.id, &json!([s(&claims["email"]), account])) != verified { return String::new() }
            (s(&ids["chatgpt_user_id"]), account)
        } else {
            let saved = read(".claude.json"); let a = &saved["oauthAccount"];
            let (email, user, org) = (s(&a["emailAddress"]), s(&a["accountUuid"]), s(&a["organizationUuid"]));
            // (`auth status` names the account's id in some versions of the CLI and not in others)
            if ![user.as_str(), ""].iter().any(|u| fingerprint(&p.id, &json!([email, u, org])) == verified) { return String::new() }
            (user, org)
        };
        if user.is_empty() || org.is_empty() { return String::new() }
        fingerprint(&p.id, &json!([p.provider, user, org]))[..32].to_string()
    }
    /// The account's number now, when `epoch` is an earlier one whose login the provider named as the same.
    pub fn same_login_now(&self, id: &str, epoch: u64) -> Option<u64> { self.profile(id).ok().filter(|p| p.same_epochs().contains(&epoch)).map(|p| p.epoch) }
    fn remove_store(&self, id: &str, store: &str) {
        if !valid_id(store) { return }
        let d = self.root.join(id).join(store);
        if let Ok(m) = std::fs::symlink_metadata(&d) { if m.is_dir() && !m.file_type().is_symlink() { let _ = std::fs::remove_dir_all(&d); } }
    }
    /// A test's token store (the hub's is the vault).
    #[cfg(test)]
    pub fn set_tokens(&self, t: Arc<dyn Tokens>) { *self.tokens.lock().unwrap() = t }
    /// A test's gateway models request (the hub's is curl).
    #[cfg(test)] pub fn set_gateway_get(&self, g: super::claude_usage::GatewayGet) { *self.gateway_get.lock().unwrap() = Some(g) }
    /// A sync account's token: the one a sign-in just caught while it is checked, else the kept one.
    pub fn token(&self, id: &str) -> Option<String> {
        if let Some(t) = self.inner.lock().unwrap().caught.get(id).cloned() { return Some(t) }
        let t = self.tokens.lock().unwrap().clone(); t.get(id)
    }
    /// The environment a profile's CLI runs with: the host's, minus every provider credential variable, plus the profile's own store; a sync account's
    /// child also gets its token (`CLAUDE_CODE_OAUTH_TOKEN`), a gateway account's its base URL and key ([`gateway_env`]), and no other child ever does (`unset_env`).
    pub fn environment(&self, p: Option<&Profile>) -> Result<Vec<(String, String)>, ()> {
        let Some(p) = p else { return Ok(vec![]) };
        let mut env = self.store_environment(p)?;
        if p.kind == SYNC { env.push(("CLAUDE_CODE_OAUTH_TOKEN".into(), self.token(&p.id).filter(|t| !t.is_empty()).ok_or(())?)); }
        if p.kind == GATEWAY { env.extend(gateway_env_for(&p.provider, &p.base_url, &self.token(&p.id).filter(|k| !k.is_empty()).ok_or(())?)); }
        Ok(env)
    }
    /// `environment` without the token (the sign-in that makes one).
    fn store_environment(&self, p: &Profile) -> Result<Vec<(String, String)>, ()> {
        let mut env: Vec<(String, String)> = vec![("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(), "1".into()), ("DISABLE_AUTOUPDATER".into(), "1".into()), (crate::agents::rules::MCP_TOOL_TIMEOUT_VAR.into(), crate::agents::rules::MCP_TOOL_TIMEOUT_MS.into()), ("CLAUDE_CODE_ENABLE_TODO_TOOLS".into(), "1".into())];
        // a store that cannot be made or verified is a failure of the op: an empty value would let the CLI fall back to the person's own login
        let dir_path = self.directory(p).map_err(|_| ())?;
        let dir = dir_path.to_string_lossy().to_string();
        if dir.is_empty() { return Err(()) }
        if p.provider == "codex" {
            ensure_codex_store_retention(&dir_path);
            env.push(("CODEX_HOME".into(), dir)); env.push(("RUST_LOG".into(), "error".into()));
        } else {
            ensure_claude_store_retention(&dir_path);
            env.push(("CLAUDE_CONFIG_DIR".into(), dir));
        }
        Ok(env)
    }

    #[cfg(test)]
    pub async fn plant(self: &Arc<Self>, provider: &str, label: &str, email: &str, allowance: Value) -> (String, u64) {
        let s = self.request(&json!({"op":"add","provider":provider,"label":label})).await;
        let id = s["profiles"].as_array().and_then(|a| a.last()).and_then(|p| p["id"].as_str()).expect("added").to_string();
        let store = new_id();
        self.update(&id, |p| { p.store = store; p.state = "connected".into(); p.epoch = 2; p.identity = json!({"email":email,"plan":"max","auth":"claude.ai"}); p.checked_at = now_s(); if !allowance.is_null() { p.allowance = Some(allowance) } }).unwrap();
        let dir = self.directory(&self.profile(&id).unwrap()).unwrap(); std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(if provider == "codex" { "auth.json" } else { "login.json" }), json!({"email":email,"subscriptionType":"max","accountUuid":email,"orgUuid":"o1"}).to_string()).unwrap();
        (id, 2)
    }

    /// One-shot `<provider> <args>`: stdout JSON (not for logout), 12 s, 128 KB.
    async fn cli(&self, p: Option<&Profile>, program: &str, args: &[&str]) -> Result<(i32, Value), ()> { self.cli_within(CLI_LIMIT, p, program, args).await }
    /// `cli` with its own time limit: the read AND the wait for the exit are under it (#1108: the wait had none, and a child exit the hub missed held the
    /// account's job for ever). On expiry the child is killed and this is an error; the child is killed on drop too, so a cancelled caller leaves none.
    async fn cli_within(&self, limit: Duration, p: Option<&Profile>, program: &str, args: &[&str]) -> Result<(i32, Value), ()> { self.cli_how(limit, p, program, args).await.map_err(|_| ()) }
    /// `cli_within`, with how it failed.
    async fn cli_how(&self, limit: Duration, p: Option<&Profile>, program: &str, args: &[&str]) -> Result<(i32, Value), How> {
        let prog = (self.resolve)(program).map_err(|_| How::NotFound)?;
        let (prog, pre) = unshim_cmd(&prog);
        let mut c = crate::proc::tokio_cmd_probe(crate::proc::Kind::Agent, &prog);
        c.args(&pre).args(args); c.current_dir(&self.root); apply_env(&mut c, &self.environment(p).map_err(|_| How::NoStore)?, p.is_some());
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        let mut child = spawn(c).await.map_err(|e| How::not_started(&e))?;
        let mut out = child.stdout.take().ok_or(How::Unreadable)?;
        let mut buf = Vec::new();
        let ran = tokio::time::timeout(limit, async {
            let mut chunk = [0u8; 8192];
            loop { let n = out.read(&mut chunk).await.map_err(|_| How::Unreadable)?; if n == 0 { break } buf.extend_from_slice(&chunk[..n]); if buf.len() > 131072 { return Err(How::Unreadable) } }
            crate::proc::wait(&mut child).await.map_err(|_| How::Ended("no exit known".into()))
        }).await.unwrap_or(Err(How::Limit(limit)));
        let st = match ran { Ok(st) => st, Err(how) => { crate::proc::kill_wait(child, Duration::from_secs(2)).await; return Err(how) } };
        let data = if args.get(1) == Some(&"logout") { json!({}) } else { serde_json::from_slice(&buf).map_err(|_| if st.success() { How::Unreadable } else { How::ended(st) })? };
        Ok((st.code().unwrap_or(-1), data))
    }

    /// Claude's stream-json control requests (`initialize` -> models; `get_usage`): one child, the answers it gives, 12 s, nothing else read.
    async fn claude_control(&self, p: Option<&Profile>, want: &str) -> Option<Value> { self.claude_read(p, want).await.ok() }
    /// The CLI's own control reply (`models`, or `usage` after `initialize`), or the plain reason there was none.
    async fn claude_read(&self, p: Option<&Profile>, want: &str) -> Result<Value, String> {
        self.claude_read_with(p, want, Duration::from_secs(30), CLAUDE_EXIT_GRACE).await
    }
    async fn claude_read_with(&self, p: Option<&Profile>, want: &str, read_limit: Duration, exit_grace: Duration) -> Result<Value, String> {
        let prog = (self.resolve)("claude").map_err(|_| "The Claude CLI was not found on this machine.".to_string())?;
        let (prog, pre) = unshim_cmd(&prog);
        let mut c = crate::proc::tokio_cmd_probe(crate::proc::Kind::Agent, &prog);
        c.args(&pre).args(claude_pre(p)); c.args(super::models_probe::CLAUDE_PROBE);
        c.current_dir(&self.root); apply_env(&mut c, &self.environment(p).map_err(|_| "This account's private folder could not be verified.".to_string())?, p.is_some());
        c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        let mut child = spawn(c).await.map_err(|_| "The Claude CLI could not be started.".to_string())?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            crate::proc::kill_wait(child, Duration::from_secs(2)).await;
            return Err("The Claude CLI could not be started.".to_string());
        };
        let mut reader = BufReader::new(stdout);
        let r = async {
            let first = json!({"type":"control_request","request_id":if want == "models" { "models" } else { "init" },"request":{"subtype":"initialize"}}).to_string();
            stdin.write_all(format!("{first}\n").as_bytes()).await.map_err(|_| "The Claude CLI closed before answering.".to_string())?;
            let _ = stdin.flush().await;
            tokio::time::timeout(read_limit, async {
                let mut line = String::new();
                let mut total = 0usize;
                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            total += n;
                            if total > 524288 { return Err("The Claude CLI's reply was too large.".to_string()) }
                        }
                    }
                    let l = line.trim_end_matches(&['\r', '\n'][..]);
                    let Ok(r) = serde_json::from_str::<Value>(l) else { continue };
                    if r["type"] != "control_response" { continue }
                    let bad = r["response"]["subtype"] == "error";
                    let why = || format!("Claude refused the request: {}", label(r["response"]["error"].as_str().unwrap_or("no reason given")));
                    match (want, r["response"]["request_id"].as_str()) {
                        ("models", Some("models")) => return if bad { Err(why()) } else { Ok(r["response"]["response"].clone()) },
                        ("usage", Some("init")) => {
                            if bad { return Err(why()) }
                            let q = json!({"type":"control_request","request_id":"usage","request":{"subtype":"get_usage","skip_behaviors":true}}).to_string();
                            stdin.write_all(format!("{q}\n").as_bytes()).await.map_err(|_| "The Claude CLI closed before answering.".to_string())?;
                            let _ = stdin.flush().await;
                        }
                        ("usage", Some("usage")) => return if bad { Err(why()) } else { Ok(r["response"]["response"].clone()) },
                        _ => {}
                    }
                }
                Err("The Claude CLI closed before reporting usage.".to_string())
            }).await.unwrap_or_else(|_| Err(format!("The Claude CLI did not answer within {} seconds.", read_limit.as_secs())))
        }.await;
        drop(stdin);
        crate::proc::finish_or_kill_draining(child, reader, exit_grace, Duration::from_secs(2)).await; // reaped, not dropped: one zombie per usage read on a hub that missed SIGCHLD
        r
    }
    /// A test's usage request and CLI store (the real hub's are set in `open`).
    #[cfg(test)]
    pub fn set_usage(&self, get: super::claude_usage::Get, default_dir: Option<PathBuf>) { *self.usage.lock().unwrap() = Some((get, default_dir)) }
    /// Prefer the API when we can read the login. If the token needs refreshing and `allow_refresh` is set,
    /// the CLI that refreshes it also supplies the fallback reading, under the same store lock.
    async fn oauth_read(&self, p: Option<&Profile>, models: bool, allow_refresh: bool) -> Option<Result<ClaudeReply, String>> {
        use super::claude_usage as cu;
        // a gateway has no claude.ai login: no usage and no Anthropic models list are asked with its key
        if p.map_or(false, |p| p.kind == GATEWAY) { return None }
        let (get, default_dir) = self.usage.lock().unwrap().clone()?;
        let get = if models { self.models_get.lock().unwrap().clone()? } else { get };
        // a sync token is the provider's to refresh (it is never): asked as it is
        if let Some(p) = p.filter(|p| p.kind == SYNC) {
            let tok = self.token(&p.id)?;
            return Some(match get(tok).await { Ok((200, body)) if body.is_object() => Ok(ClaudeReply::Api(body)), Ok((200, _)) => Err("Claude's usage service answered with something else than usage.".into()), Ok((code, _)) => Err(cu::refusal(code)), Err(e) => Err(e) })
        }
        let dir = match p { Some(p) => self.directory(p).ok()?, None => default_dir? };
        let lock = self.usage_locks.lock().unwrap().entry(p.map_or(String::new(), |p| p.id.clone())).or_default().clone();
        let _one = lock.lock().await;
        let mut login = cu::read_login(&dir)?;
        let refreshing = !login.fresh(now_ms());
        if refreshing {
            if !allow_refresh { return None }
            let want = if models { "models" } else { "usage" };
            let reply = self.claude_read_with(p, want, Duration::from_secs(30), CLAUDE_REFRESH_GRACE).await;
            let Some(fresh) = cu::read_login(&dir).filter(|l| l.fresh(now_ms())) else {
                return Some(reply.map(ClaudeReply::Cli))
            };
            login = fresh;
        }
        let mut r = get(login.token.clone()).await;
        if matches!(r, Ok((401, _))) {
            if allow_refresh && !refreshing {
                let _ = self.claude_read_with(p, "models", Duration::from_secs(30), CLAUDE_REFRESH_GRACE).await;
            }
            if let Some(again) = cu::read_login(&dir).filter(|l| l.token != login.token && l.fresh(now_ms())) { r = get(again.token).await }
        }
        Some(match r { Ok((200, body)) if body.is_object() => Ok(ClaudeReply::Api(body)), Ok((200, _)) => Err("Claude's usage service answered with something else than usage.".into()), Ok((code, _)) => Err(cu::refusal(code)), Err(e) => Err(e) })
    }
    /// The windows Claude reports for a profile (or the default login), its extra usage, and where they were read; or why there are none.
    async fn claude_usage(&self, p: Option<&Profile>) -> Result<Usage, String> {
        use super::claude_usage as cu;
        let r = match self.oauth_read(p, false, true).await.transpose()? {
            Some(ClaudeReply::Api(body)) => {
                let w = cu::windows(&body);
                return if w.is_empty() { Err(NO_WINDOWS.into()) } else { Ok(Usage { windows: w, extra: cu::extra(&body), source: "claude-oauth-usage" }) }
            }
            Some(ClaudeReply::Cli(reply)) => reply,
            None => self.claude_read(p, "usage").await?,
        };
        if r["rate_limits_available"] != true { return Err(NO_LIMITS.into()) }
        let w = Self::claude_windows(&r);
        if w.is_empty() { Err(NO_WINDOWS.into()) } else { Ok(Usage { windows: w, extra: cu::extra(&r["rate_limits"]), source: "claude-cli-usage" }) }
    }
    /// A gateway account's catalog: the gateway's own models list (read-only, its key), with the efforts Claude Code lists on it for any of them, models_probe.rs
    /// `gateway_catalog`. Err: the gateway refused the key, or neither answered.
    async fn gateway_models(&self, p: &Profile, key: &str) -> Result<(Vec<Value>, bool), String> {
        let get = self.gateway_get.lock().unwrap().clone();
        let api = match get { Some(g) => Some(g(p.base_url.clone(), key.to_string()).await), None => None };
        if let Some(Ok((code @ (401 | 403), _))) = &api { return Err(super::claude_usage::gateway_refusal(*code)) }
        let cli = if p.provider == "claude" {
            self.claude_control(Some(p), "models").await.and_then(|r| r["models"].as_array().cloned()).unwrap_or_default()
        } else {
            vec![]
        };
        let (body, answered, why) = match api {
            Some(Ok((200, b))) => (b, true, String::new()),
            Some(Ok((code, _))) => (Value::Null, false, super::claude_usage::gateway_refusal(code)),
            Some(Err(e)) => (Value::Null, false, e),
            None => (Value::Null, false, "The gateway's models were not read.".into()),
        };
        let rows = super::models_probe::gateway_catalog(&cli, &body);
        if rows.is_empty() && !answered { return Err(if why.is_empty() { "The gateway listed no models.".into() } else { why }) }
        Ok((rows, answered))
    }
    async fn claude_models(&self, p: &Profile) -> Vec<Value> {
        let Some(r) = self.claude_control(Some(p), "models").await else { return vec![] };
        // the CLI's list lags a model the account already has: the API's list (the login's own token, read-only) adds the newest of each family
        // allow_refresh=false: claude_control just ran the CLI in this store, so do not spawn a second CLI if the stored token could not refresh.
        let api = match self.oauth_read(Some(p), true, false).await { Some(Ok(ClaudeReply::Api(b))) => b, _ => Value::Null };
        super::models_probe::claude_extend(r["models"].as_array().cloned().unwrap_or_default(), &api).into_iter().take(40).filter(|x| x["value"].is_string()).map(|x| json!({"id":label(x["value"].as_str().unwrap_or("")),"label":super::models_probe::claude_catalog_label(&x, 64),
            "efforts":x["supportedEffortLevels"].as_array().map(|a| a.iter().take(12).map(|y| json!(label(y.as_str().unwrap_or("")))).collect::<Vec<_>>()).unwrap_or_default()})).collect()
    }
    /// accounts.js claudeWindows: the windows of Claude Code's `get_usage` answer (its `rate_limits` is the usage endpoint's body).
    pub fn claude_windows(reading: &Value) -> Vec<Value> {
        if reading["rate_limits_available"] != true { return vec![] }
        super::claude_usage::windows(&reading["rate_limits"])
    }
    /// accounts.js windows (Codex's rate limits)
    pub fn codex_windows(limits: &Value) -> Vec<Value> {
        let buckets: Vec<(String, Value)> = if let Some(o) = limits["rateLimitsByLimitId"].as_object() { o.iter().map(|(k, v)| (k.clone(), v.clone())).collect() } else if limits["rateLimits"].is_object() { vec![("codex".into(), limits["rateLimits"].clone())] } else { vec![] };
        let mut out = vec![];
        for (key, b) in buckets.into_iter().take(20) {
            if !b.is_object() { continue }
            for kind in ["primary", "secondary"] {
                let w = &b[kind]; let Some(u) = w["usedPercent"].as_f64().filter(|u| (0.0..=100.0).contains(u)) else { continue };
                let name = label(b["limitName"].as_str().or(b["limitId"].as_str()).unwrap_or(&key));
                let mut o = json!({"name":format!("{name}/{kind}"),"scope":label(b["limitId"].as_str().unwrap_or(&key)),"shared":true,"used_percent":u});
                if let Some(r) = w["resetsAt"].as_u64().or_else(|| w["resetsAt"].as_f64().filter(|r| *r >= 0.0).map(|r| r as u64)) { o["resets_at"] = json!(r) }
                if let Some(m) = w["windowDurationMins"].as_f64() { o["window_minutes"] = json!(m) }
                out.push(o);
            }
        }
        out
    }

    /// Who is signed in to this profile, from the provider CLI: the profile updated (epoch moves when the identity does), or why not.
    /// `asked`: the person asked for this check (status): the provider is asked too, however fresh the last reading.
    async fn verify(&self, p: &Profile, new_login: bool) -> Result<Profile, String> { self.verify_k(p, new_login, false).await }
    async fn verify_k(&self, p: &Profile, new_login: bool, asked: bool) -> Result<Profile, String> { self.verify_how(p, new_login, asked).await.map_err(|e| e.said) }
    async fn verify_how(&self, p: &Profile, new_login: bool, asked: bool) -> Result<Profile, Unverified> {
        let limit = { let l = self.check_limits.lock().unwrap(); if new_login { l.1 } else { l.0 } };
        let mut p = p.clone();
        let (identity, fp_identity, mut catalog, mut allowance); let mut limits_read = false; // the allowance is this check's own, not the one from before
        let mut fact = Fact::Unproven;
        let last = |k: &str| latest(&[self.inner.lock().unwrap().refresh_at.get(k).copied().unwrap_or(0), p.allowance.as_ref().and_then(|a| a["at"].as_u64()).unwrap_or(0)], now_s());
        if p.kind == GATEWAY {
            // no sign-in to ask about: the key is in the vault, and the gateway's models list (read-only, no credit spent) proves the gateway takes it. No usage
            // limits are read: a gateway bills per request, and has none of claude.ai's windows.
            let key = self.token(&p.id).filter(|k| !k.is_empty()).ok_or_else(|| GATEWAY_NO_KEY.to_string())?;
            identity = gateway_identity(&p.base_url);
            fp_identity = json!([format!("gateway:{}", p.id), p.base_url]);
            allowance = None;
            let ck = format!("catalog:{}", p.id);
            catalog = if new_login || asked || p.catalog.is_empty() || now_s().saturating_sub(last_of(&self.inner, &ck)) >= 3600 {
                self.inner.lock().unwrap().refresh_at.insert(ck, now_s());
                let (rows, answered) = self.gateway_models(&p, &key).await?;
                if answered { fact = Fact::Proven }
                if !rows.is_empty() { if let Ok(d) = self.directory(&p) { write_gateway_models(&d, &rows) } }
                if rows.is_empty() { p.catalog.clone() } else { rows }
            } else { p.catalog.clone() };
        } else if p.kind == SYNC {
            // the CLI says it runs on the token it was given (`authMethod: oauth_token`; it cannot say whose: the identity is the one the account was made with),
            // and the usage read with it is the provider's answer. No model prompt.
            let (code, data) = self.cli_how(limit, Some(&p), "claude", &["auth", "status"]).await.map_err(|how| Unverified::new("Claude sync token could not be checked", how))?;
            if code != 0 || data["loggedIn"] != true || data["authMethod"] != "oauth_token" { return Err(Unverified::new("Claude Code did not take this account's sync token.", How::status(&data))) }
            let dir = self.directory(&p).map_err(|e| e.to_string())?;
            if data["configDirectory"].as_str().map(|d| crate::plat::fs::canonicalize(d).unwrap_or_else(|_| PathBuf::from(d))) != Some(crate::plat::fs::canonicalize(&dir).unwrap_or(dir)) { return Err(DIRECTORY_ERR.into()) }
            identity = json!({"email":p.identity["email"].as_str().unwrap_or(""),"plan":p.identity["plan"].as_str().unwrap_or(""),"auth":"oauth_token"});
            fp_identity = json!([identity["email"], format!("sync:{}", p.id)]);
            let ck = format!("catalog:{}", p.id);
            catalog = if p.catalog.is_empty() || now_s().saturating_sub(last_of(&self.inner, &ck)) >= 3600 {
                self.inner.lock().unwrap().refresh_at.insert(ck, now_s());
                let c = self.claude_models(&p).await; if c.is_empty() { p.catalog.clone() } else { c }
            } else { p.catalog.clone() };
            allowance = p.allowance.clone();
            let at = last(&format!("usage:{}", p.id));
            if new_login || asked || p.state == "expired" || at == 0 || now_s().saturating_sub(at) >= 300 {
                self.inner.lock().unwrap().refresh_at.insert(format!("usage:{}", p.id), now_s());
                match self.claude_usage(Some(&p)).await {
                    Ok(u) => { fact = Fact::Proven; allowance = Some(u.allowance(now_s(), "")); limits_read = true }
                    Err(reason) => {
                        if fb_auth(&reason) { fact = Fact::Refused } else if reason == NO_WINDOWS || reason == NO_LIMITS { fact = Fact::Proven }
                        if allowance.as_ref().map_or(true, |a| a["state"] != "ok") { allowance = Some(json!({"provider":"claude","state":"unavailable","at":0,"attempted_at":now_s(),"source":"claude-cli-usage","reason":reason,"windows":[]})) }
                    }
                }
            }
            // past its end the token is dead whatever the CLI says
            if p.expires_at > 0 && now_s() >= p.expires_at { fact = Fact::Refused }
        } else if p.provider == "claude" {
            let (code, data) = self.cli_how(limit, Some(&p), "claude", &["auth", "status"]).await.map_err(|how| Unverified::new("Claude subscription sign-in could not be verified", how))?;
            if code != 0 || data["loggedIn"] != true || data["authMethod"] != "claude.ai" { return Err(Unverified::new("Claude subscription sign-in could not be verified; Console profiles and API credentials use a different store.", How::status(&data))) }
            let dir = self.directory(&p).map_err(|e| e.to_string())?;
            if data["configDirectory"].as_str().map(|d| crate::plat::fs::canonicalize(d).unwrap_or_else(|_| PathBuf::from(d))) != Some(crate::plat::fs::canonicalize(&dir).unwrap_or(dir)) { return Err(DIRECTORY_ERR.into()) }
            let org = label(claude_org(&data).unwrap_or(""));
            identity = json!({"email":label(data["email"].as_str().unwrap_or("")),"plan":label(data["subscriptionType"].as_str().unwrap_or("")),"auth":"claude.ai",
                "account":label(data["accountUuid"].as_str().or(data["userId"].as_str()).unwrap_or("")),"org":org});
            fp_identity = json!([identity["email"], label(data["accountUuid"].as_str().or(data["userId"].as_str()).unwrap_or("")), org]);
            // the catalog is read again each hour (a model the provider adds shows without a restart), and the old one stays when the read gives none
            let ck = format!("catalog:{}", p.id);
            catalog = if p.catalog.is_empty() || now_s().saturating_sub(last_of(&self.inner, &ck)) >= 3600 {
                self.inner.lock().unwrap().refresh_at.insert(ck, now_s());
                let c = self.claude_models(&p).await; if c.is_empty() { p.catalog.clone() } else { c }
            } else { p.catalog.clone() };
            allowance = p.allowance.clone();
            let at = last(&format!("usage:{}", p.id));
            // a login found dead is read every check: the usage read is the one request that proves it works again (no inference request is made)
            if new_login || asked || p.state == "expired" || at == 0 || now_s().saturating_sub(at) >= 300 {
                self.inner.lock().unwrap().refresh_at.insert(format!("usage:{}", p.id), now_s());
                let read = self.claude_usage(Some(&p)).await;
                // an answer without windows is still an answer the provider gave with this login
                match &read { Ok(_) => fact = Fact::Proven, Err(reason) if fb_auth(reason) => fact = Fact::Refused, Err(reason) if reason == NO_WINDOWS || reason == NO_LIMITS => fact = Fact::Proven, Err(_) => {} }
                match read {
                    Ok(u) => { allowance = Some(u.allowance(now_s(), "")); limits_read = true }
                    Err(reason) => {
                        if allowance.as_ref().map_or(true, |a| a["state"] != "ok") { allowance = Some(json!({"provider":"claude","state":"unavailable","at":0,"attempted_at":now_s(),"source":"claude-cli-usage","reason":reason,"windows":[]})) }
                    }
                }
            }
        } else {
            let prog = (self.resolve)("codex").map_err(|said| Unverified { said, how: How::NotFound })?;
            let mut rpc = Rpc::open(&prog, &self.environment(Some(&p)).map_err(|_| Unverified::new("Codex could not start", How::NoStore))?, true).await.map_err(|how| Unverified::new("Codex could not start", how))?;
            // after a sign-in the limit is over both answers; a routine check has it for each
            let by = tokio::time::Instant::now() + limit;
            let left = || if new_login { by.saturating_duration_since(tokio::time::Instant::now()) } else { limit };
            let r = async {
                rpc.initialize_in(left()).await?;
                let a = rpc.request_in("account/read", json!({"refreshToken":false}), left()).await?;
                if a["account"]["type"] != "chatgpt" { return Err(How::Answer) }
                let ident = json!({"email":label(a["account"]["email"].as_str().unwrap_or("")),"plan":label(a["account"]["planType"].as_str().unwrap_or("")),"auth":"chatgpt","account":label(a["workspaceRouting"]["chatgptAccountId"].as_str().unwrap_or(""))});
                let at = last(&format!("usage:{}", p.id));
                let fresh = !new_login && !asked && p.state != "expired" && at != 0 && now_s().saturating_sub(at) < 300;
                if !fresh { self.inner.lock().unwrap().refresh_at.insert(format!("usage:{}", p.id), now_s()); }
                let limits = if fresh { None } else { rpc.request("account/rateLimits/read", json!({}), 12).await.ok() };
                let fp = json!([ident["email"], label(a["workspaceRouting"]["chatgptAccountId"].as_str().unwrap_or(""))]);
                let cat: Vec<Value> = if fresh { p.catalog.clone() } else {
                    rpc.request("model/list", json!({"limit":100,"includeHidden":false}), 12).await.ok().map(|m| m["data"].as_array().cloned().unwrap_or_default().into_iter().take(40).filter(|x| x["model"].is_string()).map(|x| json!({"id":label(x["model"].as_str().unwrap_or("")),"label":label(x["displayName"].as_str().or(x["model"].as_str()).unwrap_or("")),
                        "efforts":x["supportedReasoningEfforts"].as_array().map(|a| a.iter().take(12).map(|y| json!(label(y["reasoningEffort"].as_str().or(y.as_str()).unwrap_or("")))).collect::<Vec<_>>()).unwrap_or_default()})).collect()).unwrap_or_default() };
                let windows = limits.as_ref().map(Self::codex_windows).unwrap_or_default(); let n = now_s();
                let read = !fresh && !windows.is_empty(); let al = if !read { p.allowance.clone() } else { Some(json!({"provider":"codex","state":"ok","at":n,"attempted_at":n,"auth":"chatgpt","source":"codex-app-server","windows":windows})) };
                Ok::<_, How>((ident, fp, cat, al, limits.is_some(), read))
            }.await;
            rpc.close().await;
            let (i, f, c, a, answered, read) = r.map_err(|how| Unverified::new("Codex ChatGPT sign-in could not be verified", if let How::Limit(_) = how { How::Limit(limit) } else { how }))?;
            identity = i; fp_identity = f; catalog = c; allowance = a; limits_read = read; if answered { fact = Fact::Proven }
        }
        if !fp_identity.as_array().map_or(false, |a| a.iter().any(|x| x.as_str().map_or(false, |s| !s.is_empty()))) { return Err("Provider did not report a verifiable account identity".into()) }
        let digest = fingerprint(&p.id, &fp_identity);
        // Claude status can omit the account UUID. Re-read the account and org even
        // when the display fields are unchanged. Never use the previous store as
        // evidence for the new login, or the new store as proof of an old epoch.
        let claude = p.provider == "claude" && p.kind.is_empty();
        let current = if claude {
            let user = identity["account"].as_str().unwrap_or("");
            let org = identity["org"].as_str().unwrap_or("");
            if !user.is_empty() && !org.is_empty() {
                fingerprint(&p.id, &json!([p.provider, user, org]))[..32].to_string()
            } else {
                self.store_identity(&p, &digest)
            }
        } else { String::new() };
        // A partial read during a CLI rewrite cannot establish a new identity.
        // Keep the last verified epoch and refuse the launch until a fresh check.
        if claude && !new_login && !p.who.is_empty() && current.is_empty() {
            return Err(Unverified::new(IDENTITY_CHANGED, How::Unreadable))
        }
        let other = if claude && !p.who.is_empty() {
            p.who != current
        } else {
            !p.fingerprint.is_empty() && p.fingerprint != digest
        };
        // Sync token renewals retain the fixed identity. Explicit logins still
        // retire the old session. sameEpochs carries proven bindings forward.
        // (signed in as somebody else, and their limits did not come: the last one's are not theirs)
        if p.kind != SYNC && (new_login || other) { p.next_epoch(); if !new_login { catalog = vec![]; allowance = None; } else if other && !limits_read && allowance == p.allowance { allowance = None } }
        p.fingerprint = digest; p.identity = identity; p.catalog = catalog; p.allowance = allowance; p.checked_at = now_s();
        if claude { p.who = current } else if p.who.is_empty() { p.who = self.who_of(&p) }
        if fact == Fact::Proven { p.proven_at = now_s() }
        p.state = after(if new_login { "unchecked" } else { &p.state }, fact).into();
        if p.state == "expired" { if p.expired_at == 0 { p.expired_at = now_s() } p.message = EXPIRED_SHORT.into() } else { p.expired_at = 0; p.message.clear() }
        Ok(p)
    }
}

pub fn parse_iso(s: &str) -> Option<u64> {
    // 2026-11-05T12:00:00Z or with fractional seconds / +00:00
    let t = s.trim(); if t.len() < 20 { return None }
    let (y, mo, d, h, mi, se): (i64, i64, i64, i64, i64, i64) = (t.get(0..4)?.parse().ok()?, t.get(5..7)?.parse().ok()?, t.get(8..10)?.parse().ok()?, t.get(11..13)?.parse().ok()?, t.get(14..16)?.parse().ok()?, t.get(17..19)?.parse().ok()?);
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let days = 365 * y2 + y2 / 4 - y2 / 100 + y2 / 400 + (153 * m2 + 2) / 5 + d - 719469 + 0;
    u64::try_from(days * 86400 + h * 3600 + mi * 60 + se).ok()
}

/// Why profile `id` takes no new op now (None: it may start). `check_busy`: a turn running on it is a refusal too.
fn busy_refusal(g: &Inner, id: &str, check_busy: bool) -> Option<&'static str> {
    match g.jobs.get(id) { Some(j) if j.starts_with("attempt:") => return Some(SIGNING_IN), Some(_) => return Some(CHECKING), None => {} }
    if g.launching.get(id).copied().unwrap_or(0) > 0 { return Some(STARTING) }
    if check_busy && g.busy.get(id).copied().unwrap_or(0) > 0 { return Some(TURN_RUNNING) }
    None
}
/// An op in progress on a profile (`Accounts::hold`): its job is ended when this drops, however the op ends.
struct Job<'a> { a: &'a Accounts, id: String, what: String }
impl Drop for Job<'_> { fn drop(&mut self) { self.a.end(&self.id, &self.what) } }

// ---- the snapshot and the ops ----

#[derive(Debug)]
pub struct LaunchPlan { pub program: PathBuf, pub env: Vec<(String, String)>, pub args: Vec<String> }

impl Accounts {
    /// Current snapshot revision counter (cheap lock-only read so watch loops avoid re-serializing unchanged snapshots).
    pub fn revision(&self) -> u64 { self.inner.lock().unwrap().revision }
    pub fn snapshot(&self) -> Value {
        let g = self.inner.lock().unwrap();
        let profiles: Vec<Value> = g.profiles.iter().map(|p| { let mut o = p.public(); if g.default_login.get(&p.provider).map_or(false, |d| same_login(d, &o)) { o["sameAsDefault"] = json!(true) } o }).collect();
        json!({"version":1,"revision":g.revision,"default_allowance":g.default_allowance,"default_allowance_codex":g.default_codex_allowance,"default_login":g.default_login,"error":g.load_error,"profiles":profiles,
            "attempts":g.attempts.iter().map(|a| json!({"id":a.id,"profile":a.profile,"state":a.state,"url":a.url,"userCode":a.user_code,"expiresAt":a.expires_at,"message":a.message,
                // the link and the code stay as they are beside it: a window from before this shows what it always did
                "checking":a.checking && matches!(a.state.as_str(), "starting" | "waiting")})).collect::<Vec<_>>()})
    }
    fn profile(&self, id: &str) -> Result<Profile, ()> { let g = self.inner.lock().unwrap(); if !g.load_error.is_empty() { return Err(()) } g.profiles.iter().find(|p| p.id == id).cloned().ok_or(()) }
    fn with_profile<T>(&self, id: &str, f: impl FnOnce(&mut Profile, &mut Inner) -> T) -> Option<T> {
        let mut g = self.inner.lock().unwrap(); let i = g.profiles.iter().position(|p| p.id == id)?;
        let mut p = g.profiles[i].clone(); let r = f(&mut p, &mut g); if let Some(slot) = g.profiles.iter_mut().find(|x| x.id == id) { *slot = p } Some(r)
    }
    fn busy(&self, id: &str) -> bool { self.inner.lock().unwrap().busy.get(id).copied().unwrap_or(0) > 0 }
    /// A provider child of this profile is running (a turn): the agents say so, and a disconnect or remove waits.
    pub fn child_started(&self, id: &str) { *self.inner.lock().unwrap().busy.entry(id.to_string()).or_insert(0) += 1 }
    /// A turn's provider said this login is dead (fallback.rs `auth_failure`): the profile is to be signed in again, and says so until a sign-in or a request the provider
    /// answers proves otherwise. Only at the epoch the turn ran on. True when this changed it.
    pub fn expire(&self, id: &str, epoch: u64) -> bool {
        let mut changed = false;
        let apply = |g: &mut Inner, changed: &mut bool| {
            let Some(p) = g.profiles.iter_mut().find(|p| p.id == id && p.epoch == epoch) else { return };
            let next = after(&p.state, Fact::TurnRefused);
            if p.state == "connecting" { for a in g.attempts.iter_mut().filter(|a| a.profile == id && a.previous_state != "disconnected") { a.previous_state = "expired".into() } return }
            if next != p.state { p.state = next.into(); p.expired_at = now_s(); p.message = EXPIRED_SHORT.into(); *changed = true }
        };
        if self.mutate_save(|g| apply(g, &mut changed)).is_err() { let mut g = self.inner.lock().unwrap(); apply(&mut g, &mut changed); g.revision += 1; }
        changed
    }
    /// The profile's state now ("" when there is none).
    pub fn state_of(&self, id: &str) -> String { self.inner.lock().unwrap().profiles.iter().find(|p| p.id == id).map(|p| p.state.clone()).unwrap_or_default() }
    /// Thread `th`'s provider process runs on profile `id` from now on (accounts_hub::Busy::for_thread): the token ends it in `run_off`, and only it, so the guard of a process
    /// that was replaced cannot clear its successor's record.
    pub fn run_on(&self, th: &str, id: &str) -> u64 { let mut g = self.inner.lock().unwrap(); g.runs_seq += 1; let t = g.runs_seq; g.runs_on.insert(th.to_string(), (id.to_string(), t)); t }
    pub fn run_off(&self, th: &str, token: u64) { let mut g = self.inner.lock().unwrap(); if g.runs_on.get(th).map_or(false, |(_, t)| *t == token) { g.runs_on.remove(th); } }
    /// Tests: a routine check (the 5-minute refresh) holds profile `id` until `release_check`, so a start on it waits in launch_plan, running and on no login. Taken once the
    /// profile is free: the hub's own refresh checks a planted profile on its first tick, and under load that check can still be running here (it failed a full gate).
    #[cfg(test)] pub async fn hold_check(&self, id: &str) -> bool {
        let end = std::time::Instant::now() + Duration::from_secs(120);
        loop { if self.begin(id, "refresh", false).is_ok() { return true } if std::time::Instant::now() >= end { return false } tokio::time::sleep(Duration::from_millis(20)).await }
    }
    #[cfg(test)] pub fn release_check(&self, id: &str) { self.end(id, "refresh") }
    #[cfg(test)] pub fn waiting_on_check(&self, id: &str) -> bool { self.inner.lock().unwrap().waiting_check.get(id).copied().unwrap_or(0) > 0 }
    /// The profile thread `th`'s live provider process runs on; None while none runs on a saved profile (a turn still choosing its login, or one on the CLI's own).
    pub fn runs_on(&self, th: &str) -> Option<String> { self.inner.lock().unwrap().runs_on.get(th).map(|(id, _)| id.clone()) }
    pub fn child_ended(&self, id: &str) { let mut g = self.inner.lock().unwrap(); if let Some(n) = g.busy.get_mut(id) { *n = n.saturating_sub(1); if *n == 0 { g.busy.remove(id); } } }

    /// A request on a profile: refused while another is in progress, or a launch is queued (accounts.js `jobs` / `launchQueues`). `check_busy`: also while a provider
    /// child (a turn) runs on it; refresh asks that (login checks `busy` and `launching` itself in `start`, disconnect and remove check it themselves), a status and a rename do not.
    /// Err: why, in the words Settings shows (#1108: a refusal said only "Account operation failed").
    fn begin(&self, id: &str, what: &str, check_busy: bool) -> Result<(), &'static str> {
        let mut g = self.inner.lock().unwrap();
        if let Some(why) = busy_refusal(&g, id, check_busy) { return Err(why) }
        g.jobs.insert(id.to_string(), what.to_string()); Ok(())
    }
    fn end(&self, id: &str, what: &str) { let mut g = self.inner.lock().unwrap(); if g.jobs.get(id).map(String::as_str) == Some(what) { g.jobs.remove(id); } }
    /// `begin`, ended when the guard drops: an op that fails, times out or whose future is dropped never leaves the account marked in progress (#1108).
    fn hold(&self, id: &str, what: &str, check_busy: bool) -> Result<Job<'_>, &'static str> { self.begin(id, what, check_busy)?; Ok(Job { a: self, id: id.to_string(), what: what.to_string() }) }

    /// One account request (accounts.js `request`): the snapshot after it; a failure is the snapshot with the generic error.
    pub async fn request(self: &Arc<Self>, r: &Value) -> Value {
        match self.request_inner(r).await {
            Ok(v) => v,
            Err(Some(msg)) => { let mut s = self.snapshot(); s["error"] = json!(msg); s }
            Err(None) => { let mut s = self.snapshot(); s["error"] = json!(GENERIC); s }
        }
    }
    /// Kick off single-flight background status checks for any saved profiles still in
    /// `unchecked` (or `expired` with `checked_at == 0`) without blocking the caller.
    /// Returns the number of profiles newly scheduled.
    pub fn spawn_reverify_unchecked(self: &Arc<Self>) -> usize {
        let now = now_s();
        let todo: Vec<String> = {
            let mut g = self.inner.lock().unwrap();
            if !g.load_error.is_empty() { return 0; }
            let ids: Vec<String> = g.profiles.iter()
                .filter(|p| {
                    (p.state == "unchecked" || (p.state == "expired" && p.checked_at == 0))
                        && !g.jobs.contains_key(&p.id)
                        && !g.reverify.contains(&p.id)
                        && g.refresh_at.get(&format!("noanswer:{}", p.id)).map_or(true, |at| now.saturating_sub(*at) >= ASK_AGAIN_S)
                })
                .map(|p| p.id.clone())
                .collect();
            for id in &ids {
                g.reverify.insert(id.clone());
            }
            ids
        };
        let count = todo.len();
        if count == 0 { return 0; }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            let mut g = self.inner.lock().unwrap();
            for id in &todo { g.reverify.remove(id); }
            return 0;
        };
        struct ReverifyGuard { me: Arc<Accounts>, id: String }
        impl Drop for ReverifyGuard {
            fn drop(&mut self) {
                self.me.inner.lock().unwrap().reverify.remove(&self.id);
                self.me.rev_notify.notify_waiters();
            }
        }
        let me = Arc::clone(self);
        rt.spawn(async move {
            let futs = todo.into_iter().map(|id| {
                let me = Arc::clone(&me);
                async move {
                    let _guard = ReverifyGuard { me: Arc::clone(&me), id: id.clone() };
                    let req = json!({"op":"status","profile":id});
                    let _ = Box::pin(me.request_inner(&req)).await;
                }
            });
            futures_util::future::join_all(futs).await;
        });
        count
    }

    /// Kick off a single-flight background status check for one profile without blocking the caller.
    /// Returns `true` if a new background check was spawned, `false` if one is already in flight
    /// (or the profile/runtime is unavailable).
    pub fn spawn_status_bg(self: &Arc<Self>, pid: &str, asked: bool) -> bool {
        {
            let mut g = self.inner.lock().unwrap();
            if !g.load_error.is_empty()
                || g.jobs.contains_key(pid)
                || g.reverify.contains(pid)
                || !g.profiles.iter().any(|p| p.id == pid)
            {
                return false;
            }
            g.reverify.insert(pid.to_string());
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.inner.lock().unwrap().reverify.remove(pid);
            return false;
        };
        struct ReverifyGuard { me: Arc<Accounts>, id: String }
        impl Drop for ReverifyGuard {
            fn drop(&mut self) {
                self.me.inner.lock().unwrap().reverify.remove(&self.id);
                self.me.rev_notify.notify_waiters();
            }
        }
        let me = Arc::clone(self);
        let id = pid.to_string();
        rt.spawn(async move {
            let _guard = ReverifyGuard { me: Arc::clone(&me), id: id.clone() };
            let req = json!({"op": "status", "profile": id, "asked": asked});
            let _ = Box::pin(me.request_inner(&req)).await;
        });
        true
    }

    async fn request_inner(self: &Arc<Self>, r: &Value) -> Result<Value, Option<String>> {
        let op = r["op"].as_str().ok_or(None)?;
        if !self.inner.lock().unwrap().load_error.is_empty() { return Err(None) }
        if op == "list" {
            // Kick off concurrent single-flight background status checks for unchecked profiles
            // instead of stalling `rpc.accounts {op: "list"}` on synchronous CLI subprocesses.
            self.spawn_reverify_unchecked();
            return Ok(self.snapshot());
        }
        if op == "add" && r["kind"] == GATEWAY { return self.add_gateway(r).await }
        if op == "add" || op == "synctoken" {
            // synctoken: a sync account made from a connected Claude account (its name and who it is), and its `claude setup-token` started at once
            let from = if op == "synctoken" { let f = self.profile(r["profile"].as_str().unwrap_or("")).map_err(|_| None)?; if f.provider != "claude" || f.kind == SYNC || f.state != "connected" { return Err(None) } Some(f) } else { None };
            let sync = from.is_some() || r["kind"] == SYNC;
            let provider = if from.is_some() { "claude" } else { r["provider"].as_str().unwrap_or("") };
            let lab = match &from { Some(f) => label(&format!("{} sync", f.label)), None => label(r["label"].as_str().unwrap_or("")) };
            // `unnamed`: no name was given; it is named after its email once signed in (`finish`)
            let lab = if lab.is_empty() && r["unnamed"] == true && from.is_none() { UNNAMED.to_string() } else { lab };
            let identity = match &from { Some(f) => json!({"email":f.identity["email"],"plan":f.identity["plan"],"auth":"oauth_token"}), None if sync => json!({"email":label(r["email"].as_str().unwrap_or("")),"plan":"","auth":"oauth_token"}), None => json!({}) };
            let p = {
                let mut g = self.inner.lock().unwrap();
                if !matches!(provider, "claude" | "codex") || (sync && provider != "claude") || lab.is_empty() { return Err(None) }
                if g.profiles.len() >= MOST { return Err(Some(FULL.into())) }
                let p = Profile { id: new_id(), provider: provider.into(), label: lab, epoch: 1, state: "disconnected".into(), identity, kind: if sync { SYNC.into() } else { String::new() }, ..Profile::default() };
                self.directory(&p).map_err(|_| None)?;
                g.profiles.push(p.clone()); if self.save(&mut g).is_err() { g.profiles.pop(); return Err(None) } p
            };
            // synctoken, or an add that asks (`start`, Settings' Add Claude (sync)): its sign-in starts at once
            if from.is_some() || (sync && r["start"] == true) { self.start(&p, "sync").await.map_err(|why| why.map(str::to_string))?; }
            let mut s = self.snapshot(); s["made"] = json!(p.id); return Ok(s);
        }
        let pid = r["profile"].as_str().unwrap_or("").to_string();
        let p = self.profile(&pid).map_err(|_| None)?;
        match op {
            "cancel" => {
                let aid = r["attempt"].as_str().unwrap_or("");
                let tx = { let g = self.inner.lock().unwrap(); if !g.attempts.iter().any(|a| a.id == aid && a.profile == pid) { return Err(None) } g.cmds.get(aid).cloned() };
                self.cancel(aid, "cancelled", ""); if let Some(t) = tx { let _ = t.send(Cmd::Cancel); } return Ok(self.snapshot());
            }
            "respond" => {
                let aid = r["attempt"].as_str().unwrap_or(""); let code = r["code"].as_str().unwrap_or("");
                let (att, tx) = { let g = self.inner.lock().unwrap(); (g.attempts.iter().find(|a| a.id == aid).cloned(), g.cmds.get(aid).cloned()) };
                let ok = att.as_ref().map_or(false, |a| g_job_is(&self.inner, &pid, aid) && a.state == "waiting" && now_ms() < a.expires_at) && p.provider == "claude" && code.len() <= 4096 && !code.contains(['\r', '\n', '\0']);
                if !ok { return Err(None) }
                let att = att.unwrap();
                let error = claude_code_error(&att.url, code);
                if !error.is_empty() { { let mut g = self.inner.lock().unwrap(); if let Some(a) = g.attempts.iter_mut().find(|a| a.id == aid) { a.message = error.into() } g.revision += 1; } let mut s = self.snapshot(); s["error"] = json!(error); return Ok(s) }
                { let mut g = self.inner.lock().unwrap(); if let Some(a) = g.attempts.iter_mut().find(|a| a.id == aid) { a.message.clear() } g.revision += 1; }
                // Claude validates its own OAuth state and code; no callback is fetched here
                if let Some(t) = tx { let _ = t.send(Cmd::Respond(code.trim().to_string())); }
                return Ok(self.snapshot());
            }
            // a gateway has no sign-in: its key was given when it was added
            "login" if p.kind == GATEWAY => return Err(Some("A gateway account has no sign-in. To change its key, delete it and add it again.".into())),
            "login" => { self.start(&p, if p.kind == SYNC { "sync" } else { r["mode"].as_str().unwrap_or("device") }).await.map_err(|why| why.map(str::to_string))?; return Ok(self.snapshot()) }
            "status" if r["bg"] == true => {
                self.spawn_status_bg(&pid, r["asked"] == true);
                return Ok(self.snapshot());
            }
            _ => {}
        }
        // Delete is the way out of a stuck sign-in: its attempt is ended first (its child is told to stop), and a job left behind by an attempt that is gone is dropped
        if op == "remove" {
            let attempts: Vec<(String, Option<mpsc::UnboundedSender<Cmd>>)> = { let g = self.inner.lock().unwrap(); g.attempts.iter().filter(|a| a.profile == pid).map(|a| (a.id.clone(), g.cmds.get(&a.id).cloned())).collect() };
            for (aid, tx) in attempts { self.cancel(&aid, "cancelled", ""); if let Some(t) = tx { let _ = t.send(Cmd::Cancel); } }
            { let mut g = self.inner.lock().unwrap(); if g.jobs.get(&pid).map_or(false, |j| j.starts_with("attempt:")) { g.jobs.remove(&pid); } }
        }
        let job = self.hold(&pid, "status", false).map_err(|why| Some(why.to_string()))?;
        // why an op inside was refused (a turn running on the account), said instead of the generic failure
        let refused = std::sync::atomic::AtomicBool::new(false);
        let turn_runs = || { refused.store(true, std::sync::atomic::Ordering::Relaxed); Err(()) };
        let res: Result<(), ()> = async {
            match op {
                "status" => {
                    let from = std::time::Instant::now();
                    match self.verify_how(&p, false, r["asked"] == true).await {
                        Ok(np) => { self.update(&pid, |slot| *slot = merge_checked(slot, np))?; }
                        // a dead login stays one to sign in again: the CLI no longer naming anyone does not make it a disconnect
                        // a gateway keeps who it is (its host) and says why: the reason never holds its key
                        Err(why) if p.kind == GATEWAY => { let _ = self.update(&pid, |slot| { slot.state = "disconnected".into(); slot.catalog = vec![]; slot.allowance = None; slot.message = label(&why.said); slot.expired_at = 0; }); }
                        // no answer is nothing said about the login: it stays as it was, and a later check asks again
                        Err(why) if why.how.silent() => {
                            eprintln!("accounts: a check of a {} account got no answer after {} ms: {}", p.provider, from.elapsed().as_millis(), why.how);
                            self.inner.lock().unwrap().refresh_at.insert(format!("noanswer:{pid}"), now_s());
                            let _ = self.update(&pid, |slot| if slot.state != "expired" { slot.message = NO_ANSWER.into() });
                        }
                        Err(_) => { let _ = self.update(&pid, |slot| { if after(&slot.state, Fact::NoLogin) == "expired" { slot.checked_at = now_s(); return } slot.state = "disconnected".into(); slot.identity = json!({}); slot.catalog = vec![]; slot.allowance = None; slot.message = "Account status could not be verified.".into(); slot.expired_at = 0; slot.checked_at = now_s(); }); }
                    }
                    Ok(())
                }
                "disconnect" if p.kind == SYNC || p.kind == GATEWAY => {
                    // a sync token is not a login the CLI can sign out of: it is forgotten here (on a machine that made it, its linked machines forget it too)
                    if self.busy(&pid) { return turn_runs() }
                    self.update(&pid, |slot| { slot.state = "disconnected".into(); slot.catalog = vec![]; slot.allowance = None; slot.made_at = 0; slot.expires_at = 0; })?;
                    let t = self.tokens.lock().unwrap().clone(); t.del(&pid); Ok(())
                }
                "disconnect" => {
                    if self.busy(&pid) { return turn_runs() }
                    let who = if p.who.is_empty() { self.who_of(&p) } else { p.who.clone() }; // read before the CLI forgets it: the same person may sign in again
                    if p.provider == "claude" { let (code, _) = self.cli(Some(&p), "claude", &["auth", "logout"]).await?; if code != 0 { return Err(()) } }
                    else { let prog = (self.resolve)("codex").map_err(|_| ())?; let mut rpc = Rpc::open(&prog, &self.environment(Some(&p))?, true).await.map_err(|_| ())?; let r = async { rpc.initialize().await?; rpc.request("account/logout", json!({}), 12).await.map(|_| ()) }.await; rpc.close().await; r?; }
                    // the registry is written first: a store is removed only once the file no longer names it
                    self.update(&pid, |slot| { slot.who = who; slot.next_epoch(); slot.state = "disconnected".into(); slot.fingerprint.clear(); slot.identity = json!({}); slot.catalog = vec![]; slot.allowance = None; })?;
                    self.remove_store(&pid, &p.store); Ok(())
                }
                "rename" => { let l = label(r["label"].as_str().unwrap_or("")); if l.is_empty() { return Err(()) } self.update(&pid, |slot| slot.label = l) }
                "remove" => {
                    if self.busy(&pid) { return turn_runs() }
                    let base = self.root.join(&pid); private_dir(&base).map_err(|_| ())?;
                    // its sign-in goes first and the list after it: a hub that ends in between shows an account that is signed out, and can be removed again
                    self.update(&pid, |slot| { slot.state = "disconnected".into(); slot.catalog = vec![]; slot.allowance = None; slot.made_at = 0; slot.expires_at = 0; slot.message = String::new(); })?;
                    if p.kind == SYNC || p.kind == GATEWAY { let t = self.tokens.lock().unwrap().clone(); t.del(&pid); }
                    let _ = std::fs::remove_dir_all(&base); if base.exists() { return Err(()) }
                    #[cfg(test)] if p.label == "cut here" { return Err(()) }
                    self.mutate_save(|g| { g.profiles.retain(|x| x.id != pid); g.attempts.retain(|a| a.profile != pid); })
                }
                _ => Err(()),
            }
        }.await;
        drop(job);
        res.map(|_| self.snapshot()).map_err(|_| refused.load(std::sync::atomic::Ordering::Relaxed).then(|| TURN_RUNNING.to_string()))
    }
    /// Add a gateway account (`{op: add, provider: claude|codex, kind: gateway, label, baseUrl, key}`): its URL in the registry, its key in the vault, then checked at once (its
    /// models list). The key is never in the reply, the registry or a log; a refusal says only which part was wrong.
    async fn add_gateway(self: &Arc<Self>, r: &Value) -> Result<Value, Option<String>> {
        let provider = match r["provider"].as_str().unwrap_or("claude") {
            "" | "claude" => "claude",
            "codex" => "codex",
            _ => return Err(None),
        };
        let given = r["baseUrl"].as_str().map(str::trim).filter(|u| !u.is_empty()).unwrap_or_else(|| default_gateway_url(provider));
        let url = gateway_url(given);
        if url.is_empty() { return Err(Some("The gateway address must be an https:// URL (http:// only on this computer), with no user, query or fragment in it.".into())) }
        let key = r["key"].as_str().unwrap_or("").trim().to_string();
        if !gateway_key_ok(&key) { return Err(Some("Paste the gateway's API key (no spaces).".into())) }
        let lab = label(r["label"].as_str().unwrap_or(""));
        let lab = if lab.is_empty() { if gateway_host(&url) == "openrouter.ai" { "OpenRouter".to_string() } else { gateway_host(&url) } } else { lab };
        let p = {
            let mut g = self.inner.lock().unwrap();
            if g.profiles.len() >= MOST { return Err(Some(FULL.into())) }
            let p = Profile { id: new_id(), provider: provider.into(), label: lab, epoch: 1, state: "unchecked".into(), identity: gateway_identity(&url), kind: GATEWAY.into(), base_url: url, ..Profile::default() };
            self.directory(&p).map_err(|_| None)?;
            g.profiles.push(p.clone()); if self.save(&mut g).is_err() { g.profiles.pop(); return Err(None) } p
        };
        let t = self.tokens.lock().unwrap().clone();
        if !t.put(&p.id, &p.label, &key) {
            let _ = self.mutate_save(|g| g.profiles.retain(|x| x.id != p.id)); let _ = std::fs::remove_dir_all(self.root.join(&p.id));
            return Err(Some("The API key could not be kept in this hub's vault (it may be locked).".into()))
        }
        drop(key);
        // checked as a new login: its epoch moves once, as a sign-in's does, and its models are read
        let job = self.hold(&p.id, "status", false).map_err(|why| Some(why.to_string()))?;
        match self.verify(&p, true).await {
            Ok(np) => { let _ = self.update(&p.id, |slot| *slot = merge_checked(slot, np)); }
            Err(why) => { let _ = self.update(&p.id, |slot| { slot.state = "disconnected".into(); slot.message = label(&why); }); }
        }
        drop(job);
        let mut s = self.snapshot(); s["made"] = json!(p.id); Ok(s)
    }
    // ---- sign-in attempts ----
    /// Err(Some(why)) when refused because something else is running on the account, Err(None) for any other failure.
    async fn start(self: &Arc<Self>, p: &Profile, mode: &str) -> Result<(), Option<&'static str>> {
        let aid = new_id();
        let (rx, cand) = {
            let mut g = self.inner.lock().unwrap();
            let live: Vec<String> = g.jobs.iter().filter(|(_, v)| v.starts_with("attempt:")).map(|(k, _)| k.clone()).collect();
            g.attempts.retain(|a| live.contains(&a.profile));
            // a dead login is signed in again even while a process of it lives: that process can do nothing with it, and the new sign-in has a store of its own
            let dead = g.profiles.iter().any(|x| x.id == p.id && x.state == "expired");
            if let Some(why) = busy_refusal(&g, &p.id, !dead) { return Err(Some(why)) }
            if g.attempts.len() >= 8 { return Err(None) }
            // a sync account's store holds no credentials (its sessions only): a new token keeps it
            let store = if p.kind == SYNC { p.store.clone() } else { aid.clone() };
            let cand = Profile { store: store.clone(), ..p.clone() };
            g.attempts.push(Attempt { id: aid.clone(), profile: p.id.clone(), state: "starting".into(), url: String::new(), user_code: String::new(), expires_at: now_ms() + 600_000, message: String::new(), previous_state: p.state.clone(), store, checking: false });
            g.jobs.insert(p.id.clone(), format!("attempt:{aid}"));
            if let Some(slot) = g.profiles.iter_mut().find(|x| x.id == p.id) { slot.state = "connecting".into() }
            g.revision += 1;
            let (tx, rx) = mpsc::unbounded_channel(); g.cmds.insert(aid.clone(), tx); (rx, cand)
        };
        let me = self.clone(); let mode = mode.to_string();
        tokio::spawn(async move { me.run_attempt(aid, cand, mode, rx).await });
        Ok(())
    }
    fn current(&self, aid: &str) -> Option<Attempt> { let g = self.inner.lock().unwrap(); let a = g.attempts.iter().find(|a| a.id == aid)?.clone(); if g.jobs.get(&a.profile).map(String::as_str) == Some(format!("attempt:{aid}").as_str()) { Some(a) } else { None } }
    fn set_waiting(&self, aid: &str, url: String, code: String) { let mut g = self.inner.lock().unwrap(); if let Some(a) = g.attempts.iter_mut().find(|a| a.id == aid) { a.url = url; a.user_code = code; a.state = "waiting".into(); } g.revision += 1; }
    fn set_checking(&self, aid: &str) { let mut g = self.inner.lock().unwrap(); if let Some(a) = g.attempts.iter_mut().find(|a| a.id == aid) { a.checking = true; a.message.clear(); } g.revision += 1; }
    fn cancel(&self, aid: &str, state: &str, reason: &str) { self.end_as(aid, state, if state == "failed" { failure_text(reason) } else { String::new() }) }
    /// A sync sign-in that failed: why, in this page's words, then the line the CLI itself showed (no token is ever in it: [`said_line`]).
    fn cancel_said(&self, aid: &str, reason: &str, said: &str) {
        let why = match reason {
            "code_rejected" => "Claude did not accept that code. It may be incomplete, expired, already used, or from an earlier sign-in. Press Make the sync token and paste the code from that new sign-in.",
            "no_answer" => "Claude Code did not finish the sign-in after the code was sent. Press Make the sync token to try again.",
            "" => "The sync token could not be made. Press Make the sync token to try again.",
            r => return self.end_as(aid, "failed", with_said(&failure_text(r), said)),
        };
        self.end_as(aid, "failed", with_said(why, said))
    }
    fn end_as(&self, aid: &str, state: &str, message: String) {
        let mut g = self.inner.lock().unwrap();
        let Some(i) = g.attempts.iter().position(|a| a.id == aid) else { return };
        let prof = g.attempts[i].profile.clone();
        if g.jobs.get(&prof).map(String::as_str) != Some(format!("attempt:{aid}").as_str()) { return }
        g.jobs.remove(&prof);
        let prev = g.attempts[i].previous_state.clone();
        { let a = &mut g.attempts[i]; a.state = state.into(); a.url.clear(); a.user_code.clear(); a.message = message; }
        if let Some(slot) = g.profiles.iter_mut().find(|p| p.id == prof) { slot.state = prev }
        g.revision += 1; g.cmds.remove(aid);
        // the candidate store is removed when the attempt's child is gone (`discard`): a CLI finishing a sign-in must not recreate credentials after the delete
    }
    /// The attempt ended and its provider child with it: its candidate store goes unless it became the profile's.
    fn discard(&self, aid: &str) {
        let (prof, store, active, done) = { let g = self.inner.lock().unwrap(); let Some(a) = g.attempts.iter().find(|a| a.id == aid) else { return };
            (a.profile.clone(), a.store.clone(), g.profiles.iter().find(|p| p.id == a.profile).map(|p| p.store.clone()).unwrap_or_default(), a.state == "done") };
        if !done && store != active { self.remove_store(&prof, &store); }
    }
    async fn finish(self: &Arc<Self>, aid: &str, cand: &Profile, success: bool, reason: &str, cmds: &mut mpsc::UnboundedReceiver<Cmd>) {
        let Some(a) = self.current(aid) else { return };
        if now_ms() >= a.expires_at { return self.cancel(aid, "expired", "") }
        if !success { return self.cancel(aid, "failed", reason) }
        // who the account was until now, if no check has read it yet: its store goes once this sign-in is kept
        let mut cand = cand.clone(); if cand.who.is_empty() { if let Ok(old) = self.profile(&a.profile) { cand.who = self.who_of(&old) } }
        let cand = &cand;
        self.set_checking(aid);
        let from = std::time::Instant::now();
        let Some(checked) = self.check_login(cand, cmds).await else { return }; // cancelled: the attempt has ended already
        match checked {
            Ok(np) => {
                if self.current(aid).is_none() { return }
                // a sync token is kept once it is checked: in the vault, under the account's id (a renewal replaces the old one)
                if cand.kind == SYNC {
                    let Some(tok) = self.inner.lock().unwrap().caught.get(&cand.id).cloned() else { return self.cancel(aid, "failed", "verification") };
                    let t = self.tokens.lock().unwrap().clone();
                    if !t.put(&cand.id, &cand.label, &tok) { return self.cancel(aid, "failed", "storage") }
                }
                let old_store = self.profile(&a.profile).map(|p| p.store).unwrap_or_default();
                // one lock: the profile takes the new store and the attempt is done in the same step, so a cancel cannot land between and put the old state back over it
                let saved = self.mutate_save(|g| {
                    if let Some(slot) = g.profiles.iter_mut().find(|p| p.id == a.profile) {
                        *slot = np.clone(); slot.store = a.store.clone();
                        let email = label(slot.identity["email"].as_str().unwrap_or(""));
                        if slot.label == UNNAMED && !email.is_empty() { slot.label = email }
                    }
                    g.jobs.remove(&a.profile); g.cmds.remove(aid);
                    if let Some(att) = g.attempts.iter_mut().find(|x| x.id == aid) { att.state = "done".into(); att.url.clear(); att.user_code.clear(); }
                });
                if saved.is_err() { return self.cancel(aid, "failed", "storage") }
                if !old_store.is_empty() && old_store != a.store { self.remove_store(&a.profile, &old_store); }
            }
            Err(e) => {
                eprintln!("{}", check_line(&cand.provider, from.elapsed(), &e.how));
                self.cancel(aid, "failed", if e.said == DIRECTORY_ERR { "directory" } else { "verification" })
            }
        }
    }
    /// The check of a login just made, ended by the attempt's Cancel: None then, once the programs it had started are gone, so the store the caller removes next
    /// is not written again.
    async fn check_login(&self, cand: &Profile, cmds: &mut mpsc::UnboundedReceiver<Cmd>) -> Option<Result<Profile, Unverified>> {
        let started = Arc::new(Mutex::new(Vec::new()));
        {
            let check = STARTED.scope(started.clone(), self.verify_how(cand, true, false)); tokio::pin!(check);
            loop { tokio::select! {
                r = &mut check => return Some(r),
                // a code sent again is nothing to the check
                c = cmds.recv() => if !matches!(c, Some(Cmd::Respond(_))) { break },
            } }
        } // the check is dropped here, and its programs are killed with it (`kill_on_drop`)
        let end = tokio::time::Instant::now() + CHECK_GONE;
        while (Arc::strong_count(&started) > 1 || !started.lock().unwrap().iter().all(|p| exited(*p))) && tokio::time::Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await }
        None
    }
    async fn run_attempt(self: Arc<Self>, aid: String, cand: Profile, mode: String, cmds: mpsc::UnboundedReceiver<Cmd>) {
        self.run_attempt_inner(aid.clone(), cand, mode, cmds).await;
        self.discard(&aid);
    }
    async fn run_attempt_inner(self: &Arc<Self>, aid: String, cand: Profile, mode: String, mut cmds: mpsc::UnboundedReceiver<Cmd>) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
        if cand.provider == "codex" {
            let Ok(prog) = (self.resolve)("codex") else { return self.cancel(&aid, "failed", "") };
            let Ok(env) = self.environment(Some(&cand)) else { return self.cancel(&aid, "failed", "") };
            let Ok(mut rpc) = Rpc::open(&prog, &env, true).await else { return self.cancel(&aid, "failed", "") };
            let started = async {
                rpc.initialize().await?;
                let r = rpc.request("account/login/start", json!({"type": if mode == "browser" { "chatgpt" } else { "chatgptDeviceCode" }}), 30).await?;
                let id = r["loginId"].as_str().filter(|s| !s.is_empty() && s.len() <= 256).ok_or(())?.to_string();
                let url = sign_in_url(r["verificationUrl"].as_str().or(r["authUrl"].as_str()).unwrap_or(""), "codex"); if url.is_empty() { return Err(()) }
                Ok::<_, ()>((id, url, label(r["userCode"].as_str().unwrap_or(""))))
            }.await;
            let Ok((login_id, url, code)) = started else { rpc.close().await; return self.cancel(&aid, "failed", "") };
            if self.current(&aid).is_none() { rpc.close().await; return }
            self.set_waiting(&aid, url, code);
            // #1162: the sign-in can finish (Codex saved the login in this attempt's store, and `account/read` names it) with no `account/login/completed`
            // reaching here; the attempt then waited for good. The saved login ends the wait too, once Codex had time to say so itself: `finish` verifies
            // it in a fresh app-server, as for a completion, so a file that is not a working login fails there.
            let saved = self.directory(&cand).ok().map(|d| d.join("auth.json"));
            let mut tick = tokio::time::interval(SAVED_POLL); let mut saved_since: Option<tokio::time::Instant> = None;
            let outcome = loop {
                tokio::select! {
                    n = rpc.notes.recv() => match n { Some(m) if m["method"] == "account/login/completed" && (m["params"]["loginId"] == login_id || m["params"]["loginId"].is_null()) => break Some(m["params"]["success"] == true), Some(_) => {}, None => break Some(false) },
                    c = cmds.recv() => match c { Some(Cmd::Cancel) | None => { let _ = rpc.request("account/login/cancel", json!({"loginId":login_id}), 5).await; rpc.close().await; return }, Some(Cmd::Respond(_)) => {} },
                    _ = tick.tick() => if saved.as_ref().map_or(false, |f| f.is_file()) { if saved_since.get_or_insert_with(tokio::time::Instant::now).elapsed() >= SAVED_GRACE { break Some(true) } },
                    _ = tokio::time::sleep_until(deadline) => break None,
                }
            };
            rpc.close().await;
            match outcome { Some(ok) => self.finish(&aid, &cand, ok, "", &mut cmds).await, None => self.cancel(&aid, "expired", "") }
        } else if mode == "sync" {
            self.run_setup_token(&aid, cand, cmds, deadline).await
        } else {
            let Ok(prog) = (self.resolve)("claude") else { return self.cancel(&aid, "failed", "cli_start") };
            let (prog, pre) = unshim_cmd(&prog);
            let mut c = crate::proc::tokio_cmd_probe(crate::proc::Kind::Agent, &prog);
            c.args(&pre).args(["auth", "login", "--claudeai"]);
            let Ok(mut env) = self.environment(Some(&cand)) else { return self.cancel(&aid, "failed", "cli_start") }; env.push(("BROWSER".into(), "/bin/true".into())); // the CLI prints its own authorization link; no browser is opened here
            apply_env(&mut c, &env, true);
            c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
            let Ok(mut child) = spawn(c).await else { return self.cancel(&aid, "failed", "cli_start") };
            let (mut stdin, so, se) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
            let (otx, mut orx) = mpsc::unbounded_channel::<Vec<u8>>();
            let readers: [Box<dyn tokio::io::AsyncRead + Unpin + Send>; 2] = [Box::new(so), Box::new(se)];
            for mut r in readers { let tx = otx.clone(); tokio::spawn(async move { let mut b = [0u8; 4096]; loop { match r.read(&mut b).await { Ok(0) | Err(_) => break, Ok(n) => { if tx.send(b[..n].to_vec()).is_err() { break } } } } }); }
            drop(otx);
            let (mut output, mut reason, mut open, mut shown) = (String::new(), String::new(), true, false);
            // what the CLI says is read for its link and for why a code was refused; no transcript is kept or sent
            let scan = scan_claude;
            let outcome: Result<bool, &str> = loop {
                tokio::select! {
                    chunk = orx.recv(), if open => match chunk {
                        Some(b) => { output.push_str(&String::from_utf8_lossy(&b)); if output.len() > 131072 { break Err("failed") } if !shown { if let Some(u) = scan(&output, &mut reason) { if self.current(&aid).is_some() { self.set_waiting(&aid, u, String::new()); shown = true } } } else { let _ = scan(&output, &mut reason); } }
                        None => open = false,
                    },
                    cmd = cmds.recv() => match cmd { Some(Cmd::Respond(code)) => { let _ = stdin.write_all(format!("{code}\n").as_bytes()).await; } Some(Cmd::Cancel) | None => { let _ = child.start_kill(); let _ = crate::proc::wait(&mut child).await; return } },
                    st = crate::proc::wait(&mut child) => {
                        // whatever it printed last still counts (why a code was refused)
                        while let Ok(Some(b)) = tokio::time::timeout(Duration::from_millis(200), orx.recv()).await { output.push_str(&String::from_utf8_lossy(&b)); let _ = scan(&output, &mut reason); }
                        break Ok(st.map(|s| s.success()).unwrap_or(false))
                    },
                    _ = tokio::time::sleep_until(deadline) => break Err("expired"),
                }
            };
            let _ = child.start_kill(); let _ = crate::proc::wait(&mut child).await;
            match outcome { Ok(ok) => self.finish(&aid, &cand, ok, &reason, &mut cmds).await, Err("expired") => self.cancel(&aid, "expired", ""), Err(_) => self.cancel(&aid, "failed", "") }
        }
    }
}
/// The hub's log line for a login that failed its check right after the sign-in.
fn check_line(provider: &str, took: Duration, how: &How) -> String { format!("accounts: the check right after a {provider} sign-in failed after {} ms: {how}", took.as_millis()) }
/// What a Claude sign-in printed so far: why it failed if it said (into `reason`), and its authorization link once it shows one.
fn scan_claude(output: &str, reason: &mut String) -> Option<String> {
    let low = output.to_lowercase();
    if low.contains("that code wasn't accepted") || low.contains("invalid code.") || low.contains("invalid_grant") || (low.contains("code") && (low.contains("expired") || low.contains("already used"))) { *reason = "code_rejected".into() }
    else if low.contains("could not save") || low.contains("failed to save") || low.contains("credential store could not be") { *reason = "storage".into() }
    else if ["enotfound", "econnrefused", "etimedout", "unable to connect", "fetch failed"].iter().any(|w| low.contains(w)) { *reason = "network".into() }
    let mut rest = output;
    while let Some(i) = rest.find("https://") {
        let tail = &rest[i..];
        let Some(end) = tail.find(|c: char| c.is_whitespace() || c == '\u{1b}' || c == '<' || c == '>') else { break };
        let u = sign_in_url(&tail[..end], "claude"); if !u.is_empty() { return Some(u) } rest = &tail[8..];
    }
    None
}
/// How long after the pasted code its Enter is typed: a key of its own, never read in one go with the code.
const ENTER_AFTER: Duration = Duration::from_millis(150);
/// How long a sent code's answer (the token, or the CLI's error) is waited for: the exchange is a request or two.
const ANSWER_WAIT: Duration = if cfg!(test) { Duration::from_secs(4) } else { Duration::from_secs(90) };
/// One line a terminal program showed, as words, at most 240 characters; None for a line that holds a token or the masked code, or no words.
pub fn said_line(line: &str) -> Option<String> {
    let l: String = line.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    // nor the pasted code, which the CLI echoes masked (`*****…` and its last characters)
    if l.contains("sk-ant") || l.contains("****") || l.chars().filter(|c| c.is_alphabetic()).count() < 3 { return None }
    Some(if l.chars().count() > 240 { format!("{}…", l.chars().take(240).collect::<String>()) } else { l })
}
fn lines(text: &str) -> impl DoubleEndedIterator<Item = &str> { text.split(['\r', '\n']).map(str::trim).filter(|l| !l.is_empty()) }
/// The CLI's last line on its screen, for a failure the page names.
pub fn last_said(text: &str) -> String { lines(text).rev().find_map(said_line).unwrap_or_default() }
/// `claude setup-token`'s error screen after a code ("OAuth error: … Press Enter to retry."): its error line. It waits there for Enter; it never exits.
pub fn refusal(text: &str) -> Option<String> {
    if !text.to_lowercase().contains("press enter to retry") { return None }
    Some(lines(text).rev().filter(|l| l.to_lowercase().contains("error")).find_map(said_line).unwrap_or_else(|| last_said(text)))
}
fn with_said(why: &str, said: &str) -> String { if said.is_empty() { why.to_string() } else { format!("{why} Claude Code said: \u{201c}{said}\u{201d}") } }
impl Accounts {
    /// A sync account's sign-in: `claude setup-token` on a terminal of its own (it draws its screen and reads the pasted code as a terminal program), its link
    /// shown, the code the person pastes typed into it, and the token it prints caught straight into the attempt: never logged, never in the snapshot, the
    /// timeline or a client. It is checked (`finish`) and only then kept, in the vault.
    async fn run_setup_token(self: &Arc<Self>, aid: &str, mut cand: Profile, mut cmds: mpsc::UnboundedReceiver<Cmd>, deadline: tokio::time::Instant) {
        let Ok(prog) = (self.resolve)("claude") else { return self.cancel(aid, "failed", "cli_start") };
        let Ok(mut env) = self.store_environment(&cand) else { return self.cancel(aid, "failed", "cli_start") };
        env.push(("BROWSER".into(), "/bin/true".into()));
        let (remove, set) = env_plan(std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()), &env, true);
        // wide, so neither its link nor its token is wrapped across lines
        let sp = crate::term::pty::Pty::spawn_as(crate::proc::Kind::Agent, &prog.to_string_lossy(), &["setup-token".to_string()], &self.root.to_string_lossy(), 2000, 50,
            &mut |c| { for k in &remove { c.env_remove(k); } for (k, v) in &set { c.env(k, v); } });
        let Ok(mut sp) = sp else { return self.cancel(aid, "failed", "cli_start") };
        let (mut output, mut reason, mut open) = (String::new(), String::new(), true);
        let mut shown = false;
        // where the output stood when the code was typed, and until when an answer to it is waited for
        let mut sent: Option<(usize, tokio::time::Instant)> = None;
        let far = deadline;
        let caught: Result<(String, u64), String> = loop {
            let answer_by = sent.map_or(far, |(_, t)| t.min(far));
            tokio::select! {
                chunk = sp.output.recv(), if open => match chunk {
                    Some(b) => {
                        output.push_str(&String::from_utf8_lossy(&b)); if output.len() > 262144 { break Err(String::new()) }
                        let clean = strip_ansi(&output);
                        if let Some(t) = catch_token(&clean) {
                            // the whole token: what follows it on its line has been drawn too
                            if clean[clean.find(&t).unwrap_or(0) + t.len()..].contains(['\n', '\r']) { break Ok((t, valid_for(&clean).unwrap_or(TOKEN_LIFE))) }
                        }
                        if !shown { if let Some(u) = scan_claude(&clean, &mut reason) { if self.current(aid).is_some() { self.set_waiting(aid, u, String::new()); shown = true } } } else { let _ = scan_claude(&clean, &mut reason); }
                        // a refused code: the CLI draws its error and "Press Enter to retry", then waits there for good (it does not exit)
                        if let Some((at, _)) = sent { if let Some(said) = refusal(&strip_ansi(&output[at..])) { break Err(said) } }
                    }
                    None => open = false,
                },
                cmd = cmds.recv() => match cmd {
                    Some(Cmd::Respond(code)) => {
                        // as a bracketed paste when the CLI asked for those, then Enter on its own: text and Enter in one write is pasted text to Claude Code's
                        // input, and a code that long never submits (Nov 11: hung at "Checking the code…")
                        let paste = output.contains("\u{1b}[?2004h");
                        let at = output.len();
                        let _ = sp.pty.write(if paste { format!("\u{1b}[200~{code}\u{1b}[201~") } else { code }.into_bytes());
                        tokio::time::sleep(ENTER_AFTER).await;
                        let _ = sp.pty.write(b"\r".to_vec());
                        sent = Some((at, tokio::time::Instant::now() + ANSWER_WAIT));
                    }
                    Some(Cmd::Cancel) | None => { sp.pty.force(); return }
                },
                _ = &mut sp.exit => {
                    while let Ok(Some(b)) = tokio::time::timeout(Duration::from_millis(200), sp.output.recv()).await { output.push_str(&String::from_utf8_lossy(&b)); }
                    let clean = strip_ansi(&output); let _ = scan_claude(&clean, &mut reason);
                    break catch_token(&clean).map(|t| (t, valid_for(&clean).unwrap_or(TOKEN_LIFE))).ok_or_else(|| last_said(&strip_ansi(&output[sent.map_or(0, |(at, _)| at)..])))
                },
                _ = tokio::time::sleep_until(answer_by) => {
                    sp.pty.force();
                    if sent.is_none() || answer_by >= far { return self.cancel(aid, "expired", "") }
                    if reason.is_empty() { reason = "no_answer".into() }
                    break Err(last_said(&strip_ansi(&output[sent.map_or(0, |(at, _)| at)..])))
                },
            }
        };
        sp.pty.force(); drop(output);
        let (token, life) = match caught { Ok(t) => t, Err(said) => return self.cancel_said(aid, &reason, &said) };
        let now = now_s(); cand.made_at = now; cand.expires_at = now + life;
        self.inner.lock().unwrap().caught.insert(cand.id.clone(), token);
        self.finish(aid, &cand, true, "", &mut cmds).await;
        self.inner.lock().unwrap().caught.remove(&cand.id);
    }
}
fn g_job_is(inner: &Mutex<Inner>, profile: &str, aid: &str) -> bool { inner.lock().unwrap().jobs.get(profile).map(String::as_str) == Some(format!("attempt:{aid}").as_str()) }

// ---- launching a turn under an account, and the background refresh ----
/// How long a launch waits for a routine check of its profile to end: longer than a check can take (its CLI calls time out at 12 and 30 s).
const CHECK_WAIT: Duration = Duration::from_secs(90);
pub(crate) const IDENTITY_CHANGED: &str = "Account identity changed or could not be verified. Check the account and organization, then select this account again.";
const NO: &str = "Reconnect and select this account before starting a turn";
impl Accounts {
    /// Rechecks the selected identity before a new process (accounts.js `launchOne`): no model turn. The environment and the arguments to put before the
    /// provider's own, or why the turn must not start under this account.
    pub async fn launch_plan(self: &Arc<Self>, profile: &str, epoch: &str, cmd: &str) -> Result<LaunchPlan, String> {
        // launches on one profile queue one behind another; any other request on it is refused while one is queued or running
        // a routine check on it (the 5-minute refresh, the status the picker asks for) is waited out, not a refusal: it ends in seconds, and the queued launch
        // below then keeps the next one off until this turn has its plan. A sign-in in progress is refused at once (it waits on the person), as is a missing profile.
        let started = std::time::Instant::now();
        #[cfg(test)] let mut _waiting: Option<WaitingCheck> = None;
        let (lock, _queued) = loop {
            {
                let mut g = self.inner.lock().unwrap();
                if !g.profiles.iter().any(|p| p.id == profile) { return Err(NO.to_string()) }
                match g.jobs.get(profile) {
                    None => {
                        *g.launching.entry(profile.to_string()).or_insert(0) += 1;
                        break (g.launch_locks.entry(profile.to_string()).or_default().clone(), Queued { me: self.clone(), id: profile.to_string() });
                    }
                    Some(j) if j.starts_with("attempt:") => return Err(NO.to_string()),
                    Some(_) if started.elapsed() >= CHECK_WAIT => return Err("This account's status check did not finish; start the turn again".to_string()),
                    Some(_) => {
                        #[cfg(test)] if _waiting.is_none() {
                            *g.waiting_check.entry(profile.to_string()).or_insert(0) += 1;
                            _waiting = Some(WaitingCheck { me: self.clone(), id: profile.to_string() });
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        #[cfg(test)] drop(_waiting);
        let turn = lock.lock_owned().await;
        // on a task of its own: a Stop drops the start that waits here, and a check cut short could lose the sign-in its CLI is just renewing
        let (me, profile, epoch, cmd) = (self.clone(), profile.to_string(), epoch.to_string(), cmd.to_string());
        tokio::spawn(async move { let _held = (turn, _queued); me.checked_plan(&profile, &epoch, &cmd).await }).await.unwrap_or_else(|_| Err(NO.to_string()))
    }
    async fn checked_plan(self: &Arc<Self>, profile: &str, epoch: &str, cmd: &str) -> Result<LaunchPlan, String> {
        // the profile as it is now, after the launches ahead of this one: what they changed (identity, epoch, state) counts
        let p = self.profile(profile).map_err(|_| NO.to_string())?;
        if p.state == "expired" && p.epoch.to_string() == epoch && cmd == p.provider { return Err(EXPIRED.into()) }
        if p.state == "disconnected" { return Err(NO.into()) }
        if p.epoch.to_string() != epoch || cmd != p.provider { return Err(IDENTITY_CHANGED.into()) }
        if !matches!(p.state.as_str(), "connected" | "unchecked") { return Err(NO.into()) }
        let r = async {
            let np = self.verify(&p, false).await.map_err(|e| if e == IDENTITY_CHANGED { e } else { NO.to_string() })?;
            // the verified identity is kept even when the turn is refused: the epoch it moved to is what the person must select again
            let np = { let mut kept = np.clone(); self.update(profile, |slot| { *slot = merge_checked(slot, np); kept = slot.clone(); }).map_err(|_| "Account storage failed".to_string())?; kept };
            if np.epoch.to_string() != epoch { return Err(IDENTITY_CHANGED.into()) }
            if np.state == "expired" { return Err(EXPIRED.into()) }
            if np.state != "connected" { return Err(NO.into()) }
            let program = (self.resolve)(cmd)?;
            let args: Vec<String> = if np.provider == "codex" { codex_pre(&np) }
                else { claude_pre(Some(&np)).iter().map(|a| a.to_string()).collect() };
            Ok(LaunchPlan { program, env: self.environment(Some(&np)).map_err(|_| NO.to_string())?, args })
        }.await;
        r
    }
    /// Whether the provider CLI's own login (no profile) can start a turn now: the last route a start on an account has (agents `account_route`). Claude is asked
    /// (`auth status`, a few hundred ms, only when a start falls back); an API key in the environment is a login; Codex's own login is taken as there.
    pub async fn default_login(self: &Arc<Self>, provider: &str) -> bool {
        if provider != "claude" || std::env::var_os("ANTHROPIC_API_KEY").is_some() { return true }
        matches!(self.cli(None, "claude", &["auth", "status"]).await, Ok((0, d)) if d["loggedIn"] == true)
    }
    /// The 5-minute recheck of connected profiles (accounts.js `refresh`); a test hub and a copy never run it.
    pub async fn refresh(self: &Arc<Self>) { self.refresh_at_time(now_s()).await }
    async fn refresh_at_time(self: &Arc<Self>, now: u64) {
        // Single-flight gate: overlapping 1-second ticks exit immediately instead of duplicating checks or reclaiming profiles mid-batch.
        let Ok(_refresh_guard) = self.refresh_lock.try_lock() else { return };
        let (ids, busy) = {
            let g = self.inner.lock().unwrap();
            // an expired login is checked too, busy or not (a process of it can do nothing): a sign-in made elsewhere, or a provider that recovered, brings it back
            let ids: Vec<String> = g.profiles.iter()
                .filter(|p| (matches!(p.state.as_str(), "connected" | "unchecked") && g.busy.get(&p.id).copied().unwrap_or(0) == 0 || p.state == "expired") && !g.jobs.contains_key(&p.id))
                .filter(|p| { let at = latest(&[g.refresh_at.get(&p.id).copied().unwrap_or(0), p.allowance.as_ref().and_then(|a| a["at"].as_u64()).unwrap_or(0)], now); at == 0 || now.saturating_sub(at) >= 300 })
                .map(|p| p.id.clone())
                .collect();
            // a profile with a turn running is not verified again (its sign-in is in use), but its usage is a read-only request and is kept current
            let busy: Vec<String> = g.profiles.iter()
                .filter(|p| p.provider == "claude" && p.kind != GATEWAY && p.state == "connected" && !g.jobs.contains_key(&p.id) && g.busy.get(&p.id).copied().unwrap_or(0) > 0)
                .filter(|p| { let at = latest(&[g.refresh_at.get(&format!("usage:{}", p.id)).copied().unwrap_or(0), p.allowance.as_ref().and_then(|a| a["at"].as_u64()).unwrap_or(0)], now); at == 0 || now.saturating_sub(at) >= 300 })
                .map(|p| p.id.clone())
                .collect();
            (ids, busy)
        };
        // side by side, a few at a time: one account that does not answer (up to a minute) does not hold the others' readings up until they count as old
        use futures_util::StreamExt; let many = at_once(bp_kicad_core::mem::size_mb());
        use futures_util::FutureExt;
        // the CLIs' own logins are one of them, first in line: no more programs than `many` run at any moment
        let mut jobs = vec![self.read_defaults(now.max(now_s())).boxed()];
        jobs.extend(busy.into_iter().map(|id| self.read_busy(id, now).boxed())); jobs.extend(ids.into_iter().map(|id| self.check(id, now).boxed()));
        futures_util::stream::iter(jobs).for_each_concurrent(many, |job| job).await;
    }
    /// The usage of an account with a turn running (`refresh`): read only, its sign-in is in use.
    async fn read_busy(self: &Arc<Self>, id: String, now: u64) {
        self.inner.lock().unwrap().refresh_at.insert(format!("usage:{id}"), now.max(now_s()));
        let Ok(p) = self.profile(&id) else { return };
        let r = self.claude_usage(Some(&p)).await; let n = now_s();
        // the read was refused as a dead login: said now, before the next turn of it finds out; stamp refresh_at from completion so the next tick waits the full 5 minutes
        if matches!(&r, Err(reason) if fb_auth(reason)) {
            self.inner.lock().unwrap().refresh_at.insert(id.clone(), now.max(n));
            self.expire(&id, p.epoch);
            return
        }
        let _ = self.with_profile(&id, |slot, g| { match r {
            Ok(u) => slot.allowance = Some(u.allowance(n, "")),
            Err(reason) => if slot.allowance.as_ref().map_or(true, |a| a["state"] != "ok") { slot.allowance = Some(json!({"provider":"claude","state":"unavailable","at":0,"attempted_at":n,"source":"claude-cli-usage","reason":reason,"windows":[]})) },
        } g.revision += 1; });
    }
    /// One account's five-minute check (`refresh`): its sign-in and its usage.
    async fn check(self: &Arc<Self>, id: String, now: u64) {
        self.inner.lock().unwrap().refresh_at.insert(id.clone(), now.max(now_s()));
        let dead = self.profile(&id).map_or(false, |p| p.state == "expired");
        let Ok(_job) = self.hold(&id, "refresh", !dead) else { return };
        if let Ok(p) = self.profile(&id) { if let Ok(np) = self.verify(&p, false).await { let _ = self.update_checked(&id, np).await; } }
    }
    /// Who each provider's CLI login is (`default_login`), and the Claude login's usage (`default_allowance`), every five minutes: `claude auth status`, Codex's
    /// `account/read`, with no profile's store. A provider whose CLI is not here has none.
    pub async fn read_defaults(self: &Arc<Self>, now: u64) {
        let claim = |k: &str| {
            let mut g = self.inner.lock().unwrap();
            let at = latest(&[g.refresh_at.get(k).copied().unwrap_or(0)], now);
            if at == 0 || now.saturating_sub(at) >= 300 {
                g.refresh_at.insert(k.to_string(), now);
                true
            } else { false }
        };
        let say = |provider: &str, v: Value| { let mut g = self.inner.lock().unwrap(); if g.default_login.get(provider) != Some(&v) { g.default_login.insert(provider.into(), v); g.revision += 1; } };
        if claim("default-claude") {
            if std::env::var_os("ANTHROPIC_API_KEY").is_some() {
                say("claude", json!({"state":"unknown","reason":"ANTHROPIC_API_KEY is set: Claude Code uses that key, not a sign-in"}));
            } else if (self.resolve)("claude").is_ok() {
                match self.cli(None, "claude", &["auth", "status"]).await {
                    Ok((0, data)) if data["loggedIn"] == true && data["authMethod"] == "claude.ai" => {
                        let org = claude_org(&data);
                        let who = login_of(&data["email"], &data["subscriptionType"], data["accountUuid"].as_str().or(data["userId"].as_str()), org);
                        say("claude", who);
                        use sha2::{Digest, Sha256};
                        let ident = hex::encode(Sha256::digest(json!([data["email"], data["accountUuid"].as_str().or(data["userId"].as_str()), org]).to_string().as_bytes()));
                        { let mut g = self.inner.lock().unwrap(); if g.default_identity != ident { g.default_allowance = None } g.default_identity = ident; }
                        match self.claude_usage(None).await {
                            Ok(u) => { let n = now_s(); let mut g = self.inner.lock().unwrap(); g.default_allowance = Some(u.allowance(n, &label(data["email"].as_str().unwrap_or("")))); g.revision += 1; }
                            Err(reason) => {
                                let mut g = self.inner.lock().unwrap();
                                match g.default_allowance.as_mut() {
                                    Some(a) if a["state"] == "ok" => { a["state"] = json!("stale"); g.revision += 1; }
                                    Some(a) if a["state"] == "stale" && a["windows"].as_array().is_some_and(|w| !w.is_empty()) => {}
                                    _ => {
                                        g.default_allowance = Some(json!({"provider":"claude","state":"unavailable","at":0,"attempted_at":now,"source":"claude-cli-usage","reason":reason,"windows":[]}));
                                        g.revision += 1;
                                    }
                                }
                            }
                        }
                    }
                    r => {
                        let mut g = self.inner.lock().unwrap();
                        let g = &mut *g;
                        apply_claude_default_fallback(
                            &r,
                            now,
                            &mut g.default_login,
                            &mut g.default_identity,
                            &mut g.default_allowance,
                            &mut g.revision,
                        );
                    }
                }
            }
        }
        if claim("default-codex") {
            let Ok(prog) = (self.resolve)("codex") else { return };
            let read = async {
                let mut rpc = Rpc::open(&prog, &self.environment(None).unwrap_or_default(), false).await.map_err(|_| ())?;
                let r = async {
                    rpc.initialize().await?;
                    let a = rpc.request("account/read", json!({"refreshToken":false}), 12).await?;
                    // a ChatGPT login's limits, as an added account's are read (`verify`); an API key has none
                    let limits = if a["account"]["type"] == "chatgpt" { rpc.request("account/rateLimits/read", json!({}), 12).await.ok() } else { None };
                    Ok::<_, ()>((a, limits))
                }.await;
                rpc.close().await; r
            }.await;
            let (read, limits) = match read { Ok((a, l)) => (Ok(a), l), Err(e) => (Err(e), None) };
            let n = now_s();
            let mut g = self.inner.lock().unwrap();
            let g = &mut *g;
            apply_codex_default_read(
                read,
                limits,
                n,
                &mut g.default_login,
                &mut g.default_codex_allowance,
                &mut g.revision,
            );
        }
    }
}
/// Update default Claude login + allowance when `claude auth status` does not report a `claude.ai` subscription.
/// Confirmed sign-outs or non-subscription logins clear cached identity/allowance; transient probe errors
/// preserve a previously `"known"` login and mark any cached `"ok"` allowance `"stale"` instead of dropping the row.
fn apply_claude_default_fallback(
    r: &Result<(i32, Value), ()>,
    now: u64,
    default_login: &mut HashMap<String, Value>,
    default_identity: &mut String,
    default_allowance: &mut Option<Value>,
    revision: &mut u64,
) {
    let confirmed_login = match r {
        Ok((_, d)) if d["loggedIn"] == true => Some(json!({"state":"unknown","reason":"Claude Code is signed in without a subscription (a Console or API key): it does not say whose","email":label(d["email"].as_str().unwrap_or(""))})),
        Ok((_, d)) if d["loggedIn"] == false => Some(json!({"state":"signed-out"})),
        _ => None,
    };
    if let Some(v) = confirmed_login {
        if default_login.get("claude") != Some(&v) {
            default_login.insert("claude".into(), v);
            *revision += 1;
        }
        default_identity.clear();
        *default_allowance = Some(json!({"provider":"claude","state":"unavailable","at":0,"attempted_at":now,"source":"claude-cli-usage","windows":[]}));
        *revision += 1;
        return;
    }
    if default_login.get("claude").and_then(|v| v["state"].as_str()) == Some("known") {
        if let Some(a) = default_allowance.as_mut() {
            if a["state"] == "ok" {
                a["state"] = json!("stale");
                *revision += 1;
            }
        }
        return;
    }
    let unknown = json!({"state":"unknown","reason":"Claude Code did not say who is signed in"});
    if default_login.get("claude") != Some(&unknown) {
        default_login.insert("claude".into(), unknown);
        *revision += 1;
    }
    default_identity.clear();
    *default_allowance = Some(json!({"provider":"claude","state":"unavailable","at":0,"attempted_at":now,"source":"claude-cli-usage","windows":[]}));
    *revision += 1;
}
/// Update default Codex login + allowance from `account/read` and optional `account/rateLimits/read`.
/// Transient RPC failures (`Err(())`) preserve a previously `"known"` Codex login and mark any cached `"ok"` allowance `"stale"`.
fn apply_codex_default_read(
    read: Result<Value, ()>,
    limits: Option<Value>,
    now: u64,
    default_login: &mut HashMap<String, Value>,
    default_codex_allowance: &mut Option<Value>,
    revision: &mut u64,
) {
    if read.is_err() && default_login.get("codex").and_then(|v| v["state"].as_str()) == Some("known") {
        if let Some(a) = default_codex_allowance.as_mut() {
            if a["state"] == "ok" {
                a["state"] = json!("stale");
                *revision += 1;
            }
        }
        return;
    }
    let login = codex_default_login(read.clone());
    let windows = limits.as_ref().map(Accounts::codex_windows).unwrap_or_default();
    let signed_in = read.as_ref().map_or(false, |a| a["account"]["type"] == "chatgpt");
    if !signed_in {
        if default_codex_allowance.take().is_some() { *revision += 1; }
    } else if !windows.is_empty() {
        let email = read.as_ref().ok().and_then(|a| a["account"]["email"].as_str()).map(label).unwrap_or_default();
        let mut al = json!({"provider":"codex","state":"ok","at":now,"attempted_at":now,"auth":"chatgpt","source":"codex-app-server","windows":windows});
        if !email.is_empty() { al["email"] = json!(email); }
        *default_codex_allowance = Some(al);
        *revision += 1;
    } else if default_login.get("codex").is_some_and(|was| was["state"] == "known" && login["state"] == "known" && !same_login(was, &json!({"identity":login}))) {
        if default_codex_allowance.take().is_some() { *revision += 1; }
    } else if let Some(a) = default_codex_allowance.as_mut() {
        if a["state"] == "ok" { a["state"] = json!("stale"); *revision += 1; }
    }
    if default_login.get("codex") != Some(&login) {
        default_login.insert("codex".into(), login);
        *revision += 1;
    }
}
/// Classify Codex's default-login `account/read` response for `defaultLogin.codex`.
fn codex_default_login(read: Result<Value, ()>) -> Value {
    match read {
        Ok(a) if a["account"]["type"] == "chatgpt" => login_of(&a["account"]["email"], &a["account"]["planType"], a["workspaceRouting"]["chatgptAccountId"].as_str(), None),
        Ok(a) if a["account"].is_null() && a["requiresOpenaiAuth"] == false => json!({"state":"unknown","reason":"Codex uses a custom provider that does not require OpenAI sign-in"}),
        Ok(a) if a["account"].is_null() => json!({"state":"signed-out"}),
        Ok(_) => json!({"state":"unknown","reason":"Codex is signed in with an API key: it does not say whose"}),
        Err(_) => json!({"state":"unknown","reason":"Codex did not say who is signed in"}),
    }
}
/// Organization id from `claude auth status`: `orgUuid` / `organizationId`, or `orgId` (Claude Code 2.1.330+, #1657).
fn claude_org(data: &Value) -> Option<&str> {
    ["orgUuid", "organizationId", "orgId"].into_iter().find_map(|k| data[k].as_str().filter(|s| !s.is_empty()))
}
/// A CLI login whose provider said who it is: `{state: "known", email, plan, account, org}`.
fn login_of(email: &Value, plan: &Value, account: Option<&str>, org: Option<&str>) -> Value {
    let email = label(email.as_str().unwrap_or(""));
    if email.is_empty() { return json!({"state":"unknown","reason":"The CLI is signed in but did not give an email"}) }
    json!({"state":"known","email":email,"plan":label(plan.as_str().unwrap_or("")),"account":label(account.unwrap_or("")),"org":label(org.unwrap_or(""))})
}
/// Profile.sameAsDefault: this added account is the provider's CLI login under another name. The same email (any case), and the same account and organisation wherever
/// both sides name one (a sync account names neither: its email decides). An account that is not signed in is no one yet.
pub fn same_login(dflt: &Value, p: &Value) -> bool {
    if dflt["state"] != "known" { return false }
    let e = |v: &Value| v.as_str().unwrap_or("").trim().to_lowercase();
    let (a, b) = (e(&dflt["email"]), e(&p["identity"]["email"]));
    !a.is_empty() && a == b && ["account", "org"].iter().all(|k| { let (x, y) = (e(&dflt[*k]), e(&p["identity"][*k])); x.is_empty() || y.is_empty() || x == y })
}

/// What a provider's ID token says (its middle part). Its signature is not checked: the CLI got it from the provider and it is read from the CLI's own private file.
fn jwt_claims(token: &str) -> Value {
    use base64::Engine;
    token.split('.').nth(1).and_then(|m| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(m.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

// ---- sync accounts between the owner's machines (accounts_sync.rs carries them) ----

/// A token as one machine tells another: Claude Code's long-lived one, or "" (the account was signed out there).
fn token_ok(t: &str) -> bool { t.is_empty() || (t.starts_with("sk-ant-") && (20..=512).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')) }
/// What a linked machine's announcement does to this machine's profiles.
#[derive(Debug, Default)]
pub struct Merge { pub profiles: Vec<Profile>, pub put: Vec<(String, String, String)>, pub del: Vec<String>, pub removed: Vec<String>, pub changed: usize,
    /// what changed, one word each (`new`, `token`, `name`, `who`, `dates`, `signed out`, `removed`): for the hub's log, never a value
    pub why: Vec<&'static str> }
/// The sync accounts machine `origin` made, as it says they are now (`items`: `{id, label, email, plan, token, madeAt, expiresAt}`, every one it has): each is
/// added here with its id, or brought up to date (a renewed token, a new name), and the ones of `origin` it no longer names are removed. A profile of this machine's
/// own, or of another machine, is never touched. `have`: the token kept here now.
pub fn sync_merge(cur: &[Profile], origin: &str, items: &[Value], have: &dyn Fn(&str) -> Option<String>) -> Merge {
    let mut m = Merge { profiles: cur.to_vec(), ..Merge::default() };
    let mut named = vec![];
    for it in items.iter().take(40) {
        let (id, tok) = (it["id"].as_str().unwrap_or(""), it["token"].as_str().unwrap_or(""));
        let lab = label(it["label"].as_str().unwrap_or(""));
        if !valid_id(id) || lab.is_empty() || !token_ok(tok) || origin.is_empty() { continue }
        named.push(id.to_string());
        let ident = json!({"email":label(it["email"].as_str().unwrap_or("")),"plan":label(it["plan"].as_str().unwrap_or("")),"auth":"oauth_token"});
        let (made, ends) = (it["madeAt"].as_u64().unwrap_or(0), it["expiresAt"].as_u64().unwrap_or(0));
        let new_token = !tok.is_empty() && have(id).as_deref() != Some(tok);
        match m.profiles.iter_mut().find(|p| p.id == id) {
            Some(p) if p.kind != SYNC || p.origin != origin => continue,
            Some(p) => {
                // who it is, as the announcement says it (an identity this machine holds with more in it is the same account)
                let who = |i: &Value| (i["email"].as_str().unwrap_or("").to_string(), i["plan"].as_str().unwrap_or("").to_string());
                let before = (p.label.clone(), who(&p.identity), p.made_at, p.expires_at, p.state.clone());
                p.label = lab.clone(); p.identity = ident; p.made_at = made; p.expires_at = ends;
                if tok.is_empty() { if p.state != "disconnected" { p.state = "disconnected".into(); p.catalog = vec![]; p.allowance = None; } if have(id).is_some() { m.del.push(id.into()) } }
                else if new_token { m.put.push((id.into(), lab.clone(), tok.into())); if matches!(p.state.as_str(), "disconnected" | "expired") { p.state = "unchecked".into(); p.expired_at = 0; p.message.clear(); } }
                let after = (p.label.clone(), who(&p.identity), p.made_at, p.expires_at, p.state.clone());
                if new_token || before != after {
                    m.changed += 1;
                    m.why.push(if new_token { "token" } else if before.0 != after.0 { "name" } else if before.1 != after.1 { "who" } else if (before.2, before.3) != (after.2, after.3) { "dates" } else { "signed out" });
                }
            }
            None => {
                if m.profiles.len() >= 40 { continue }
                m.profiles.push(Profile { id: id.into(), provider: "claude".into(), label: lab.clone(), epoch: 1, state: if tok.is_empty() { "disconnected".into() } else { "unchecked".into() }, identity: ident,
                    kind: SYNC.into(), origin: origin.into(), made_at: made, expires_at: ends, ..Profile::default() });
                if !tok.is_empty() { m.put.push((id.into(), lab.clone(), tok.into())) }
                m.changed += 1; m.why.push("new");
            }
        }
    }
    let gone: Vec<String> = m.profiles.iter().filter(|p| p.kind == SYNC && p.origin == origin && !named.contains(&p.id)).map(|p| p.id.clone()).collect();
    m.profiles.retain(|p| !gone.contains(&p.id));
    m.changed += gone.len(); m.why.extend(gone.iter().map(|_| "removed")); m.del.extend(gone.iter().cloned()); m.removed = gone;
    m
}
impl Accounts {
    /// The sync accounts this machine made, as its linked machines are told them (with their tokens: the far link is signed and goes only to the owner's own
    /// machines). None while a token cannot be read (a locked vault): nothing is said then, so no machine removes what it holds.
    pub fn sync_out(&self) -> Option<Vec<Value>> {
        let t = self.tokens.lock().unwrap().clone(); if !t.open() { return None }
        let g = self.inner.lock().unwrap(); if !g.load_error.is_empty() { return None }
        let mut out = vec![];
        for p in g.profiles.iter().filter(|p| p.kind == SYNC && p.origin.is_empty()) {
            let tok = t.get(&p.id).unwrap_or_default();
            // a connected account whose token is not there is not one to remove elsewhere: say nothing until it is read
            if tok.is_empty() && !matches!(p.state.as_str(), "disconnected" | "connecting") { return None }
            if p.state == "connecting" && tok.is_empty() { continue } // being made: told once it has its token
            out.push(json!({"id":p.id,"label":p.label,"email":p.identity["email"],"plan":p.identity["plan"],"token":tok,"madeAt":p.made_at,"expiresAt":p.expires_at}));
        }
        Some(out)
    }
    /// What machine `origin` (its link id here) says its sync accounts are (`sync_merge`): tokens into this machine's vault, the registry written. Ok(how many changed).
    pub fn sync_in(&self, origin: &str, items: &[Value]) -> Result<usize, ()> {
        // one announcement at a time: two that arrive together (the ten-minute one and a home move's, Nov 11 on boat-hub) each read the registry before
        // the other wrote it, and both counted the account as new
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let t = self.tokens.lock().unwrap().clone(); if !t.open() { return Err(()) }
        let cur = { let g = self.inner.lock().unwrap(); if !g.load_error.is_empty() { return Err(()) } g.profiles.clone() };
        let m = sync_merge(&cur, origin, items, &|id| t.get(id));
        if m.changed == 0 { return Ok(0) }
        eprintln!("accounts: sync accounts from a linked machine: {}", m.why.join(", "));
        for (id, lab, tok) in &m.put { if !t.put(id, lab, tok) { return Err(()) } }
        for p in &m.profiles { if !m.removed.contains(&p.id) && p.kind == SYNC { let _ = self.directory(p); } }
        let mut np = m.profiles.clone();
        self.mutate_save(|g| {
            // what changed here meanwhile (a check's reading) stays on the profiles the announcement did not change
            for p in np.iter_mut() { if let Some(x) = g.profiles.iter().find(|x| x.id == p.id) { if p.kind != SYNC || p.origin != origin { *p = x.clone() } else { p.catalog = x.catalog.clone(); p.allowance = if p.state == "disconnected" { None } else { x.allowance.clone() }; p.checked_at = x.checked_at; p.fingerprint = x.fingerprint.clone(); p.store = x.store.clone(); p.epoch = x.epoch; } } }
            for x in g.profiles.iter() { if !np.iter().any(|p| p.id == x.id) && !m.removed.contains(&x.id) { np.push(x.clone()) } }
            g.profiles = np; g.attempts.retain(|a| !m.removed.contains(&a.profile));
        })?;
        for id in &m.del { t.del(id) }
        for id in &m.removed { let base = self.root.join(id); if private_dir(&base).is_ok() { let _ = std::fs::remove_dir_all(&base); } }
        Ok(m.changed)
    }
    /// How many sync accounts made here are signed in: the linked machines hold their tokens too.
    pub fn shared(&self) -> usize { self.inner.lock().unwrap().profiles.iter().filter(|p| p.kind == SYNC && p.origin.is_empty() && !matches!(p.state.as_str(), "disconnected" | "connecting")).count() }
    /// The sync accounts machine `origin` made, as this machine holds them: (id, name, whether a turn runs on it now).
    pub fn shared_by(&self, origin: &str) -> Vec<(String, String, bool)> {
        if origin.is_empty() { return vec![] }
        let v: Vec<(String, String)> = self.inner.lock().unwrap().profiles.iter().filter(|p| p.kind == SYNC && p.origin == origin).map(|p| (p.id.clone(), p.label.clone())).collect();
        v.into_iter().map(|(id, label)| { let on = self.busy(&id); (id, label, on) }).collect()
    }
    /// The profile's kind and the machine it came from ("", "" when there is none).
    pub fn kind_of(&self, id: &str) -> (String, String) { self.inner.lock().unwrap().profiles.iter().find(|p| p.id == id).map(|p| (p.kind.clone(), p.origin.clone())).unwrap_or_default() }
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_sign_in_state_machine_keeps_a_dead_login_dead_until_something_proves_it_works() {
        use Fact::*;
        // a turn's provider says the login is dead: from any usable state it is expired; a sign-in under way and a disconnect stay what they are
        for st in ["connected", "unchecked", "expired"] { assert_eq!(after(st, TurnRefused), "expired", "{st}") }
        assert_eq!(after("connecting", TurnRefused), "connecting"); assert_eq!(after("disconnected", TurnRefused), "disconnected");
        // Nov 7: `claude auth status` still named the account; that alone never makes a dead login connected again
        assert_eq!(after("expired", Unproven), "expired"); assert_eq!(after("expired", NoLogin), "expired", "nobody signed in is still a sign-in to make, not a disconnect");
        assert_eq!(after("expired", Refused), "expired"); assert_eq!(after("expired", Proven), "connected", "the provider answered a request made with it");
        assert_eq!(after("expired", SignedIn), "connected");
        // a usable login: a refused request finds it dead before any turn does; an unproven check keeps it as it was
        assert_eq!(after("connected", Refused), "expired"); assert_eq!(after("connected", Unproven), "connected"); assert_eq!(after("unchecked", Unproven), "connected");
        assert_eq!(after("connected", NoLogin), "disconnected"); assert_eq!(after("unchecked", NoLogin), "disconnected");
        assert_eq!(after("connecting", Proven), "connecting", "a check never ends a sign-in");
    }
    #[test] fn a_check_that_started_before_the_login_died_does_not_bring_it_back() {
        let base = Profile { id: "p".into(), provider: "claude".into(), label: "W".into(), epoch: 2, fingerprint: String::new(), store: String::new(), state: "connected".into(), identity: json!({}), catalog: vec![], allowance: None, checked_at: 0, message: String::new(), expired_at: 0, proven_at: 0, ..Profile::default() };
        let dead = Profile { state: "expired".into(), expired_at: 100, message: EXPIRED_SHORT.into(), ..base.clone() };
        let stale = Profile { checked_at: 120, proven_at: 50, ..base.clone() };
        assert_eq!(merge_checked(&dead, stale.clone()).state, "expired", "its proof is older than the failure");
        assert_eq!(merge_checked(&dead, Profile { proven_at: 130, ..stale.clone() }).state, "connected", "a request answered after it");
        assert_eq!(merge_checked(&base, stale).state, "connected");
    }
    #[tokio::test] async fn an_expired_login_is_kept_across_a_restart_and_refuses_a_launch_in_words_the_failover_reads() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = crate::plat::tmp::dir("acc-exp");
        let a = Arc::new(Accounts::open(&home, Arc::new(|p: &str| Ok(PathBuf::from(p)))));
        let (id, epoch) = a.plant("claude", "Work", "w@x.com", Value::Null).await;
        assert!(!a.expire(&id, epoch + 1), "another epoch is another login"); assert!(a.expire(&id, epoch)); assert!(!a.expire(&id, epoch), "said once");
        assert_eq!(a.state_of(&id), "expired");
        let e = a.launch_plan(&id, &epoch.to_string(), "claude").await.unwrap_err(); assert_eq!(e, EXPIRED);
        assert!(super::super::fallback::from_stderr("claude", "m", &e).map_or(false, |l| l.auth), "a start it refuses fails over as a failed login");
        let again = Accounts::open(&home, Arc::new(|p: &str| Ok(PathBuf::from(p))));
        let snap = again.snapshot(); let p = &snap["profiles"][0];
        assert_eq!((p["state"].as_str().unwrap(), p["message"].as_str().unwrap()), ("expired", EXPIRED_SHORT), "a restart still knows");
        assert!(p["expiredAt"].as_u64().unwrap() > 0);
        let _ = std::fs::remove_dir_all(&home);
    }
    static ENV: Mutex<()> = Mutex::new(());
    const CLAUDE: &str = r#"#!/usr/bin/env python3
import sys, os, json, time
d = os.environ.get("CLAUDE_CONFIG_DIR", "")
a = sys.argv[1:]
def login(): return os.path.join(d, "login.json")
def held():
    # a check that does not answer while the file `hold` stands beside this stand-in (`hold`): its pid is told first
    b = os.path.dirname(os.path.abspath(sys.argv[0])); h = os.path.join(b, "hold")
    if os.path.exists(h):
        t = os.path.join(b, "held.tmp"); open(t, "w").write(str(os.getpid())); os.replace(t, os.path.join(b, "held.pid"))
        while os.path.exists(h): time.sleep(0.02)
if a[:2] == ["auth", "status"]:
    if d: held()
    json.dump({"leak": bool(os.environ.get("ANTHROPIC_API_KEY")), "dir": d, "token": os.environ.get("CLAUDE_CODE_OAUTH_TOKEN", "")}, open(os.path.join(d, "env.json"), "w")) if d else None
    if os.environ.get("CLAUDE_CODE_OAUTH_TOKEN"):
        print(json.dumps({"loggedIn": True, "authMethod": "oauth_token", "configDirectory": d, "loginExpiresAt": None}))
    elif d and os.path.exists(login()):
        j = json.load(open(login())); j.update({"loggedIn": True, "authMethod": "claude.ai", "configDirectory": d}); print(json.dumps(j))
    else: print(json.dumps({"loggedIn": False, "authMethod": "none", "configDirectory": d})); sys.exit(1) # as Claude Code 2.1.356 does
elif a[:2] == ["auth", "logout"]:
    if os.path.exists(login()): os.remove(login())
elif a[:1] == ["setup-token"]:
    # Claude Code 2.1.322's own screens, replayed from a recording of the real CLI on a pty (testdata/setup_token_2.1.322.json), and its input as measured
    # there: raw keys, bracketed paste on; text and Enter in one read is taken as pasted text and never submits (Nov 11: a 132-character code written with
    # its CR hung at "Checking the code…"); Enter on its own, or after a bracketed paste, submits. A refused code draws "OAuth error: … Press Enter to retry."
    # and waits there for good: the CLI does not exit. The success screen is drawn the way its Ink renders (words placed by cursor column).
    rec = json.load(open(os.path.join(os.path.dirname(os.path.abspath(sys.argv[0])), "setup_token.json")))
    if os.name == "nt":
        import ctypes
        k32 = ctypes.windll.kernel32
        h = k32.GetStdHandle(-10)
        m = ctypes.c_ulong()
        if not k32.GetConsoleMode(h, ctypes.byref(m)):
            sys.exit("setup-token stand-in: GetConsoleMode failed")
        # disable ENABLE_PROCESSED_INPUT (0x1) | ENABLE_LINE_INPUT (0x2) | ENABLE_ECHO_INPUT (0x4), enable ENABLE_VIRTUAL_TERMINAL_INPUT (0x200)
        if not k32.SetConsoleMode(h, (m.value & ~0x7) | 0x200):
            sys.exit("setup-token stand-in: SetConsoleMode failed")
    else:
        import tty
        tty.setraw(0)
    if d: open(os.path.join(d, "setup-token.pid"), "w").write(str(os.getpid()))
    out = lambda t: (os.write(1, t.encode()), None)[1]
    out(rec["prompt"])
    code, pasting = "", False
    def submit(c):
        if c == "CODE#STATE123":
            tok = os.environ.get("STANDIN_TOKEN", "sk-ant-oat01-" + "A" * 90)
            out("\x1b[2K\x1b[1A\x1b[2K\x1b[1A\x1b[2K\x1b[G\r\r\n\x1b[2G\x1b[38;5;114m\u2713\x1b[4GLong-lived\x1b[15Gauthentication\x1b[30Gtoken\x1b[36Gcreated\x1b[44Gsuccessfully!\x1b[39m\r\r\n\r\r\n"
                "\x1b[2GYour\x1b[7GOAuth\x1b[13Gtoken\x1b[19G(valid\x1b[26Gfor\x1b[30G1\x1b[32Gyear):\r\r\n\r\r\n\x1b[2G\x1b[38;5;220m" + tok + "\x1b[39m\r\r\n\r\r\n"
                "\x1b[2G\x1b[38;5;246mStore\x1b[8Gthis\x1b[13Gtoken\x1b[19Gsecurely.\x1b[39m\r\r\n")
            time.sleep(0.5); sys.exit(0)
        if c == "SLOW#STATE123":
            while os.read(0, 4096): pass  # never answers
        out(rec["rejected"])
        while os.read(0, 4096): pass  # waits for Enter to retry, for good
    while True:
        b = os.read(0, 4096)
        if not b: sys.exit(1)
        while b:
            if pasting:
                i = b.find(b"\x1b[201~")
                if i < 0: code += b.decode(); b = b""; break
                code += b[:i].decode(); b = b[i + 6:]; pasting = False; out(rec["echo"]); continue
            if b.startswith(b"\x1b[200~"): pasting = True; b = b[6:]; continue
            if b.startswith(b"\x1b[?"):
                i = 3
                while i < len(b) and not (0x40 <= b[i] <= 0x7e): i += 1
                b = b[i + 1:]; continue
            if b in (b"\r", b"\n"): submit(code.strip()); b = b""; break
            if b[:1] in (b"\r", b"\n") and not code: b = b[1:]; continue
            if b[:1] in (b"\r", b"\n"): submit(code.strip()); b = b""; break
            # typed or pasted without the markers: one read is one input event, its CR part of the text
            code += b.replace(b"\r", b"").replace(b"\n", b"").decode(); b = b""; out(rec["echo"])
elif a[:2] == ["auth", "login"]:
    if d: open(d.rstrip("/") + ".pid", "w").write(str(os.getpid()))
    print("Open https://claude.com/cai/oauth/authorize?code=true&client_id=x&state=STATE123 to sign in", flush=True)
    line = sys.stdin.readline().strip()
    who = os.path.join(os.path.dirname(os.path.abspath(sys.argv[0])), "who.json")  # as the real CLI: `auth status` names the email and the organisation, its own file the account
    if line == "CODE#STATE123" and os.path.exists(who):
        w = json.load(open(who)); json.dump({"email": w["email"], "subscriptionType": "max", "orgId": w["org"]}, open(login(), "w"))
        if "user" in w: json.dump({"oauthAccount": {"accountUuid": w["user"], "emailAddress": w.get("file", w["email"]), "organizationUuid": w["org"]}}, open(os.path.join(d, ".claude.json"), "w"))
    elif line == "CODE#STATE123":
        json.dump({"email": os.environ.get("STANDIN_EMAIL", "a@example.com"), "subscriptionType": "max", "accountUuid": "u1", "orgUuid": "o1"}, open(login(), "w"))
    else:
        print("That code wasn't accepted.", flush=True); sys.exit(1)
elif "-p" in a:
    assert "--strict-mcp-config" in a
    if d:
        with open(os.path.join(d, "probe-count"), "a") as probes: probes.write("1")
    gw = os.environ.get("CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY") == "1"
    if gw and d:
        # what a gateway account's child was given (the gateway tests read it back; a real CLI would send the key to the base URL)
        json.dump({"base": os.environ.get("ANTHROPIC_BASE_URL"), "token": os.environ.get("ANTHROPIC_AUTH_TOKEN"), "api_key": os.environ.get("ANTHROPIC_API_KEY"), "argv": a}, open(os.path.join(d, "gw-env.json"), "w"))
    for l in sys.stdin:
        try: r = json.loads(l)
        except Exception: continue
        rid = r.get("request_id"); sub = r.get("request", {}).get("subtype")
        resp = {}
        if rid == "models": resp = {"models": [{"value": "opus", "displayName": "Opus", "supportedEffortLevels": ["low", "high"]}]}
        if rid == "models" and gw: resp = {"models": [{"value": "default", "displayName": "Default"}, {"value": "openai/gpt-6", "displayName": "GPT-6", "supportedEffortLevels": ["low", "high"]}]}
        if sub == "get_usage": resp = {"rate_limits_available": True, "rate_limits": {"five_hour": {"utilization": 42.5, "resets_at": "2026-11-05T12:00:00Z"}}}
        print(json.dumps({"type": "control_response", "response": {"request_id": rid, "subtype": "success", "response": resp}}), flush=True)
"#;
    const CODEX: &str = r#"#!/usr/bin/env python3
import sys, os, json, threading, time
def held():
    # a check that does not answer while the file `hold` stands beside this stand-in (`hold`): its pid is told first
    b = os.path.dirname(os.path.abspath(sys.argv[0])); h = os.path.join(b, "hold")
    if os.path.exists(h):
        t = os.path.join(b, "held.tmp"); open(t, "w").write(str(os.getpid())); os.replace(t, os.path.join(b, "held.pid"))
        while os.path.exists(h): time.sleep(0.02)
d = os.environ.get("CODEX_HOME", "")
auth = os.path.join(d, "auth.json")
lock = threading.Lock()
def send(o):
    with lock: print(json.dumps(o), flush=True)
for l in sys.stdin:
    try: m = json.loads(l)
    except Exception: continue
    if "id" not in m: continue
    i, meth = m["id"], m.get("method")
    if meth == "account/read":
        held()
        if os.path.exists(auth): send({"id": i, "result": {"account": {"type": "chatgpt", "email": json.load(open(auth))["email"], "planType": "plus"}, "workspaceRouting": {"chatgptAccountId": "acc1"}}})
        else: send({"id": i, "result": {"account": None}})
    elif meth == "account/rateLimits/read": send({"id": i, "result": {"rateLimits": {"limitId": "codex", "primary": {"usedPercent": 10, "resetsAt": 1800000000, "windowDurationMins": 300}}}})
    elif meth == "model/list": send({"id": i, "result": {"data": [{"model": "gpt-x", "displayName": "GPT X", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]}})
    elif meth == "account/login/start":
        send({"id": i, "result": {"loginId": "L1", "verificationUrl": "https://auth.openai.com/codex/device", "userCode": "ABCD-1234"}})
        def done():
            import time, base64; time.sleep(0.4); o = {"email": os.environ.get("STANDIN_EMAIL", "c@example.com")}
            who = os.path.join(os.path.dirname(os.path.abspath(sys.argv[0])), "who.json")
            if os.path.exists(who):
                w = json.load(open(who)); c = {"email": w["email"], "https://api.openai.com/auth": {"chatgpt_user_id": w["user"], "chatgpt_account_id": "acc1"}}
                o = {"email": w["email"], "tokens": {"account_id": "acc1", "id_token": "h." + base64.urlsafe_b64encode(json.dumps(c).encode()).decode().rstrip("=") + ".s"}}
            json.dump(o, open(auth, "w"))
            send({"method": "account/login/completed", "params": {"loginId": "L1", "success": True}})
        threading.Thread(target=done, daemon=True).start()
    elif meth == "account/logout":
        if os.path.exists(auth): os.remove(auth)
        send({"id": i, "result": {}})
    else: send({"id": i, "result": {}})
"#;
    /// The real CLI's screens for `setup-token` (the stand-in replays them): see the file's `cli`.
    const SETUP_TOKEN_REC: &str = include_str!("testdata/setup_token_2.1.322.json");
    fn dirs(tag: &str) -> (crate::plat::tmp::TempDir, PathBuf) {
        let h = crate::plat::tmp::dir(&format!("acc-{tag}"));
        let sd = h.join("bin"); std::fs::create_dir_all(&sd).unwrap();
        for (n, t) in [("claude", CLAUDE), ("codex", CODEX)] { let p = sd.join(n); crate::plat::tmp::exe(&p, t); }
        std::fs::write(sd.join("setup_token.json"), SETUP_TOKEN_REC).unwrap();
        (h, sd)
    }
    fn mgr(home: &Path, sd: &Path) -> Arc<Accounts> { let cli = crate::agents::proc::Cli::standin(sd); Arc::new(Accounts::open(home, Arc::new(move |p: &str| cli.resolve(p)))) }
    async fn add(a: &Arc<Accounts>, provider: &str, lab: &str) -> String { let s = a.request(&json!({"op":"add","provider":provider,"label":lab})).await; assert_eq!(s["error"], "", "{s}"); s["profiles"].as_array().unwrap().last().unwrap()["id"].as_str().unwrap().to_string() }
    /// Waits on the manager's state, never on a time: the deadline is only there so a real hang fails, far above what a stand-in CLI takes on a loaded machine
    /// (a full gate at load 32 outlasted the old 10 s while a python stand-in started).
    const PATIENCE: Duration = Duration::from_secs(120);
    /// `f` holds, waited for on the state up to [`PATIENCE`]; the caller's own assert says what it wanted.
    async fn soon(f: impl Fn() -> bool) { let end = std::time::Instant::now() + PATIENCE; while !f() && std::time::Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await } }
    async fn until(a: &Arc<Accounts>, f: impl Fn(&Value) -> bool) -> Value { let end = std::time::Instant::now() + PATIENCE; loop { let s = a.snapshot(); if f(&s) { return s } if std::time::Instant::now() >= end { panic!("timed out: {}", a.snapshot()) } tokio::time::sleep(Duration::from_millis(50)).await } }
    fn prof<'a>(s: &'a Value, id: &str) -> &'a Value { s["profiles"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap() }

    #[test] fn sign_in_links_are_https_on_the_providers_hosts_without_credentials() {
        assert!(!sign_in_url("https://claude.com/cai/oauth/authorize?code=true&state=s", "claude").is_empty());
        assert!(!sign_in_url("https://claude.ai/oauth/authorize?code=true&state=s", "claude").is_empty());
        assert!(!sign_in_url("https://claude.ai/oauth/authorize?z-oxvJ9x8y7z", "claude").is_empty());
        assert_eq!(sign_in_url("https://claude.com/cai/oauth/authorize?code=abc&state=s", "claude"), "", "an OAuth code is not the code-entry flag");
        assert_eq!(sign_in_url("https://claude.ai/oauth/authorize?code=abc&state=s", "claude"), "");
        assert_eq!(sign_in_url("https://claude.ai/oauth/authorize?code=true&code=abc&state=s", "claude"), "");
        assert_eq!(sign_in_url("https://claude.ai/other?code=true&state=s", "claude"), "");
        for bad in ["http://claude.ai/x", "https://evil.example/x", "https://claude.ai.evil.com/x", "https://user:pw@claude.ai/x", "https://claude.ai:8443/x", "https://claude.ai/x?access_token=1", "https://claude.ai/x y", "https://auth.openai.com/x"] { assert_eq!(sign_in_url(bad, "claude"), "", "{bad}") }
        assert!(!sign_in_url("https://auth.openai.com/codex/device", "codex").is_empty()); assert_eq!(sign_in_url("https://claude.ai/x", "codex"), "");
        // Windows ConPTY separates screen rows with CSI row;col H (no \r/\n): row change gives \n, same-row move gives space
        assert_eq!(strip_ansi("\x1b[2;1Hhttps://claude.com/cai/oauth/authorize?code=true&state=STATE123\x1b[4;1HHold\x1b[4;6Hon"), "https://claude.com/cai/oauth/authorize?code=true&state=STATE123\nHold on");
        let refused_conpty = strip_ansi("\x1b[1;1HChecking code...\x1b[2;1HOAuth error: Invalid code\x1b[3;1HPress Enter to retry.");
        assert_eq!(refusal(&refused_conpty).as_deref(), Some("OAuth error: Invalid code"));
        let tok = format!("sk-ant-oat01-{}", "B".repeat(90));
        let ok_conpty = strip_ansi(&format!("\x1b[1;1HYour\x1b[1;6HOAuth\x1b[1;12Htoken (valid for 1 year):\x1b[2;1H{tok}\x1b[3;1HStore this token securely."));
        assert_eq!(catch_token(&ok_conpty).as_deref(), Some(tok.as_str()));
        assert!(ok_conpty[ok_conpty.find(&tok).unwrap() + tok.len()..].contains('\n'), "row move ends token line: {ok_conpty:?}");
        assert_eq!(valid_for(&ok_conpty), Some(TOKEN_LIFE));
    }
    /// Each login's usage is read with its own token from its own store; the CLI's own login with the one in its store; an expired token is not sent (the CLI is
    /// asked instead); a 401 is a dead login; nothing of one account lands on another.
    #[tokio::test(flavor = "multi_thread")] async fn each_account_reads_its_own_usage_with_its_own_token() {
        use super::super::claude_usage::{tests::{BUSY, RECORDED}, Get};
        let _l = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let (h, sd) = dirs("own"); let a = mgr(&h, &sd);
        let (wa, _) = a.plant("claude", "alex@example.net", "k@example.com", Value::Null).await; let (wb, _) = a.plant("claude", "Work", "w@example.com", Value::Null).await;
        let creds = |dir: &Path, tok: &str, exp: u64| std::fs::write(dir.join(".credentials.json"), json!({"claudeAiOauth":{"accessToken":tok,"refreshToken":"r","expiresAt":exp}}).to_string()).unwrap();
        let later = now_ms() + 3_600_000;
        let (da, db) = (a.directory(&a.profile(&wa).unwrap()).unwrap(), a.directory(&a.profile(&wb).unwrap()).unwrap());
        creds(&da, "tok-A", later); creds(&db, "tok-B", later);
        let dd = h.join("cli-login"); std::fs::create_dir_all(&dd).unwrap(); creds(&dd, "tok-D", later);
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let get: Get = Arc::new(move |t: String| { s2.lock().unwrap().push(t.clone()); Box::pin(async move { match t.as_str() {
            "tok-A" => Ok((200, serde_json::from_str::<Value>(RECORDED).unwrap())), "tok-B" => Ok((200, serde_json::from_str::<Value>(BUSY).unwrap())),
            "tok-D" => Ok((200, json!({"five_hour":{"utilization":5.0},"seven_day":{"utilization":63.0,"resets_at":"2026-11-11T17:00:00Z"}}))), _ => Ok((401, Value::Null)) } }) });
        a.set_usage(get, Some(dd.clone()));
        let ua = a.claude_usage(Some(&a.profile(&wa).unwrap())).await.unwrap();
        assert_eq!((ua.source, ua.windows[0]["scope"].clone(), ua.windows[0]["used_percent"].clone()), ("claude-oauth-usage", json!("seven_day"), json!(64.0)));
        assert_eq!(ua.extra.as_ref().unwrap()["limit"], "$50.00");
        let _ = std::fs::remove_file(db.join("probe-count"));
        let ub = a.claude_usage(Some(&a.profile(&wb).unwrap())).await.unwrap();
        assert!(!db.join("probe-count").exists(), "no CLI for a fresh login"); assert_eq!(ub.windows[0]["used_percent"], 81.5);
        let ud = a.claude_usage(None).await.unwrap(); assert_eq!((ud.windows[1]["scope"].clone(), ud.windows[1]["used_percent"].clone()), (json!("seven_day"), json!(63.0)));
        assert_eq!(*seen.lock().unwrap(), ["tok-A", "tok-B", "tok-D"], "each read went with its own login's token");
        // a status check keeps the reading on that account only
        let s = a.request(&json!({"op":"status","profile":wa,"asked":true})).await; let (pa, pb) = (prof(&s, &wa), prof(&s, &wb));
        assert_eq!((pa["allowance"]["state"].clone(), pa["allowance"]["source"].clone(), pa["allowance"]["windows"][0]["used_percent"].clone()), (json!("ok"), json!("claude-oauth-usage"), json!(64.0)), "{pa}");
        assert!(pb["allowance"].is_null(), "the other account is not touched: {pb}");
        // an expired token is not sent: the CLI is started once in that store (its startup tries to refresh it), and with no fresh token its own reading is reused
        seen.lock().unwrap().clear(); creds(&db, "tok-B", now_ms().saturating_sub(1000));
        let _ = std::fs::remove_file(db.join("probe-count"));
        let ub = a.claude_usage(Some(&a.profile(&wb).unwrap())).await.unwrap();
        assert_eq!(std::fs::read_to_string(db.join("probe-count")).unwrap(), "1", "one CLI for both refresh and fallback usage");
        assert_eq!((ub.source, ub.windows[0]["used_percent"].clone()), ("claude-cli-usage", json!(42.5))); assert!(seen.lock().unwrap().is_empty(), "no request with an expired token");
        // claude_models on an expired token also runs at most one CLI (does not spawn a second CLI to refresh after claude_control)
        *a.models_get.lock().unwrap() = Some(Arc::new(|_t: String| Box::pin(async { Ok((200, json!({"data":[]}))) })));
        let _ = std::fs::remove_file(db.join("probe-count"));
        let ms = a.claude_models(&a.profile(&wb).unwrap()).await;
        assert_eq!(ms[0]["id"], "opus");
        assert_eq!(std::fs::read_to_string(db.join("probe-count")).unwrap(), "1", "one CLI for claude_models with expired token");
        // a token the service refuses is a dead login, in the words the failover reads
        creds(&db, "tok-dead", later);
        let e = a.claude_usage(Some(&a.profile(&wb).unwrap())).await.unwrap_err(); assert!(super::super::fallback::auth_text(&e), "{e}"); assert!(!e.contains("tok-dead"));
        let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn the_registry_adds_renames_removes_and_survives_a_restart_and_a_bad_file_is_not_trusted() {
        use crate::plat::fs::PermissionsExt as _;
        let (h, sd) = dirs("reg"); let a = mgr(&h, &sd);
        assert_eq!(a.request(&json!({"op":"add","provider":"grok","label":"x"})).await["error"], GENERIC); assert_eq!(a.request(&json!({"op":"add","provider":"claude","label":"  "})).await["error"], GENERIC);
        let id = add(&a, "claude", "Work\u{7}").await; let s = a.snapshot(); assert_eq!((prof(&s, &id)["label"].clone(), prof(&s, &id)["state"].clone(), prof(&s, &id)["epoch"].clone()), (json!("Work"), json!("disconnected"), json!(1)));
        let root = h.join("providers/accounts-v1");
        assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(root.join("profiles.json")).unwrap().permissions().mode() & 0o777, 0o600), 0o600); assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(root.join(&id)).unwrap().permissions().mode() & 0o777, 0o700), 0o700);
        assert_eq!(a.request(&json!({"op":"rename","profile":id,"label":"Home"})).await["profiles"][0]["label"], "Home"); assert_eq!(a.request(&json!({"op":"rename","profile":id,"label":""})).await["error"], GENERIC);
        let b = mgr(&h, &sd); assert_eq!(prof(&b.snapshot(), &id)["state"], "unchecked", "after a restart a profile is unchecked until asked"); assert_eq!(prof(&b.snapshot(), &id)["label"], "Home");
        assert_eq!(b.request(&json!({"op":"remove","profile":id})).await["profiles"], json!([])); assert!(!root.join(&id).exists());
        for _ in 0..12 { add(&b, "codex", "c").await; } assert_eq!(b.request(&json!({"op":"add","provider":"codex","label":"one more"})).await["error"], FULL, "at most 12");
        #[cfg(unix)] std::fs::set_permissions(root.join("profiles.json"), std::fs::Permissions::from_mode(0o644)).unwrap();
        #[cfg(windows)] std::fs::write(root.join("profiles.json"), "{").unwrap(); // no Unix mode bits
        let c = mgr(&h, &sd); assert_eq!(c.snapshot()["error"], "The private account registry could not be verified."); assert_eq!(c.request(&json!({"op":"list"})).await["error"], GENERIC);
        let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_claude_sign_in_shows_its_link_takes_the_pasted_code_and_connects_a_verified_account() {
        let _l = ENV.lock().unwrap_or_else(|e| e.into_inner()); std::env::set_var("ANTHROPIC_API_KEY", "sk-ant-should-not-leak");
        let (h, sd) = dirs("cl"); let a = mgr(&h, &sd); let id = add(&a, "claude", "Work").await;
        assert_eq!(a.request(&json!({"op":"status","profile":id})).await["profiles"][0]["state"], "disconnected", "nothing signed in");
        let s = a.request(&json!({"op":"login","profile":id,"mode":"device"})).await; assert_eq!(s["error"], "");
        let s = until(&a, |s| s["attempts"][0]["state"] == "waiting").await; let aid = s["attempts"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(s["attempts"][0]["url"], "https://claude.com/cai/oauth/authorize?code=true&client_id=x&state=STATE123"); assert_eq!(prof(&s, &id)["state"], "connecting");
        assert_eq!(a.request(&json!({"op":"login","profile":id})).await["error"], SIGNING_IN, "one request at a time, and it says why");
        let r = a.request(&json!({"op":"respond","profile":id,"attempt":aid,"code":"justacode"})).await; assert!(r["error"].as_str().unwrap().starts_with("Paste the complete authentication code"));
        let r = a.request(&json!({"op":"respond","profile":id,"attempt":aid,"code":"CODE#OTHER"})).await; assert!(r["error"].as_str().unwrap().starts_with("That code belongs to a different sign-in attempt"));
        assert_eq!(a.request(&json!({"op":"respond","profile":id,"attempt":aid,"code":"a\nb#c"})).await["error"], GENERIC);
        assert_eq!(a.request(&json!({"op":"respond","profile":id,"attempt":aid,"code":"CODE#STATE123"})).await["error"], "");
        let s = until(&a, |s| s["attempts"][0]["state"] == "done").await; let p = prof(&s, &id);
        assert_eq!((p["state"].clone(), p["epoch"].clone(), p["identity"]["email"].clone(), p["identity"]["plan"].clone()), (json!("connected"), json!(2), json!("a@example.com"), json!("max")), "{p}");
        assert_eq!(p["catalog"][0]["id"], "opus"); assert_eq!(p["allowance"]["windows"][0]["used_percent"], 42.5); assert_eq!(s["attempts"][0]["url"], "");
        // the account's own store, and the CLI never saw the host's credentials
        let store = h.join("providers/accounts-v1").join(&id); let stores: Vec<_> = std::fs::read_dir(&store).unwrap().flatten().filter(|e| e.path().is_dir()).collect(); assert_eq!(stores.len(), 1, "one store: the sign-in's");
        let env: Value = serde_json::from_str(&std::fs::read_to_string(stores[0].path().join("env.json")).unwrap()).unwrap(); assert_eq!(env["leak"], false, "ANTHROPIC_API_KEY is not passed to a profile's CLI");
        // status keeps it; a launch under the account is planned with its store; another epoch is refused
        assert_eq!(a.request(&json!({"op":"status","profile":id})).await["profiles"][0]["state"], "connected");
        let plan = a.launch_plan(&id, "2", "claude").await.unwrap(); assert!(plan.env.iter().any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v.contains(&id))); assert_eq!(&plan.args[..2], ["--setting-sources", "user"]);
        assert!(a.launch_plan(&id, "1", "claude").await.is_err()); assert!(a.launch_plan(&id, "2", "codex").await.is_err());
        // a different person signing in behind the profile's back moves the epoch: the old selection must be made again
        std::fs::write(stores[0].path().join("login.json"), json!({"email":"other@example.com","accountUuid":"u2","orgUuid":"o1"}).to_string()).unwrap();
        assert!(a.launch_plan(&id, "2", "claude").await.unwrap_err().contains("changed")); assert_eq!(prof(&a.snapshot(), &id)["epoch"], 3);
        // disconnect: logged out, epoch moves, the store is gone
        a.child_started(&id); assert_eq!(a.request(&json!({"op":"disconnect","profile":id})).await["error"], TURN_RUNNING, "not while a turn runs, and it says why"); a.child_ended(&id);
        let s = a.request(&json!({"op":"disconnect","profile":id})).await; assert_eq!((prof(&s, &id)["state"].clone(), prof(&s, &id)["epoch"].clone()), (json!("disconnected"), json!(4)));
        assert!(std::fs::read_dir(&store).unwrap().flatten().all(|e| !e.path().is_dir()), "the store is forgotten");
        std::env::remove_var("ANTHROPIC_API_KEY"); let _ = std::fs::remove_dir_all(&h);
    }
    /// Signs `id` in as `who` (what the stand-in's provider says: `email`, `org`, and with `user` the account's id), and its profile after it.
    async fn signed_in_as(a: &Arc<Accounts>, sd: &Path, id: &str, who: Value) -> Value {
        std::fs::write(sd.join("who.json"), who.to_string()).unwrap();
        assert_eq!(a.request(&json!({"op":"login","profile":id,"mode":"device"})).await["error"], "");
        let mine = |s: &Value| s["attempts"].as_array().unwrap().iter().rev().find(|t| t["profile"] == id).cloned().unwrap_or(Value::Null);
        let s = until(a, |s| matches!(mine(s)["state"].as_str(), Some("waiting" | "done"))).await;
        if prof(&s, id)["provider"] == "claude" { assert_eq!(a.request(&json!({"op":"respond","profile":id,"attempt":mine(&s)["id"],"code":"CODE#STATE123"})).await["error"], ""); }
        let s = until(a, |s| mine(s)["state"] == "done").await; prof(&s, id).clone()
    }
    /// What the hub writes for a snapshot when `d` is the saved default.
    fn default_after(a: &Accounts, provider: &str, d: &str) -> Option<String> {
        let key = format!("account.default.{provider}");
        let evs = super::super::accounts_hub::changes(&|k: &str| if k == key { d.to_string() } else { String::new() }, &a.snapshot(), 9);
        assert!(evs.iter().any(|e| e["key"] == "accounts.inventory"), "the new inventory is in the same write");
        evs.iter().find(|e| e["key"] == key.as_str()).map(|e| e["value"].as_str().unwrap().to_string())
    }
    #[tokio::test(flavor = "multi_thread")] async fn claude_refresh_checks_both_ids_even_when_status_omits_the_user() {
        use super::super::accounts::binding_show;
        let (h, sd) = dirs("identity-refresh");
        let a = mgr(&h, &sd);
        let id = add(&a, "claude", "Work").await;
        let me = json!({"email":"a@example.com","user":"u1","org":"o1"});
        signed_in_as(&a, &sd, &id, me.clone()).await;
        let saved = binding_show(&id, 2);
        let dir = a.directory(&a.profile(&id).unwrap()).unwrap();
        let write = |file: &str, data: Value| std::fs::write(dir.join(file), data.to_string()).unwrap();
        // Different CLI versions report or omit the UUID on refresh.
        write("login.json", json!({"email":"a@example.com","accountUuid":"u1","orgId":"o1"}));
        a.launch_plan(&id, "2", "claude").await.unwrap();
        let a = mgr(&h, &sd);
        write("login.json", json!({"email":"a@example.com","orgId":"o1"}));
        a.launch_plan(&id, "2", "claude").await.unwrap();
        assert_eq!(default_after(&a, "claude", &saved), None);
        write(".claude.json", Value::Null);
        assert_eq!(a.launch_plan(&id, "2", "claude").await.unwrap_err(), IDENTITY_CHANGED);
        assert_eq!(a.profile(&id).unwrap().epoch, 2);
        write(".claude.json", json!({"oauthAccount":{"emailAddress":"a@example.com","accountUuid":"u1","organizationUuid":"o1"}}));
        a.launch_plan(&id, "2", "claude").await.unwrap();
        write(".claude.json", json!({"oauthAccount":{"emailAddress":"a@example.com","accountUuid":"u2","organizationUuid":"o1"}}));
        assert_eq!(a.launch_plan(&id, "2", "claude").await.unwrap_err(), IDENTITY_CHANGED);
        assert_eq!(a.same_login_now(&id, 2), None);
        assert_eq!(default_after(&a, "claude", &saved), None);
        signed_in_as(&a, &sd, &id, me).await;
        let again = mgr(&h, &sd);
        assert_eq!(default_after(&again, "claude", &saved), Some(binding_show(&id, 4)));
        assert_eq!(again.same_login_now(&id, 2), Some(4));
        assert_eq!(again.same_login_now(&id, 3), None);
        let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_default_follows_a_new_sign_in_only_when_the_provider_names_the_same_login() {
        use super::super::accounts::binding_show;
        let me = || json!({"email":"a@example.com","user":"u1","org":"o1"});
        for (what, who, same) in [
            ("the same login", me(), true),
            ("another email of the same account and organisation", json!({"email":"new@example.com","user":"u1","org":"o1"}), true),
            ("another account", json!({"email":"b@example.com","user":"u2","org":"o1"}), false),
            ("the same email, another account", json!({"email":"a@example.com","user":"u2","org":"o1"}), false),
            ("the same email, another organisation", json!({"email":"a@example.com","user":"u1","org":"o2"}), false),
            ("the provider did not say whose account it is", json!({"email":"a@example.com","org":"o1"}), false),
            ("the CLI's file names another login than its status", json!({"email":"a@example.com","file":"b@example.com","user":"u1","org":"o1"}), false),
        ] {
            let (h, sd) = dirs("same"); let a = mgr(&h, &sd); let id = add(&a, "claude", "Work").await;
            let p = signed_in_as(&a, &sd, &id, me()).await; assert_eq!((p["epoch"].clone(), p["sameEpochs"].clone()), (json!(2), Value::Null), "{what}");
            let d = binding_show(&id, 2); assert_eq!(default_after(&a, "claude", &d), None, "{what}: a default that is right is not written");
            let p = signed_in_as(&a, &sd, &id, who).await; assert_eq!(p["epoch"], 3, "{what}");
            let moved = same.then(|| binding_show(&id, 3));
            assert_eq!(default_after(&a, "claude", &d), moved, "{what}"); assert_eq!(a.same_login_now(&id, 2), same.then_some(3), "{what}: a thread bound to it");
            // the hub stopped between the registry and the log: the next start writes what was missed
            let again = mgr(&h, &sd); assert_eq!(default_after(&again, "claude", &d), moved, "{what}, after a restart");
            // a number from before the hub knew who it was, and another account's default
            assert_eq!(default_after(&a, "claude", &binding_show(&id, 1)), None, "{what}"); assert_eq!(default_after(&a, "claude", &binding_show("", 0)), None, "{what}");
            let raw = std::fs::read_to_string(h.join("providers/accounts-v1/profiles.json")).unwrap(); for x in ["u1", "u2", "o1", "o2", "example.com"] { assert!(!raw.contains(&format!("\"{x}")), "{what}: the registry names nobody: {raw}") }
            let _ = std::fs::remove_dir_all(&h);
        }
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_sign_in_that_is_cancelled_moves_no_default_and_the_one_after_a_sign_out_does() {
        use super::super::accounts::binding_show;
        let me = || json!({"email":"a@example.com","user":"u1","org":"o1"});
        let (h, sd) = dirs("samec"); let a = mgr(&h, &sd); let id = add(&a, "claude", "Work").await; signed_in_as(&a, &sd, &id, me()).await;
        let d = binding_show(&id, 2);
        a.request(&json!({"op":"login","profile":id})).await;
        let s = until(&a, |s| s["attempts"].as_array().unwrap().iter().any(|t| t["state"] == "waiting")).await; let aid = s["attempts"].as_array().unwrap().iter().find(|t| t["state"] == "waiting").unwrap()["id"].clone();
        assert_eq!(default_after(&a, "claude", &d), None, "under way");
        a.request(&json!({"op":"cancel","profile":id,"attempt":aid})).await;
        let s = a.snapshot(); assert_eq!((prof(&s, &id)["epoch"].clone(), prof(&s, &id)["state"].clone()), (json!(2), json!("connected"))); assert_eq!(default_after(&a, "claude", &d), None, "cancelled: nothing moved");
        // signed out: the number moves with nobody behind it; the same login signed in after it is known again
        a.request(&json!({"op":"disconnect","profile":id})).await; assert_eq!((prof(&a.snapshot(), &id)["epoch"].clone(), default_after(&a, "claude", &d)), (json!(3), None));
        signed_in_as(&a, &sd, &id, me()).await; assert_eq!(default_after(&a, "claude", &d), Some(binding_show(&id, 4)));
        // an account signed in before the hub kept who it was: read from its own files at the next sign-in
        a.update(&id, |p| { p.who = String::new(); p.past.clear() }).unwrap();
        signed_in_as(&a, &sd, &id, me()).await; assert_eq!((default_after(&a, "claude", &binding_show(&id, 4)), default_after(&a, "claude", &d)), (Some(binding_show(&id, 5)), None), "only the last number; the older ones stay unproven");
        let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_codex_login_is_the_same_only_for_the_same_user_of_the_same_account() {
        use super::super::accounts::binding_show;
        for (user, same) in [("m1", true), ("m2", false), ("", false)] {
            let (h, sd) = dirs("samex"); let a = mgr(&h, &sd); let id = add(&a, "codex", "Team").await;
            signed_in_as(&a, &sd, &id, json!({"email":"c@example.com","user":"m1"})).await;
            signed_in_as(&a, &sd, &id, json!({"email":"c@example.com","user":user})).await;
            assert_eq!(default_after(&a, "codex", &binding_show(&id, 2)), same.then(|| binding_show(&id, 3)), "a team's account, user {user:?}");
            let _ = std::fs::remove_dir_all(&h);
        }
    }
    #[test] fn claude_code_validation_checks_state_when_present_and_skips_when_absent() {
        let long_url = "https://claude.com/cai/oauth/authorize?code=true&client_id=x&state=STATE123";
        assert_eq!(claude_code_error(long_url, "CODE#STATE123"), "");
        assert_eq!(claude_code_error(long_url, " CODE#STATE123 "), "");
        assert!(claude_code_error(long_url, "CODE#OTHER").starts_with("That code belongs to a different sign-in attempt"));
        for bad in ["justacode", "CODE#", "#STATE123", "A#B#C", ""] {
            assert!(claude_code_error(long_url, bad).starts_with("Paste the complete authentication code"), "{bad}");
        }

        let short_url = "https://claude.ai/oauth/authorize?z-oxvJ9x8y7z";
        assert_eq!(claude_code_error(short_url, "CODE#STATE123"), "");
        assert_eq!(claude_code_error(short_url, "CODE#OTHER"), "");
        for bad in ["justacode", "CODE#", "#STATE123", "A#B#C", ""] {
            assert!(claude_code_error(short_url, bad).starts_with("Paste the complete authentication code"), "{bad}");
        }
    }
    #[tokio::test(flavor = "multi_thread")] async fn second_claude_account_captures_split_chunk_url_across_login_and_setup_token() {
        let (h, sd) = dirs("cl-split");
        let split_claude = CLAUDE
            .replace(
                r#"print("Open https://claude.com/cai/oauth/authorize?code=true&client_id=x&state=STATE123 to sign in", flush=True)"#,
                "sys.stdout.write(\"Open https://claude.ai/oauth/authorize?code=true&client_id=x&state=STA\"); sys.stdout.flush(); time.sleep(0.15); print(\"TE123 to sign in\", flush=True)",
            )
            .replace(
                r#"out(rec["prompt"])"#,
                "p = rec[\"prompt\"]; cut = p.rfind(\"state=STA\") + len(\"state=STA\"); out(p[:cut]); time.sleep(0.15); out(p[cut:])",
            )
            .replace(r#""a@example.com""#, r#""second@example.com""#);
        assert_ne!(split_claude, CLAUDE);
        crate::plat::tmp::exe(&sd.join("claude"), split_claude);

        let a = mgr(&h, &sd);
        let mem = Arc::new(MemTokens::default());
        a.set_tokens(mem.clone());
        let (_first, _) = a.plant("claude", "First", "first@example.com", Value::Null).await;

        // Second Claude account via `auth login`: split mid-state= and using claude.ai/oauth/authorize?code=true.
        let second = add(&a, "claude", "Second").await;
        assert_eq!(a.request(&json!({"op":"login","profile":second,"mode":"device"})).await["error"], "");
        let s = until(&a, |s| s["attempts"].as_array().unwrap().iter().any(|t| t["profile"] == second.as_str() && t["state"] == "waiting")).await;
        let att = s["attempts"].as_array().unwrap().iter().find(|t| t["profile"] == second.as_str()).unwrap();
        let aid = att["id"].as_str().unwrap().to_string();
        assert_eq!(att["url"], "https://claude.ai/oauth/authorize?code=true&client_id=x&state=STATE123");
        assert_eq!(a.request(&json!({"op":"respond","profile":second,"attempt":aid,"code":"CODE#STATE123"})).await["error"], "");
        let s = until(&a, |s| s["attempts"].as_array().unwrap().iter().any(|t| t["id"] == aid.as_str() && t["state"] == "done")).await;
        let p2 = prof(&s, &second);
        assert_eq!((p2["state"].clone(), p2["identity"]["email"].clone()), (json!("connected"), json!("second@example.com")), "{p2}");

        // Second Claude sync account via `setup-token` PTY: split mid-state= before the trailing escape sequence.
        let s = a.request(&json!({"op":"synctoken","profile":second})).await;
        assert_eq!(s["error"], "", "{s}");
        let sync_id = s["made"].as_str().unwrap().to_string();
        let s = until(&a, |s| s["attempts"].as_array().unwrap().iter().any(|t| t["profile"] == sync_id.as_str() && t["state"] == "waiting")).await;
        let sync_att = s["attempts"].as_array().unwrap().iter().find(|t| t["profile"] == sync_id.as_str()).unwrap();
        let sync_aid = sync_att["id"].as_str().unwrap().to_string();
        assert!(sync_att["url"].as_str().unwrap().ends_with("&state=STATE123"), "full URL captured after split chunk: {}", sync_att["url"]);
        assert_eq!(a.request(&json!({"op":"respond","profile":sync_id,"attempt":sync_aid,"code":"CODE#STATE123"})).await["error"], "");
        let s = until(&a, |s| prof(s, &sync_id)["state"] == "connected").await;
        assert!(mem.get(&sync_id).unwrap().starts_with("sk-ant-oat01-"));
        assert_eq!(prof(&s, &sync_id)["identity"]["email"], "second@example.com");
        let _ = std::fs::remove_dir_all(&h);
    }

    // ---- gateway accounts ----
    #[test] fn a_gateway_url_is_https_or_this_machine_and_its_key_is_one_line() {
        assert_eq!(gateway_url(" https://openrouter.ai/api/ "), "https://openrouter.ai/api");
        assert_eq!(gateway_url("http://127.0.0.1:8099"), "http://127.0.0.1:8099"); assert_eq!(gateway_url("http://localhost:4000/v"), "http://localhost:4000/v");
        for bad in ["http://example.com", "ftp://x", "https://u:p@host", "https://h/?k=v", "https://h/#f", "https://h/a b", "https://h/\"x", "", "https://"] { assert_eq!(gateway_url(bad), "", "{bad}") }
        assert_eq!(gateway_host("https://openrouter.ai/api"), "openrouter.ai"); assert_eq!(gateway_host("http://[::1]:9/x"), "[::1]");
        assert!(gateway_key_ok("sk-or-v1-abcdef0123") && !gateway_key_ok("short") && !gateway_key_ok("sk or v1 with space") && !gateway_key_ok("sk-\"quote\"-123"));
    }
    #[test] fn a_gateway_child_runs_on_its_url_and_key_and_never_on_the_hubs_anthropic_variables() {
        let (h, sd) = dirs("gwenv"); let a = mgr(&h, &sd); let mem = Arc::new(MemTokens::default()); a.set_tokens(mem.clone());
        let gw = Profile { id: new_id(), provider: "claude".into(), label: "OpenRouter".into(), epoch: 2, state: "connected".into(), kind: GATEWAY.into(), base_url: GATEWAY_URL.into(), ..Profile::default() };
        assert!(a.environment(Some(&gw)).is_err(), "no key: no child, never the person's own login");
        mem.put(&gw.id, "OpenRouter", "sk-or-v1-KEY123");
        let e = a.environment(Some(&gw)).unwrap();
        for (k, v) in [("ANTHROPIC_BASE_URL", GATEWAY_URL), ("ANTHROPIC_AUTH_TOKEN", "sk-or-v1-KEY123"), ("ANTHROPIC_API_KEY", ""), ("CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY", "1")] { assert!(e.contains(&(k.into(), v.into())), "{k}") }
        assert!(e.iter().any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v.contains(&gw.id)), "a store of its own: the person's claude.ai login is never touched");
        assert_eq!(claude_pre(Some(&gw)), ["--setting-sources", "user"], "no claude.ai login is forced on a gateway");
        let cli = Profile { id: new_id(), kind: String::new(), base_url: String::new(), ..gw.clone() };
        assert!(!a.environment(Some(&cli)).unwrap().iter().any(|(k, _)| k.starts_with("ANTHROPIC_")), "a claude.ai account's child gets none of it");
        // the hub's own variables are removed first, then the gateway's set: what reaches the child is the account's only
        let host = || ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_CUSTOM_HEADERS", "CLAUDE_CODE_OAUTH_TOKEN", "PATH"].iter().map(|s| s.to_string());
        let (rm, set) = env_plan(host(), &e, true);
        assert_eq!(rm.len(), 5, "{rm:?}"); assert!(!rm.contains(&"PATH".to_string())); assert_eq!(set, e);
        let mut child: HashMap<String, String> = host().map(|k| (k.clone(), format!("hub-{k}"))).collect(); for k in &rm { child.remove(k); } for (k, v) in &set { child.insert(k.clone(), v.clone()); }
        assert_eq!((child["ANTHROPIC_BASE_URL"].as_str(), child["ANTHROPIC_AUTH_TOKEN"].as_str(), child["ANTHROPIC_API_KEY"].as_str()), (GATEWAY_URL, "sk-or-v1-KEY123", ""));
        assert!(!child.contains_key("ANTHROPIC_CUSTOM_HEADERS") && !child.contains_key("CLAUDE_CODE_OAUTH_TOKEN") && child["PATH"] == "hub-PATH");
        let _l = ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("ANTHROPIC_BASE_URL", "https://hub.example"); std::env::set_var("ANTHROPIC_AUTH_TOKEN", "hub-token");
        let gone = scrub_for(&e); assert!(gone.contains(&"ANTHROPIC_BASE_URL".to_string()) && gone.contains(&"ANTHROPIC_AUTH_TOKEN".to_string()), "a turn's spawn removes the hub's before it sets the account's");
        std::env::remove_var("ANTHROPIC_BASE_URL"); std::env::remove_var("ANTHROPIC_AUTH_TOKEN"); let _ = std::fs::remove_dir_all(&h);
    }
    /// A gateway's models list as OpenRouter answers it: two models with tools, one without (left out), and the key and URL it was asked with.
    fn fake_gateway(code: u16, seen: Arc<Mutex<Vec<(String, String)>>>) -> super::super::claude_usage::GatewayGet {
        Arc::new(move |url: String, key: String| { let seen = seen.clone(); Box::pin(async move {
            seen.lock().unwrap().push((url, key));
            Ok((code, json!({"data":[{"id":"openai/gpt-6","name":"OpenAI: GPT-6","supported_parameters":["tools","reasoning"]},{"id":"meta/no-tools","name":"No tools","supported_parameters":["temperature"]},{"id":"anthropic/claude-opus-5.5","name":"Anthropic: Claude Opus 5.5","supported_parameters":["tools"]}]})))
        }) })
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_gateway_account_keeps_its_key_in_the_vault_lists_the_gateways_models_and_survives_a_restart() {
        let (h, sd) = dirs("gwadd"); let a = mgr(&h, &sd); let mem = Arc::new(MemTokens::default()); a.set_tokens(mem.clone());
        let seen: Arc<Mutex<Vec<(String, String)>>> = Default::default(); a.set_gateway_get(fake_gateway(200, seen.clone()));
        let key = "sk-or-v1-SECRET0123456789";
        let bad = a.request(&json!({"op":"add","provider":"claude","kind":"gateway","baseUrl":"http://example.com","key":key})).await; assert!(bad["error"].as_str().unwrap().contains("https://"), "{bad}");
        let bad = a.request(&json!({"op":"add","provider":"claude","kind":"gateway","key":"no"})).await; assert!(bad["error"].as_str().unwrap().contains("API key"), "{bad}");
        let s = a.request(&json!({"op":"add","provider":"claude","kind":"gateway","label":"","key":key})).await;
        assert_eq!(s["error"], "", "{s}"); let id = s["made"].as_str().unwrap().to_string(); let p = prof(&s, &id);
        assert_eq!((p["kind"].as_str().unwrap(), p["state"].as_str().unwrap(), p["label"].as_str().unwrap(), p["baseUrl"].as_str().unwrap(), p["identity"]["host"].as_str().unwrap()), (GATEWAY, "connected", "OpenRouter", GATEWAY_URL, "openrouter.ai"));
        assert!(p["allowance"].is_null(), "no usage reading, nor a failed one");
        assert_eq!(p["catalog"], json!([{"id":"openai/gpt-6","label":"OpenAI: GPT-6 \u{b7} openai/gpt-6","efforts":["low","high"]},{"id":"anthropic/claude-opus-5.5","label":"Anthropic: Claude Opus 5.5 \u{b7} anthropic/claude-opus-5.5","efforts":[]}]),
            "the gateway's models with tools, the CLI's efforts where it lists the model");
        assert_eq!(seen.lock().unwrap().clone(), [(GATEWAY_URL.to_string(), key.to_string())], "its list asked once, with its key");
        assert_eq!(mem.get(&id).as_deref(), Some(key), "the key is in the vault");
        let reg = std::fs::read_to_string(a.root().join("profiles.json")).unwrap();
        assert!(!reg.contains(key) && !a.snapshot().to_string().contains(key) && reg.contains("\"baseUrl\""), "never in the registry or a snapshot");
        // the probe ran Claude Code with the gateway's variables, and no claude.ai login forced on it
        let dir = a.root().join(&id); let env: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("gw-env.json")).unwrap()).unwrap();
        assert_eq!((env["base"].as_str().unwrap(), env["token"].as_str().unwrap(), env["api_key"].as_str().unwrap()), (GATEWAY_URL, key, ""));
        assert!(!env["argv"].to_string().contains("forceLoginMethod"));
        let epoch = p["epoch"].as_u64().unwrap();
        let plan = a.launch_plan(&id, &epoch.to_string(), "claude").await.unwrap();
        assert!(plan.env.contains(&("ANTHROPIC_AUTH_TOKEN".into(), key.into())) && plan.args == ["--setting-sources", "user"], "{:?}", plan.args);
        assert!(a.request(&json!({"op":"login","profile":id})).await["error"].as_str().unwrap().contains("no sign-in"));
        // a restart: the URL from the registry, the models from its folder (so a thread on it keeps its model), the key still only in the vault
        let again = mgr(&h, &sd); let sp = again.snapshot(); let q = prof(&sp, &id);
        assert_eq!((q["kind"].as_str().unwrap(), q["baseUrl"].as_str().unwrap(), q["catalog"].as_array().unwrap().len()), (GATEWAY, GATEWAY_URL, 2));
        assert!(!std::fs::read_to_string(dir.join(GATEWAY_MODELS)).unwrap().contains(key));
        // removed: its key goes from the vault
        assert_eq!(a.request(&json!({"op":"remove","profile":id})).await["error"], ""); assert!(mem.get(&id).is_none());
        let _ = std::fs::remove_dir_all(&h);
    }
    #[test] fn a_codex_gateway_child_runs_on_its_url_and_key_and_never_on_the_hubs_openai_variables() {
        let h = crate::plat::tmp::dir("cgwenv");
        let a = Arc::new(Accounts::open(&h, Arc::new(|p: &str| Ok(PathBuf::from(p)))));
        let mem = Arc::new(MemTokens::default()); a.set_tokens(mem.clone());
        let gw = Profile { id: new_id(), provider: "codex".into(), label: "Local Proxy".into(), epoch: 2, state: "connected".into(), kind: GATEWAY.into(), base_url: "http://localhost:8317/v1".into(), ..Profile::default() };
        assert!(a.environment(Some(&gw)).is_err(), "no key: no child, never the person's own login");
        let key = "sk-proxy-SECRET9988";
        mem.put(&gw.id, "Local Proxy", key);
        let e = a.environment(Some(&gw)).unwrap();
        for (k, v) in [("OPENAI_BASE_URL", "http://localhost:8317/v1"), ("OPENAI_API_KEY", key), ("CODEX_API_KEY", key), ("RUST_LOG", "error")] {
            assert!(e.contains(&(k.into(), v.into())), "{k}");
        }
        assert!(e.iter().any(|(k, v)| k == "CODEX_HOME" && v.contains(&gw.id)), "a store of its own: ~/.codex is never touched");
        assert!(!e.iter().any(|(k, _)| k.starts_with("ANTHROPIC_")), "Codex gateway sets no Anthropic variables");
        let args = codex_pre(&gw);
        assert!(args.contains(&"model_provider=\"gateway\"".to_string()), "{args:?}");
        assert!(args.contains(&"model_providers.gateway.base_url=\"http://localhost:8317/v1\"".to_string()), "{args:?}");
        assert!(args.contains(&"model_providers.gateway.env_key=\"OPENAI_API_KEY\"".to_string()), "{args:?}");
        assert!(args.contains(&"model_providers.gateway.wire_api=\"responses\"".to_string()), "{args:?}");
        assert!(args.contains(&"model_providers.gateway.supports_websockets=false".to_string()), "{args:?}");
        assert!(!args.join(" ").contains(key), "the API key must never appear in argv");
        let cli = Profile { id: new_id(), kind: String::new(), base_url: String::new(), ..gw.clone() };
        assert!(!a.environment(Some(&cli)).unwrap().iter().any(|(k, _)| k.starts_with("OPENAI_") || k == "CODEX_API_KEY"), "a ChatGPT Codex account gets no gateway env");
        assert!(codex_pre(&cli).contains(&"model_provider=\"openai\"".to_string()));
        // the hub's own OpenAI/Codex credentials (including CODEX_API_KEY) are scrubbed first, then the gateway's set
        let host = || ["OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_ORG_ID", "CODEX_API_KEY", "CODEX_AUTH_TOKEN", "PATH"].iter().map(|s| s.to_string());
        let (rm, set) = env_plan(host(), &e, true);
        assert_eq!(rm.len(), 5, "{rm:?}"); assert!(!rm.contains(&"PATH".to_string())); assert_eq!(set, e);
        let mut child: HashMap<String, String> = host().map(|k| (k.clone(), format!("hub-{k}"))).collect();
        for k in &rm { child.remove(k); }
        for (k, v) in &set { child.insert(k.clone(), v.clone()); }
        assert_eq!((child["OPENAI_BASE_URL"].as_str(), child["OPENAI_API_KEY"].as_str(), child["CODEX_API_KEY"].as_str()), ("http://localhost:8317/v1", key, key));
        assert!(!child.contains_key("OPENAI_ORG_ID") && !child.contains_key("CODEX_AUTH_TOKEN") && child["PATH"] == "hub-PATH");
        let _l = ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("OPENAI_BASE_URL", "https://hub.example/v1"); std::env::set_var("CODEX_API_KEY", "hub-codex-key");
        let gone = scrub_for(&e);
        assert!(gone.contains(&"OPENAI_BASE_URL".to_string()) && gone.contains(&"CODEX_API_KEY".to_string()), "scrub_for strips inherited Codex/OpenAI vars");
        std::env::remove_var("OPENAI_BASE_URL"); std::env::remove_var("CODEX_API_KEY");
        let _ = std::fs::remove_dir_all(&h);
    }

    // ---- sync accounts ----
    #[test] fn only_a_sync_accounts_child_gets_the_token_and_every_named_child_loses_the_inherited_one() {
        let (h, sd) = dirs("syncenv"); let a = mgr(&h, &sd); let mem = Arc::new(MemTokens::default()); a.set_tokens(mem.clone());
        let cli = Profile { id: new_id(), provider: "claude".into(), label: "W".into(), epoch: 1, state: "connected".into(), ..Profile::default() };
        let sync = Profile { id: new_id(), kind: SYNC.into(), ..cli.clone() };
        assert!(a.environment(Some(&sync)).is_err(), "no token: no child, never the person's own login");
        mem.put(&sync.id, "W", "sk-ant-oat01-T");
        let e = a.environment(Some(&sync)).unwrap(); assert!(e.contains(&("CLAUDE_CODE_OAUTH_TOKEN".into(), "sk-ant-oat01-T".into()))); assert!(e.iter().any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v.contains(&sync.id)));
        assert!(!a.environment(Some(&cli)).unwrap().iter().any(|(k, _)| k == "CLAUDE_CODE_OAUTH_TOKEN"), "a CLI login's child has none");
        let host = || ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "PATH"].iter().map(|s| s.to_string());
        let (rm, set) = env_plan(host(), &e, true); assert!(rm.contains(&"CLAUDE_CODE_OAUTH_TOKEN".to_string()) && !rm.contains(&"PATH".to_string())); assert_eq!(set, e, "removed from the host's, then its own set");
        assert!(!env_plan(host(), &[], false).0.contains(&"CLAUDE_CODE_OAUTH_TOKEN".to_string()), "the CLI's own login keeps the host's environment");
        assert!(unset_env("CLAUDE_CODE_OAUTH_TOKEN") && unset_env("CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR"));
        let _l = ENV.lock().unwrap_or_else(|e| e.into_inner()); std::env::set_var("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-HOST");
        assert!(scrub_for(&a.environment(Some(&cli)).unwrap()).contains(&"CLAUDE_CODE_OAUTH_TOKEN".to_string()), "a turn on a named account loses the hub's");
        assert!(scrub_for(&[]).is_empty(), "a turn on the CLI's own login keeps it");
        std::env::remove_var("CLAUDE_CODE_OAUTH_TOKEN"); let _ = std::fs::remove_dir_all(&h);
    }
    fn sp(id: &str, origin: &str, state: &str) -> Profile { Profile { id: id.into(), provider: "claude".into(), label: "S".into(), epoch: 3, state: state.into(), kind: SYNC.into(), origin: origin.into(), identity: json!({"email":"s@x"}), ..Profile::default() } }
    #[test] fn an_announcement_adds_renews_signs_out_and_removes_only_what_its_machine_made() {
        let (a, b, c, mine, cli) = (new_id(), new_id(), new_id(), new_id(), new_id());
        let cur = vec![sp(&a, "L1", "connected"), sp(&b, "L1", "connected"), sp(&mine, "", "connected"), sp(&c, "L2", "connected"), Profile { id: cli.clone(), provider: "claude".into(), label: "W".into(), epoch: 2, state: "connected".into(), ..Profile::default() }];
        let tok = |x: &str| format!("sk-ant-oat01-{x}{}", "z".repeat(30));
        let have = |id: &str| if id == a { Some(tok("old")) } else if id == b { Some(tok("b")) } else { None };
        let d = new_id();
        let items = vec![json!({"id":a,"label":"Work sync","email":"w@x","plan":"max","token":tok("new"),"madeAt":10,"expiresAt":20}), json!({"id":b,"label":"S","email":"s@x","token":""}), json!({"id":d,"label":"New","email":"n@x","token":tok("d"),"expiresAt":99}),
            json!({"id":mine,"label":"Hijack","token":tok("h")}), json!({"id":cli,"label":"Hijack","token":tok("h")}), json!({"id":"bad","label":"X","token":tok("x")}), json!({"id":new_id(),"label":"X","token":"not a token"})];
        let m = sync_merge(&cur, "L1", &items, &have);
        let get = |id: &str| m.profiles.iter().find(|p| p.id == id).cloned();
        let pa = get(&a).unwrap(); assert_eq!((pa.label.as_str(), pa.identity["plan"].as_str().unwrap(), pa.expires_at, pa.epoch), ("Work sync", "max", 20, 3), "renewed in place, same epoch");
        assert!(m.put.iter().any(|(id, _, t)| *id == a && *t == tok("new")), "the new token is kept");
        assert_eq!(get(&b).unwrap().state, "disconnected"); assert!(m.del.contains(&b), "signed out there: its token goes here");
        let pd = get(&d).unwrap(); assert_eq!((pd.kind.as_str(), pd.origin.as_str(), pd.state.as_str(), pd.provider.as_str(), pd.expires_at), (SYNC, "L1", "unchecked", "claude", 99), "a new one, with its id");
        assert_eq!(get(&mine).unwrap().label, "S", "this machine's own is never another's to change"); assert_eq!(get(&cli).unwrap().label, "W", "nor a CLI login");
        assert!(get(&c).is_some(), "another machine's stays"); assert!(get("bad").is_none());
        assert_eq!(m.changed, 3);
        let m2 = sync_merge(&m.profiles, "L1", &items[..1], &|_| Some(tok("new")));
        assert_eq!((m2.removed.len(), m2.changed), (2, 2), "the ones it no longer names are removed: {:?}", m2.removed); assert!(m2.del.contains(&d) && m2.del.contains(&b));
        assert_eq!(sync_merge(&m2.profiles, "L1", &items[..1], &|_| Some(tok("new"))).changed, 0, "told again unchanged: nothing moves");
        // a check here wrote more into who it is (its sign-in method, its org): the same account, told again, is no change (Nov 11, boat-hub counted each ten-minute repeat)
        let mut m3 = m2.profiles.clone(); for p in m3.iter_mut().filter(|p| p.id == a) { p.identity = json!({"email":"w@x","plan":"max","auth":"oauth_token","org":"o1"}); p.state = "connected".into() }
        assert_eq!(sync_merge(&m3, "L1", &items[..1], &|_| Some(tok("new"))).changed, 0, "who it is is its email and plan");
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_sync_token_is_made_by_setup_token_kept_in_the_vault_used_by_its_turns_and_carried_to_another_machine() {
        let _l = ENV.lock().unwrap_or_else(|e| e.into_inner()); std::env::set_var("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-should-not-leak-from-the-host");
        let (h, sd) = dirs("sync"); let a = mgr(&h, &sd); let mem = Arc::new(MemTokens::default()); a.set_tokens(mem.clone());
        let work = { let (id, _) = a.plant("claude", "Work", "w@example.com", Value::Null).await; id };
        // made next to a connected account: its name and who it is, and setup-token started at once
        let s = a.request(&json!({"op":"synctoken","profile":work})).await; assert_eq!(s["error"], "", "{s}"); let id = s["made"].as_str().unwrap().to_string();
        assert_eq!((prof(&s, &id)["kind"].as_str().unwrap(), prof(&s, &id)["label"].as_str().unwrap(), prof(&s, &id)["identity"]["email"].as_str().unwrap()), (SYNC, "Work sync", "w@example.com"));
        let s = until(&a, |s| s["attempts"].as_array().map_or(false, |x| x.iter().any(|t| t["profile"] == id.as_str() && t["state"] == "waiting"))).await;
        let att = s["attempts"].as_array().unwrap().iter().find(|t| t["profile"] == id.as_str()).unwrap().clone();
        let url = att["url"].as_str().unwrap();
        assert!(url.starts_with("https://claude.com/cai/oauth/authorize?code=true&client_id=") && url.ends_with("&state=STATE123") && !url.contains(['\u{1b}', '\u{7}']), "the link, out of the terminal's colours and its hyperlink: {url}");
        assert_eq!(a.request(&json!({"op":"respond","profile":id,"attempt":att["id"],"code":"CODE#STATE123"})).await["error"], "");
        let s = until(&a, |s| prof(s, &id)["state"] == "connected").await; let p = prof(&s, &id);
        let tok = format!("sk-ant-oat01-{}", "A".repeat(90));
        assert_eq!(mem.get(&id).as_deref(), Some(tok.as_str()), "the token is in the vault");
        assert!(!s.to_string().contains(&tok) && !a.snapshot().to_string().contains("sk-ant-oat01-A"), "and nowhere a client is told");
        let ends = p["tokenExpiresAt"].as_u64().unwrap(); assert!(ends >= now_s() + TOKEN_LIFE - 60 && ends <= now_s() + TOKEN_LIFE, "a year");
        let env: Value = serde_json::from_str(&std::fs::read_to_string(h.join("providers/accounts-v1").join(&id).join("env.json")).unwrap()).unwrap();
        assert_eq!(env["token"].as_str().unwrap(), tok, "its status check ran on its own token, not the host's");
        let epoch = p["epoch"].as_u64().unwrap();
        let plan = a.launch_plan(&id, &epoch.to_string(), "claude").await.unwrap();
        assert!(plan.env.contains(&("CLAUDE_CODE_OAUTH_TOKEN".into(), tok.clone()))); assert_eq!(plan.args, ["--setting-sources", "user"], "no claude.ai-only setting over a token");
        let wplan = a.launch_plan(&work, "2", "claude").await.unwrap(); assert!(!wplan.env.iter().any(|(k, _)| k == "CLAUDE_CODE_OAUTH_TOKEN"), "a CLI login's turn never gets one");
        // a restart keeps the account whole, its token in the vault only
        let reg = std::fs::read_to_string(h.join("providers/accounts-v1/profiles.json")).unwrap(); assert!(!reg.contains("sk-ant-oat01"), "no token in the registry");
        let again = mgr(&h, &sd); again.set_tokens(mem.clone()); let sn = again.snapshot(); let q = prof(&sn, &id);
        assert_eq!((q["kind"].as_str().unwrap(), q["identity"]["email"].as_str().unwrap(), q["tokenExpiresAt"].as_u64().unwrap()), (SYNC, "w@example.com", ends));
        // the other machine: told it, it has it with the same id, its token in its own vault; a turn there gets the token
        let (h2, _) = dirs("sync-b"); let b = mgr(&h2, &sd); let mem2 = Arc::new(MemTokens::default()); b.set_tokens(mem2.clone());
        let out = a.sync_out().unwrap(); assert_eq!(out.len(), 1, "only the sync account goes: {out:?}"); assert_eq!(out[0]["id"], id.as_str());
        assert_eq!(b.sync_in("LA", &out), Ok(1)); assert_eq!(mem2.get(&id).as_deref(), Some(tok.as_str()));
        let bp = prof(&b.snapshot(), &id).clone(); assert_eq!((bp["origin"].as_str().unwrap(), bp["state"].as_str().unwrap()), ("LA", "unchecked"));
        let bplan = b.launch_plan(&id, &bp["epoch"].as_u64().unwrap().to_string(), "claude").await.unwrap(); assert!(bplan.env.contains(&("CLAUDE_CODE_OAUTH_TOKEN".into(), tok.clone())));
        assert!(b.sync_out().unwrap().is_empty(), "what it was given it does not announce");
        // renewal: a new token, the same account and epoch everywhere
        std::env::set_var("STANDIN_TOKEN", format!("sk-ant-oat01-{}", "B".repeat(90)));
        let att = { a.request(&json!({"op":"login","profile":id})).await; let s = until(&a, |s| s["attempts"].as_array().unwrap().iter().any(|t| t["profile"] == id.as_str() && t["state"] == "waiting")).await; s["attempts"].as_array().unwrap().iter().rev().find(|t| t["profile"] == id.as_str()).unwrap()["id"].clone() };
        a.request(&json!({"op":"respond","profile":id,"attempt":att,"code":"CODE#STATE123"})).await;
        let s = until(&a, |s| s["attempts"].as_array().unwrap().iter().any(|t| t["id"] == att && t["state"] == "done")).await; std::env::remove_var("STANDIN_TOKEN");
        assert_eq!(prof(&s, &id)["epoch"].as_u64().unwrap(), epoch, "a renewal is the same account"); assert!(mem.get(&id).unwrap().contains("BBBB"));
        assert_eq!(b.sync_in("LA", &a.sync_out().unwrap()), Ok(1)); assert!(mem2.get(&id).unwrap().contains("BBBB"), "the renewal reaches the other machine");
        // removed where it was made: gone there and, told, here
        assert_eq!(a.request(&json!({"op":"remove","profile":id})).await["error"], ""); assert!(mem.get(&id).is_none(), "its token leaves the vault");
        assert_eq!(b.sync_in("LA", &a.sync_out().unwrap()), Ok(1)); assert!(b.snapshot()["profiles"].as_array().unwrap().iter().all(|p| p["id"] != id.as_str())); assert!(mem2.get(&id).is_none());
        std::env::remove_var("CLAUDE_CODE_OAUTH_TOKEN"); let _ = std::fs::remove_dir_all(&h); let _ = std::fs::remove_dir_all(&h2);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_locked_vault_announces_nothing_so_no_machine_removes_what_it_holds() {
        struct Locked; impl Tokens for Locked { fn get(&self, _: &str) -> Option<String> { None } fn put(&self, _: &str, _: &str, _: &str) -> bool { false } fn del(&self, _: &str) {} fn open(&self) -> bool { false } }
        let (h, sd) = dirs("synclock"); let a = mgr(&h, &sd); a.set_tokens(Arc::new(Locked));
        assert!(a.sync_out().is_none(), "a locked vault says nothing, not even that there is nothing");
        let s = a.request(&json!({"op":"add","provider":"claude","kind":"sync","label":"S"})).await; let id = s["made"].as_str().unwrap().to_string();
        a.update(&id, |p| p.state = "connected".into()).unwrap();
        assert!(a.sync_out().is_none()); assert!(a.sync_in("L", &[]).is_err());
        let _ = std::fs::remove_dir_all(&h);
    }
    async fn connect(a: &Arc<Accounts>, id: &str) {
        a.request(&json!({"op":"login","profile":id})).await; let s = until(a, |s| s["attempts"][0]["state"] == "waiting").await; let aid = s["attempts"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(a.request(&json!({"op":"respond","profile":id,"attempt":aid,"code":"CODE#STATE123"})).await["error"], "");
        until(a, |s| s["attempts"][0]["state"] == "done").await;
    }
    /// The kinds of account that are signed in to, each with a check of its own right after.
    const SIGNED_IN: [&str; 3] = ["claude", "codex", "sync"];
    fn attempt_of(s: &Value, id: &str) -> Value { s["attempts"].as_array().unwrap().iter().filter(|t| t["profile"] == id).last().cloned().unwrap_or(Value::Null) }
    /// A manager whose checks wait `routine`, and `after` right after a sign-in, and an account of `kind`.
    async fn slow(tag: &str, kind: &str, routine: Duration, after: Duration) -> (crate::plat::tmp::TempDir, PathBuf, Arc<Accounts>, Arc<MemTokens>, String) {
        let (h, sd) = dirs(&format!("{tag}-{kind}")); let a = mgr(&h, &sd); let mem = Arc::new(MemTokens::default()); a.set_tokens(mem.clone());
        *a.check_limits.lock().unwrap() = (routine, after);
        let id = if kind != "sync" { add(&a, kind, "Work").await } else { a.request(&json!({"op":"add","provider":"claude","kind":"sync","label":"Work"})).await["made"].as_str().unwrap().to_string() };
        (h, sd, a, mem, id)
    }
    /// The person's part of a sign-in, done: the attempt.
    async fn signed(a: &Arc<Accounts>, id: &str, kind: &str) -> String {
        assert_eq!(a.request(&json!({"op":"login","profile":id})).await["error"], "", "{kind}");
        let at = attempt_of(&until(a, |s| attempt_of(s, id)["state"] == "waiting").await, id); let aid = at["id"].as_str().unwrap().to_string();
        assert_eq!(at["checking"], false, "{kind}: the person is asked for something now");
        if kind != "codex" { assert_eq!(a.request(&json!({"op":"respond","profile":id,"attempt":aid,"code":"CODE#STATE123"})).await["error"], "", "{kind}"); }
        aid
    }
    /// The pid of the check that `hold` holds now.
    async fn held(sd: &Path) -> u32 { let f = sd.join("held.pid"); soon(|| f.exists()).await; let pid = std::fs::read_to_string(&f).expect("a check was started").trim().parse().unwrap(); let _ = std::fs::remove_file(&f); pid }
    #[tokio::test(flavor = "multi_thread")] async fn a_check_later_than_a_routine_one_may_be_still_connects_a_sign_in() {
        for kind in SIGNED_IN {
            let routine = Duration::from_millis(1000); let (h, sd, a, mem, id) = slow("late", kind, routine, PATIENCE).await;
            std::fs::write(sd.join("hold"), "").unwrap();
            let aid = signed(&a, &id, kind).await; held(&sd).await;
            // what each page shows meanwhile: nothing to do, and it goes on; a window from before this keeps its link
            let s = a.snapshot(); let at = attempt_of(&s, &id); assert_eq!((&at["state"], &at["checking"]), (&json!("waiting"), &json!(true)), "{kind}: {at}"); assert_ne!(at["url"], "", "{kind}");
            let v = super::super::accounts_phone::signin(&at, if kind == "codex" { "codex" } else { "claude" });
            assert_eq!((&v["url"], &v["code"], &v["paste"], &v["busy"], &v["done"]), (&json!(""), &json!(""), &json!(false), &json!(true), &json!(false)), "{kind}: {v}");
            assert!(v["text"].as_str().unwrap().starts_with("The sign-in went through."), "{kind}: {v}");
            tokio::time::sleep(routine * 2).await; assert_eq!(attempt_of(&a.snapshot(), &id)["checking"], true, "{kind}: longer than a routine check, and still waited for");
            std::fs::remove_file(sd.join("hold")).unwrap();
            let s = until(&a, |s| !matches!(attempt_of(s, &id)["state"].as_str(), Some("starting" | "waiting"))).await; let at = attempt_of(&s, &id);
            assert_eq!((&at["state"], &at["checking"], &prof(&s, &id)["state"]), (&json!("done"), &json!(false), &json!("connected")), "{kind}: {s}");
            match kind { "sync" => assert!(mem.get(&id).is_some(), "the token is kept"), k => assert!(h.join("providers/accounts-v1").join(&id).join(&aid).join(if k == "codex" { "auth.json" } else { "login.json" }).exists(), "{kind}: the login is kept") }
            // a routine check of the same account keeps its own limit
            std::fs::write(sd.join("hold"), "").unwrap();
            let p = a.profile(&id).unwrap(); assert_eq!(a.verify_how(&p, false, true).await.unwrap_err().how, How::Limit(routine), "{kind}");
            let _ = std::fs::remove_dir_all(&h);
        }
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_check_that_never_answers_ends_the_sign_in_at_its_limit() {
        for kind in SIGNED_IN {
            let (h, sd, a, mem, id) = slow("never", kind, PATIENCE, Duration::from_millis(1500)).await;
            std::fs::write(sd.join("hold"), "").unwrap();
            let aid = signed(&a, &id, kind).await; let pid = held(&sd).await;
            let s = until(&a, |s| attempt_of(s, &id)["state"] == "failed").await;
            assert_eq!(attempt_of(&s, &id)["message"], failure_text("verification"), "{kind}"); assert_ne!(prof(&s, &id)["state"], "connected", "{kind}");
            let store = h.join("providers/accounts-v1").join(&id).join(&aid);
            soon(|| !store.exists() && exited(pid) && a.inner.lock().unwrap().caught.is_empty()).await;
            assert!(!store.exists() && exited(pid) && a.inner.lock().unwrap().caught.is_empty() && mem.get(&id).is_none(), "{kind}: nothing is left behind");
            let _ = std::fs::remove_dir_all(&h);
        }
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_cancel_while_the_login_is_checked_ends_the_check_and_leaves_nothing_behind() {
        for kind in SIGNED_IN {
            // the limit is far past what this test waits: only the cancel can end the check
            let (h, sd, a, mem, id) = slow("stop", kind, PATIENCE, PATIENCE * 10).await;
            std::fs::write(sd.join("hold"), "").unwrap();
            let aid = signed(&a, &id, kind).await; let pid = held(&sd).await; let store = h.join("providers/accounts-v1").join(&id).join(&aid);
            assert!(!exited(pid) && (kind == "sync" || store.exists()), "{kind}");
            let s = a.request(&json!({"op":"cancel","profile":id,"attempt":aid})).await; assert_eq!((&s["error"], &attempt_of(&s, &id)["state"]), (&json!(""), &json!("cancelled")), "{kind}: at once for the person");
            let end = std::time::Instant::now() + PATIENCE;
            loop {
                // read the store first: it goes only after the check's exit
                let gone = if kind == "sync" { a.inner.lock().unwrap().caught.is_empty() } else { !store.exists() };
                if gone { assert!(exited(pid), "{kind}: the login went while its check ran"); break }
                assert!(std::time::Instant::now() < end, "{kind}: the check goes on after the cancel"); tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(mem.get(&id).is_none(), "{kind}: no token is kept"); assert_ne!(prof(&a.snapshot(), &id)["state"], "connected", "{kind}");
            // and the next sign-in is a new one
            std::fs::remove_file(sd.join("hold")).unwrap(); signed(&a, &id, kind).await;
            until(&a, |s| prof(s, &id)["state"] == "connected").await;
            let _ = std::fs::remove_dir_all(&h);
        }
    }
    /// Everything of an account a check may change, without when it was made and what is said beside it.
    fn kept_of(a: &Arc<Accounts>, id: &str) -> Value { let mut p = prof(&a.snapshot(), id).clone(); for k in ["message", "checkedAt"] { p.as_object_mut().unwrap().remove(k); } p }
    async fn connected(a: &Arc<Accounts>, id: &str, kind: &str) { signed(a, id, kind).await; until(a, |s| prof(s, id)["state"] == "connected").await; }
    #[tokio::test(flavor = "multi_thread")] async fn a_check_without_an_answer_leaves_a_good_account_as_it_is() {
        for kind in SIGNED_IN {
            let (h, sd, a, _mem, id) = slow("mute", kind, PATIENCE, PATIENCE).await; connected(&a, &id, kind).await;
            let before = kept_of(&a, &id); assert!(!before["identity"].as_object().unwrap().is_empty() && !before["catalog"].as_array().unwrap().is_empty() && before["allowance"].is_object(), "{kind}: {before}");
            let status = || async { a.request(&json!({"op":"status","profile":id,"asked":true})).await };
            // too late
            a.check_limits.lock().unwrap().0 = Duration::from_millis(1000); std::fs::write(sd.join("hold"), "").unwrap(); let s = status().await; std::fs::remove_file(sd.join("hold")).unwrap(); a.check_limits.lock().unwrap().0 = PATIENCE;
            assert_eq!((kept_of(&a, &id), prof(&s, &id)["message"].as_str().unwrap()), (before.clone(), NO_ANSWER), "{kind}: late");
            // the next one that answers says nothing more
            let s = status().await; assert_eq!((&prof(&s, &id)["state"], &prof(&s, &id)["epoch"], &prof(&s, &id)["message"]), (&json!("connected"), &before["epoch"], &json!("")), "{kind}");
            // ended, or answered something that is no answer, or did not start at all
            #[cfg(unix)] {
                let before = kept_of(&a, &id); let cli = sd.join(if kind == "codex" { "codex" } else { "claude" }); let good = std::fs::read(&cli).unwrap();
                for (what, body, mode) in [("ended", "exit 7", 0o755), ("not readable", "echo what; read x", 0o755), ("another shape", "echo '{}'; exit 1", 0o755), ("not started", "true", 0o600)] {
                    let _ = std::fs::remove_file(&cli); crate::plat::tmp::exe(&cli, format!("#!/bin/sh\n{body}\n")); std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(mode)).unwrap();
                    let s = status().await; assert_eq!((kept_of(&a, &id), prof(&s, &id)["message"].as_str().unwrap()), (before.clone(), NO_ANSWER), "{kind}: {what}");
                }
                let _ = std::fs::remove_file(&cli); crate::plat::tmp::exe(&cli, good);
                let s = status().await; assert_eq!((&prof(&s, &id)["state"], &prof(&s, &id)["message"]), (&json!("connected"), &json!("")), "{kind}");
            }
            let _ = std::fs::remove_dir_all(&h);
        }
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_check_that_answers_still_changes_the_account() {
        for kind in ["claude", "codex"] {
            let (h, _sd, a, _mem, id) = slow("said", kind, PATIENCE, PATIENCE).await; connected(&a, &id, kind).await;
            let p = a.profile(&id).unwrap(); let login = a.directory(&p).unwrap().join(if kind == "codex" { "auth.json" } else { "login.json" });
            let mut j: Value = serde_json::from_slice(&std::fs::read(&login).unwrap()).unwrap();
            j["email"] = json!("other@example.com");
            if kind == "claude" {
                // The provider can change the address without changing either ID.
                std::fs::write(&login, j.to_string()).unwrap();
                let s = a.request(&json!({"op":"status","profile":id,"asked":true})).await;
                let q = prof(&s, &id);
                assert_eq!(q["identity"]["email"], "other@example.com");
                assert_eq!(q["epoch"], p.epoch);
                j["accountUuid"] = json!("another-user");
            }
            std::fs::write(&login, j.to_string()).unwrap();
            let s = a.request(&json!({"op":"status","profile":id,"asked":true})).await; let q = prof(&s, &id);
            assert_eq!((&q["state"], &q["identity"]["email"], &q["epoch"]), (&json!("connected"), &json!("other@example.com"), &json!(p.epoch + 1)), "{kind}: another identity");
            if kind == "claude" {
                assert_eq!(a.launch_plan(&id, &p.epoch.to_string(), kind).await.unwrap_err(), IDENTITY_CHANGED);
            }
            // and now nobody is
            std::fs::remove_file(&login).unwrap();
            let s = a.request(&json!({"op":"status","profile":id,"asked":true})).await; let q = prof(&s, &id);
            assert_eq!((&q["state"], &q["identity"], &q["message"]), (&json!("disconnected"), &json!({}), &json!("Account status could not be verified.")), "{kind}: signed out");
            let _ = std::fs::remove_dir_all(&h);
        }
    }
    #[tokio::test(flavor = "multi_thread")] async fn an_account_whose_first_check_after_a_restart_gets_no_answer_is_asked_again_and_not_at_once() {
        let (h, sd, a, _mem, id) = slow("first", "claude", PATIENCE, PATIENCE).await; connected(&a, &id, "claude").await; let epoch = a.profile(&id).unwrap().epoch; drop(a);
        let b = mgr(&h, &sd); b.check_limits.lock().unwrap().0 = Duration::from_millis(1000); std::fs::write(sd.join("hold"), "").unwrap();
        assert_eq!(b.spawn_reverify_unchecked(), 1); let s = until(&b, |s| prof(s, &id)["message"] == NO_ANSWER).await; assert_eq!(prof(&s, &id)["state"], "unchecked");
        soon(|| b.inner.lock().unwrap().reverify.is_empty()).await;
        assert_eq!(b.spawn_reverify_unchecked(), 0, "a page read every 2 s does not start one check after another");
        std::fs::remove_file(sd.join("hold")).unwrap(); b.check_limits.lock().unwrap().0 = PATIENCE;
        b.inner.lock().unwrap().refresh_at.insert(format!("noanswer:{id}"), now_s() - ASK_AGAIN_S); assert_eq!(b.spawn_reverify_unchecked(), 1);
        let s = until(&b, |s| prof(s, &id)["state"] == "connected").await; assert_eq!((&prof(&s, &id)["epoch"], &prof(&s, &id)["message"]), (&json!(epoch), &json!("")), "the same login, no sign-in needed");
        let _ = std::fs::remove_dir_all(&h);
    }
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn the_log_says_how_a_check_failed_and_nothing_of_the_login() {
        let h = crate::plat::tmp::dir("acc-how"); let at = h.join("cli-of-kim"); let to = at.clone();
        let a = Accounts::open(&h, Arc::new(move |_: &str| if to.exists() { Ok(to.clone()) } else { Err(format!("{} is not installed", to.display())) }));
        let says = |body: &str| { let _ = std::fs::remove_file(&at); crate::plat::tmp::exe(&at, format!("#!/bin/sh\n{body}\n")) };
        let ask = || async { a.cli_how(Duration::from_secs(60), None, "claude", &["auth", "status"]).await };
        let mut lines = vec![]; let mut want = |how: How, words: &str| { let l = check_line("claude", Duration::from_millis(1234), &how); assert_eq!(l, format!("accounts: the check right after a claude sign-in failed after 1234 ms: {words}")); lines.push(l) };
        want(ask().await.unwrap_err(), "the CLI was not found");
        says("echo kim@example.com sk-ant-oat01-x"); want(ask().await.unwrap_err(), "its answer was not readable");
        says("echo kim@example.com; exit 7"); want(ask().await.unwrap_err(), "the CLI ended with code 7");
        says("true"); std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600)).unwrap();
        let how = ask().await.unwrap_err(); assert!(matches!(how, How::NotStarted(_)), "{how}"); want(how, "the CLI did not start: Permission denied (os error 13)");
        want(How::not_started(&std::io::Error::new(std::io::ErrorKind::Other, "cli-of-kim is refused")), "the CLI did not start: other error");
        says("exec sleep 600"); want(a.cli_how(Duration::from_millis(500), None, "claude", &["auth", "status"]).await.unwrap_err(), "no answer within the limit of 0.5 s");
        want(How::Limit(SIGNED_IN_LIMIT), "no answer within the limit of 60 s");
        for l in &lines { assert!(!["kim", "sk-ant", "/"].iter().any(|w| l.contains(w)), "{l}") }
        let _ = std::fs::remove_dir_all(&h);
    }
    fn launch_gate(a: &Arc<Accounts>, id: &str) -> Arc<tokio::sync::Mutex<()>> { a.inner.lock().unwrap().launch_locks.entry(id.to_string()).or_default().clone() }
    fn queued(a: &Arc<Accounts>, id: &str) -> usize { a.inner.lock().unwrap().launching.get(id).copied().unwrap_or(0) }
    #[tokio::test(flavor = "multi_thread")] async fn launches_on_one_profile_queue_and_every_other_request_waits_for_them() {
        let (h, sd) = dirs("lq"); let a = mgr(&h, &sd); let id = add(&a, "claude", "Work").await; connect(&a, &id).await;
        let gate = launch_gate(&a, &id); let hold = gate.lock().await; // a launch is running
        let (a1, i1) = (a.clone(), id.clone()); let one = tokio::spawn(async move { a1.launch_plan(&i1, "2", "claude").await });
        let (a2, i2) = (a.clone(), id.clone()); let two = tokio::spawn(async move { a2.launch_plan(&i2, "2", "claude").await });
        soon(|| queued(&a, &id) == 2).await;
        assert_eq!(queued(&a, &id), 2, "both are queued behind the one running");
        for op in ["status", "login", "disconnect", "remove"] { assert_eq!(a.request(&json!({"op":op,"profile":id})).await["error"], STARTING, "{op} is refused while launches are queued, and says why"); }
        assert_eq!(prof(&a.snapshot(), &id)["state"], "connected", "and none of them changed it");
        drop(hold);
        assert!(one.await.unwrap().is_ok() && two.await.unwrap().is_ok(), "they run one after the other");
        assert_eq!(queued(&a, &id), 0); assert_eq!(a.request(&json!({"op":"status","profile":id})).await["error"], "", "the profile is free again");
        let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_launch_during_a_routine_check_waits_for_it_and_starts_but_not_during_a_sign_in() {
        let (h, sd) = dirs("lw"); let a = mgr(&h, &sd); let id = add(&a, "claude", "Work").await; connect(&a, &id).await;
        for job in ["refresh", "status"] {
            a.begin(&id, job, false).unwrap(); // the 5-minute recheck (or the picker's status) is running on the profile
            let (a1, i1) = (a.clone(), id.clone()); let t0 = std::time::Instant::now(); let launch = tokio::spawn(async move { a1.launch_plan(&i1, "2", "claude").await });
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert!(!launch.is_finished(), "{job}: the launch waits for the check, it is not refused");
            a.end(&id, job);
            let r = launch.await.unwrap(); assert!(r.is_ok(), "{job}: then it starts: {:?}", r.err()); assert!(t0.elapsed() >= Duration::from_millis(500));
            assert_eq!(queued(&a, &id), 0, "{job}: and leaves no queued launch");
        }
        // a check that found the account gone: the waiting launch is refused on the profile as the check left it, never run on another login
        a.begin(&id, "status", false).unwrap();
        let (a1, i1) = (a.clone(), id.clone()); let launch = tokio::spawn(async move { a1.launch_plan(&i1, "2", "claude").await });
        tokio::time::sleep(Duration::from_millis(300)).await; a.update(&id, |p| p.state = "disconnected".into()).unwrap(); a.end(&id, "status");
        assert!(launch.await.unwrap().unwrap_err().contains("Reconnect"), "refused once the check says it is disconnected");
        a.update(&id, |p| p.state = "connected".into()).unwrap();
        // a sign-in in progress waits on the person: refused at once
        a.begin(&id, "attempt:x", false).unwrap(); let t0 = std::time::Instant::now();
        assert!(a.launch_plan(&id, "2", "claude").await.is_err()); assert!(t0.elapsed() < Duration::from_secs(1), "not held for the sign-in");
        a.end(&id, "attempt:x"); let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_failed_save_leaves_the_profile_as_it_was_and_says_so() {
        let (h, sd) = dirs("sv"); let a = mgr(&h, &sd); let id = add(&a, "claude", "Work").await;
        let reg = h.join("providers/accounts-v1/profiles.json"); std::fs::remove_file(&reg).unwrap(); std::fs::create_dir_all(reg.join("x")).unwrap(); // the rename onto it cannot succeed
        let rev = a.snapshot()["revision"].clone();
        assert_eq!(a.request(&json!({"op":"rename","profile":id,"label":"New"})).await["error"], GENERIC);
        let s = a.snapshot(); assert_eq!((prof(&s, &id)["label"].clone(), s["revision"].clone()), (json!("Work"), rev), "label and revision are as they were");
        assert_eq!(a.request(&json!({"op":"remove","profile":id})).await["error"], GENERIC); assert!(a.snapshot()["profiles"].as_array().unwrap().iter().any(|p| p["id"] == id.as_str()), "a profile whose removal was not saved stays");
        assert!(h.join("providers/accounts-v1").join(&id).exists(), "and so does its directory");
        let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_removal_cut_short_leaves_an_account_that_is_signed_out_and_can_be_removed() {
        let (h, sd) = dirs("rmcut"); let a = mgr(&h, &sd); let id = add(&a, "claude", "cut here").await; let dir = h.join("providers/accounts-v1").join(&id); assert!(dir.exists());
        a.update(&id, |p| p.state = "connected".into()).unwrap(); a.request(&json!({"op":"remove","profile":id})).await;
        assert!(!dir.exists(), "its sign-in is gone"); assert_eq!(prof(&a.snapshot(), &id)["state"], "disconnected", "and it says so");
        // the next start finds nobody signed in when it checks, and the same press ends it
        let a = mgr(&h, &sd); assert_eq!(a.spawn_reverify_unchecked(), 1); until(&a, |s| prof(s, &id)["state"] == "disconnected").await; a.request(&json!({"op":"rename","profile":id,"label":"Work"})).await;
        assert_eq!(a.request(&json!({"op":"remove","profile":id})).await["profiles"], json!([])); assert!(!dir.exists()); let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_candidate_store_survives_a_cancel_until_the_child_has_exited() {
        let (h, sd) = dirs("cs"); let a = mgr(&h, &sd); let id = add(&a, "claude", "Work").await;
        a.request(&json!({"op":"login","profile":id})).await; let s = until(&a, |s| s["attempts"][0]["state"] == "waiting").await; let aid = s["attempts"][0]["id"].as_str().unwrap().to_string();
        let store = h.join("providers/accounts-v1").join(&id).join(&aid); assert!(store.exists(), "the candidate store exists while the CLI runs");
        a.cancel(&aid, "cancelled", ""); // the attempt is over for the person; the child is only now told to go (the command channel closes)
        // the invariant, whatever the timing: the store is never gone while its child still runs (read the store first: it is removed only after the exit)
        let pidf = PathBuf::from(format!("{}.pid", store.display())); soon(|| pidf.exists()).await;
        let pid: u32 = std::fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
        let end = std::time::Instant::now() + PATIENCE;
        loop {
            let gone = !store.exists();
            if gone { assert!(!crate::agents::proc::alive(pid), "the store went while its child ran"); break }
            assert!(std::time::Instant::now() < end, "the store was never removed"); tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!store.exists(), "removed once the child is gone");
        let _ = std::fs::remove_dir_all(&h);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_codex_device_sign_in_connects_and_disconnects() {
        let (h, sd) = dirs("cx"); let a = mgr(&h, &sd); let id = add(&a, "codex", "Team").await;
        assert_eq!(a.request(&json!({"op":"login","profile":id,"mode":"device"})).await["error"], "");
        let s = until(&a, |s| s["attempts"][0]["state"] == "waiting").await; assert_eq!((s["attempts"][0]["url"].clone(), s["attempts"][0]["userCode"].clone()), (json!("https://auth.openai.com/codex/device"), json!("ABCD-1234")));
        let s = until(&a, |s| s["attempts"][0]["state"] == "done").await; let p = prof(&s, &id);
        assert_eq!((p["state"].clone(), p["epoch"].clone(), p["identity"]["email"].clone(), p["identity"]["auth"].clone()), (json!("connected"), json!(2), json!("c@example.com"), json!("chatgpt")), "{p}");
        assert_eq!((p["catalog"][0]["id"].clone(), p["allowance"]["windows"][0]["name"].clone()), (json!("gpt-x"), json!("codex/primary")));
        let plan = a.launch_plan(&id, "2", "codex").await.unwrap(); assert!(plan.env.iter().any(|(k, _)| k == "CODEX_HOME")); assert!(plan.args.iter().any(|x| x.contains("cli_auth_credentials_store")));
        let s = a.request(&json!({"op":"disconnect","profile":id})).await; assert_eq!((prof(&s, &id)["state"].clone(), prof(&s, &id)["epoch"].clone()), (json!("disconnected"), json!(3)));
        assert_eq!(a.request(&json!({"op":"bogus","profile":id})).await["error"], GENERIC);
        let _ = std::fs::remove_dir_all(&h);
    }
    /// #1108: a CLI that answered and closed its output but never exits (or whose exit the hub misses) held `cli`, and so the account's job, for ever.
    #[tokio::test(flavor = "multi_thread")] async fn a_cli_that_answers_but_never_exits_is_killed_at_the_limit() {
        let (h, _sd) = dirs("hang"); let (prog, pidf) = (h.join("hang.sh"), h.join("hang.pid"));
        crate::plat::tmp::exe(&prog, format!("#!/bin/sh\np=; {{ read -r p < /proc/$$/winpid; }} 2>/dev/null || true\n[ -n \"$p\" ] || p=$$\necho \"$p\" > '{}'\necho '{{\"loggedIn\":true}}'\nexec >&-\nexec sleep 30\n", pidf.display()));
        let p2 = prog.clone(); let a = Accounts::open(&h, Arc::new(move |_: &str| Ok(p2.clone())));
        let t0 = std::time::Instant::now();
        assert!(a.cli_within(Duration::from_millis(800), None, "claude", &["auth", "status"]).await.is_err(), "no exit within the limit is an error");
        assert!(t0.elapsed() < Duration::from_secs(5), "ended at the limit, not when the child chose to: {:?}", t0.elapsed());
        let pid: u32 = std::fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
        let gone = std::time::Instant::now() + Duration::from_secs(10);
        while crate::plat::proc::alive(pid) && std::time::Instant::now() < gone { tokio::time::sleep(Duration::from_millis(50)).await }
        assert!(!crate::plat::proc::alive(pid), "the child was killed (and reaped)");
        // one that exits in time still answers
        crate::plat::tmp::exe(&prog, "#!/bin/sh\necho '{\"loggedIn\":true}'\n");
        let (code, data) = a.cli_within(Duration::from_secs(10), None, "claude", &["auth", "status"]).await.unwrap(); assert_eq!((code, data["loggedIn"].clone()), (0, json!(true)));
        let _ = std::fs::remove_dir_all(&h);
    }
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn claude_read_waits_for_graceful_exit_and_kills_only_after_grace() {
        let _l = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let (h, sd) = dirs("cl-grace");
        let marker = h.join("grace.done");
        let timeout_marker = h.join("timeout-grace.done");
        let pidf = h.join("hang.pid");
        let script = format!(
            "#!/usr/bin/env python3\nimport sys, os, json, time\nmode = os.environ.get('STANDIN_MODE', '')\nif mode == 'timeout_then_finish':\n    for _ in sys.stdin:\n        pass\n    time.sleep(0.15)\n    open({:?}, 'w').write('ok')\n    sys.exit(0)\nfor l in sys.stdin:\n    r = json.loads(l)\n    print(json.dumps({{'type':'control_response','response':{{'request_id':r.get('request_id'),'subtype':'success','response':{{'models':[{{'value':'opus'}}]}}}}}}), flush=True)\n    if mode == 'hang':\n        open({:?}, 'w').write(str(os.getpid()))\n        time.sleep(30)\n        sys.exit(0)\n# stdin closed: simulate post-initialize async work before exiting cleanly\ntime.sleep(0.25)\nprint('trailing output', flush=True)\nopen({:?}, 'w').write('ok')\n",
            timeout_marker.to_string_lossy().as_ref(),
            pidf.to_string_lossy().as_ref(),
            marker.to_string_lossy().as_ref(),
        );
        crate::plat::tmp::exe(&sd.join("claude"), script);
        let a = mgr(&h, &sd);
        std::env::remove_var("STANDIN_MODE");
        let res = a.claude_read_with(None, "models", Duration::from_secs(10), Duration::from_secs(5)).await.unwrap();
        assert_eq!(res["models"][0]["value"], "opus");
        assert!(marker.exists(), "claude_read should let child finish clean exit after stdin closes");

        std::env::set_var("STANDIN_MODE", "hang");
        let t0 = std::time::Instant::now();
        let res = a.claude_read_with(None, "models", Duration::from_secs(10), Duration::from_millis(300)).await.unwrap();
        assert_eq!(res["models"][0]["value"], "opus");
        assert!(t0.elapsed() < Duration::from_secs(5), "hung child killed after grace: {:?}", t0.elapsed());
        let pid: u32 = std::fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
        let gone = std::time::Instant::now() + Duration::from_secs(5);
        while crate::plat::proc::alive(pid) && std::time::Instant::now() < gone { tokio::time::sleep(Duration::from_millis(20)).await }
        assert!(!crate::plat::proc::alive(pid), "hung child was killed and reaped");

        std::env::set_var("STANDIN_MODE", "timeout_then_finish");
        let err = a.claude_read_with(None, "models", Duration::from_millis(200), Duration::from_secs(5)).await.unwrap_err();
        assert!(err.contains("did not answer"), "{err}");
        assert!(timeout_marker.exists(), "read timeout still closes stdin and grants exit_grace");

        std::env::remove_var("STANDIN_MODE");
        let _ = std::fs::remove_dir_all(&h);
    }
    #[test] fn codex_default_login_classifies_chatgpt_api_key_custom_provider_and_signed_out() {
        let gpt = codex_default_login(Ok(json!({"account":{"type":"chatgpt","email":"person@example.com","planType":"plus"},"workspaceRouting":{"chatgptAccountId":"acc1"},"requiresOpenaiAuth":true})));
        assert_eq!((gpt["state"].as_str(), gpt["email"].as_str()), (Some("known"), Some("person@example.com")));
        let key = codex_default_login(Ok(json!({"account":{"type":"apiKey"},"requiresOpenaiAuth":true})));
        assert_eq!(key["state"], "unknown");
        let custom = codex_default_login(Ok(json!({"account":null,"requiresOpenaiAuth":false})));
        assert_eq!(custom["state"], "unknown", "custom provider needing no OpenAI auth is not signed-out: {custom}");
        let out = codex_default_login(Ok(json!({"account":null,"requiresOpenaiAuth":true})));
        assert_eq!(out["state"], "signed-out");
        let out_legacy = codex_default_login(Ok(json!({"account":null})));
        assert_eq!(out_legacy["state"], "signed-out");
        assert_eq!(codex_default_login(Err(()))["state"], "unknown");
    }

    #[test] fn transient_default_probe_errors_keep_known_login_and_mark_allowance_stale() {
        let mut logins: HashMap<String, Value> = HashMap::new();
        let mut ident = "id-hash".to_string();
        let mut claude_al = Some(json!({"provider":"claude","state":"ok","at":100,"windows":[{"scope":"seven_day","used_pct":42.0}]}));
        let mut rev = 1u64;
        logins.insert("claude".into(), json!({"state":"known","email":"user@example.com","plan":"max"}));

        // Transient CLI timeout must keep known login + identity + cached windows, marking allowance stale.
        apply_claude_default_fallback(&Err(()), 200, &mut logins, &mut ident, &mut claude_al, &mut rev);
        assert_eq!(logins["claude"]["state"], "known");
        assert_eq!(logins["claude"]["email"], "user@example.com");
        assert_eq!(ident, "id-hash");
        assert_eq!(claude_al.as_ref().unwrap()["state"], "stale");
        assert_eq!(claude_al.as_ref().unwrap()["at"], 100, "stale allowance must not advance timestamp over newer measured data");
        assert_eq!(claude_al.as_ref().unwrap()["windows"][0]["used_pct"], 42.0);
        assert_eq!(rev, 2);

        // Confirmed sign-out must still clear identity and allowance.
        apply_claude_default_fallback(&Ok((0, json!({"loggedIn":false}))), 300, &mut logins, &mut ident, &mut claude_al, &mut rev);
        assert_eq!(logins["claude"]["state"], "signed-out");
        assert!(ident.is_empty());
        assert_eq!(claude_al.as_ref().unwrap()["state"], "unavailable");
        assert_eq!(claude_al.as_ref().unwrap()["windows"], json!([]));

        // Same preservation for Codex on transient RPC failure vs explicit sign-out.
        let mut codex_al = Some(json!({"provider":"codex","state":"ok","at":100,"windows":[{"scope":"seven_day","used_pct":21.0}]}));
        logins.insert("codex".into(), json!({"state":"known","email":"user@example.com","plan":"plus"}));
        let prev_rev = rev;
        apply_codex_default_read(Err(()), None, 250, &mut logins, &mut codex_al, &mut rev);
        assert_eq!(logins["codex"]["state"], "known");
        assert_eq!(codex_al.as_ref().unwrap()["state"], "stale");
        assert_eq!(codex_al.as_ref().unwrap()["windows"][0]["used_pct"], 21.0);
        assert_eq!(rev, prev_rev + 1);

        apply_codex_default_read(Ok(json!({"account":null,"requiresOpenaiAuth":true})), None, 350, &mut logins, &mut codex_al, &mut rev);
        assert_eq!(logins["codex"]["state"], "signed-out");
        assert!(codex_al.is_none());
    }

    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn status_bg_returns_immediately_and_deduplicates_single_flight() {
        let (h, sd) = dirs("bg-status");
        let calls = h.join("calls.log");
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"auth\" ]; then\n  echo 1 >> '{}'\n  sleep 0.15\n  printf '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\",\"configDirectory\":\"%s\",\"email\":\"bg@example.com\",\"subscriptionType\":\"max\"}}\\n' \"$CLAUDE_CONFIG_DIR\"\nfi\n",
            calls.display()
        );
        let prog = sd.join("claude");
        crate::plat::tmp::exe(&prog, script);
        let p2 = prog.clone();
        let a = Arc::new(Accounts::open(&h, Arc::new(move |_: &str| Ok(p2.clone()))));
        let id = add(&a, "claude", "Work").await;
        let rev_notify = a.rev_notify();
        let t0 = std::time::Instant::now();
        let s1 = a.request(&json!({"op":"status","profile":id,"bg":true})).await;
        let s2 = a.request(&json!({"op":"status","profile":id,"bg":true})).await;
        assert_eq!(s1["error"], "");
        assert_eq!(s2["error"], "");
        assert!(t0.elapsed() < Duration::from_millis(80), "bg status must return immediately without awaiting CLI: {:?}", t0.elapsed());
        assert!(!a.spawn_status_bg(&id, false), "single-flight must deduplicate while in-flight");
        // Wait for the background check to finish and notify.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while prof(&a.snapshot(), &id)["state"] != "connected" && std::time::Instant::now() < deadline {
            let _ = tokio::time::timeout(Duration::from_millis(100), rev_notify.notified()).await;
        }
        assert_eq!(prof(&a.snapshot(), &id)["state"], "connected");
        let n_calls = std::fs::read_to_string(&calls).unwrap_or_default().lines().count();
        assert_eq!(n_calls, 1, "single-flight must spawn CLI once despite 3 concurrent bg requests");
        let _ = std::fs::remove_dir_all(&h);
    }

    /// A `claude` that says who is signed in at once, or, for an account with a file `slow` in its folder, only when `<h>/go` is there.
    #[cfg(unix)] fn slow_claude(h: &Path) -> Arc<Accounts> {
        let prog = h.join("bin").join("claude");
        crate::plat::tmp::exe(&prog, format!("#!/bin/sh\n[ \"$1\" = auth ] || exit 1\nn=0; while [ -e \"$CLAUDE_CONFIG_DIR/slow\" ] && [ ! -e '{}' ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); done\nprintf '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\",\"configDirectory\":\"%s\",\"email\":\"a@example.com\",\"orgId\":\"o\"}}\\n' \"$CLAUDE_CONFIG_DIR\"\n", h.join("go").display()));
        let a = Arc::new(Accounts::open(h, Arc::new(move |p: &str| if p == "claude" { Ok(prog.clone()) } else { Err("not here".into()) })));
        a.check_limits.lock().unwrap().0 = PATIENCE; a
    }
    #[test] fn a_small_computer_looks_at_two_accounts_at_once() {
        for (mb, n) in [(None, 2), (Some(2_048), 2), (Some(6_143), 2), (Some(6_144), 4), (Some(32_000), 4)] { assert_eq!(at_once(mb), n, "{mb:?}") }
    }
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn an_account_that_does_not_answer_holds_no_other_accounts_check_up() {
        let (h, _) = dirs("side-by-side"); let a = slow_claude(&h); let mut ids = vec![];
        for i in 0..6 { ids.push(a.plant("claude", &format!("A{i}"), "a@example.com", Value::Null).await.0) }
        a.mutate_save(|g| for p in &mut g.profiles { p.checked_at = 0 }).unwrap();
        std::fs::write(a.directory(&a.profile(&ids[0]).unwrap()).unwrap().join("slow"), "").unwrap();
        let a2 = a.clone(); let round = tokio::spawn(async move { a2.refresh().await });
        let looked = |i: usize| prof(&a.snapshot(), &ids[i])["checkedAt"].as_u64().unwrap() > 0;
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while !(1..6).all(looked) && std::time::Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await }
        assert_eq!((0..6).map(looked).collect::<Vec<_>>(), [false, true, true, true, true, true], "the first has not answered yet");
        std::fs::write(h.join("go"), "").unwrap(); round.await.unwrap(); assert!(looked(0));
        let again = Accounts::open(&h, Arc::new(|_: &str| Err("not here".into()))); assert_eq!(again.inner.lock().unwrap().profiles.iter().filter(|p| !p.fingerprint.is_empty()).count(), 6, "the list on the disk has what every check found");
    }

    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn a_clock_set_back_does_not_stop_the_five_minute_checks() {
        let (h, _) = dirs("clock-back"); let a = slow_claude(&h); let (id, _) = a.plant("claude", "Work", "a@example.com", Value::Null).await;
        let ahead = now_s() + 86_400; // the last look, by the clock as it stood a day ahead
        { let mut g = a.inner.lock().unwrap(); for k in [id.clone(), format!("usage:{id}"), "default-claude".into()] { g.refresh_at.insert(k, ahead); }
          let p = g.profiles.iter_mut().find(|p| p.id == id).unwrap(); p.checked_at = 0; p.allowance = Some(json!({"provider":"claude","state":"ok","at":ahead,"windows":[]})); }
        a.refresh().await; assert!(prof(&a.snapshot(), &id)["checkedAt"].as_u64().unwrap() > 0, "looked at by the clock as it is now");
        let looks = || { let g = a.inner.lock().unwrap(); [id.clone(), format!("usage:{id}"), "default-claude".into()].map(|k: String| g.refresh_at[&k]) };
        let first = looks(); assert!(first.iter().all(|t| *t < ahead), "{first:?}");
        tokio::time::sleep(Duration::from_millis(1100)).await; a.refresh().await; assert_eq!(looks(), first, "and not again before five minutes are over");
    }

    #[tokio::test(flavor = "multi_thread")] async fn an_account_too_many_is_told_why_it_is_not_added() {
        let (h, sd) = dirs("full"); let a = mgr(&h, &sd);
        for i in 0..12 { add(&a, if i % 2 == 0 { "claude" } else { "codex" }, &format!("A{i}")).await; }
        for r in [json!({"op":"add","provider":"codex","label":"X"}), json!({"op":"add","provider":"claude","kind":"gateway","baseUrl":"https://x.example","key":"sk-0123456789"})] {
            let s = a.request(&r).await; assert_eq!((s["error"].as_str().unwrap(), a.ids().len()), (FULL, 12));
        }
        let first = a.ids()[0].clone(); a.request(&json!({"op":"remove","profile":first})).await; add(&a, "claude", "X").await;
    }

    #[test] fn managed_account_stores_keep_at_least_one_year_of_history() {
        let (h, sd) = dirs("store-retention");
        let a = mgr(&h, &sd);
        let claude = Profile { id: new_id(), provider: "claude".into(), label: "C".into(), epoch: 1, store: new_id(), state: "connected".into(), ..Profile::default() };
        let cdir = a.directory(&claude).unwrap();
        std::fs::write(cdir.join("settings.json"), r#"{"theme":"dark","cleanupPeriodDays":30}"#).unwrap();
        let _ = a.environment(Some(&claude)).unwrap();
        let got: Value = serde_json::from_str(&std::fs::read_to_string(cdir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(got["theme"], "dark");
        assert_eq!(got["cleanupPeriodDays"], MIN_HISTORY_RETENTION_DAYS);

        // Higher user-chosen retention is never lowered.
        std::fs::write(cdir.join("settings.json"), r#"{"cleanupPeriodDays":3650}"#).unwrap();
        let _ = a.environment(Some(&claude)).unwrap();
        let kept: Value = serde_json::from_str(&std::fs::read_to_string(cdir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(kept["cleanupPeriodDays"], 3650);

        let codex = Profile { id: new_id(), provider: "codex".into(), label: "X".into(), epoch: 1, store: new_id(), state: "connected".into(), ..Profile::default() };
        let xdir = a.directory(&codex).unwrap();
        let _ = a.environment(Some(&codex)).unwrap();
        let toml = std::fs::read_to_string(xdir.join("config.toml")).unwrap();
        assert!(toml.contains("persistence = \"save-all\""));
        assert!(toml.contains(&format!("max_rollout_age_days = {MIN_HISTORY_RETENTION_DAYS}")));
        assert!(toml.contains(&format!("max_unused_days = {MIN_HISTORY_RETENTION_DAYS}")));
        let _ = std::fs::remove_dir_all(&h);
    }

}
