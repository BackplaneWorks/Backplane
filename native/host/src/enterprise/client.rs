//! One way to ask the Enterprise server for something, shared by every area of the app that shows it (teams, libraries, orders, home).
//!
//! Each area is one file with `op(ent, verb, params) -> Answer`, reached over the `enterprise` RPC as `<area>.<verb>`. Every answer has the same
//! shape, and the clients (desktop, web, phones) draw `state` and decide nothing:
//!
//! `{op, state, message, org, fetched_at, http, data}`, state = `ok` | `signed_out` | `offline` | `not_allowed` | `not_offered` | `error`.
//!
//! Lists read with `get` are remembered in memory for the account that read them, so `offline` still shows the last good data with its time. They
//! are never written to disk, and losing access (401, 403) or changing account drops them.
use super::{read_secrets, Enterprise, Secrets, SEQ};
use crate::hub::now_ms;
use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ok,
    /// Nobody is signed in, or the server no longer accepts the sign-in.
    SignedOut,
    /// The server did not answer. `data` is the last good answer, when there is one.
    Offline,
    /// Signed in, and the organization does not allow this.
    NotAllowed,
    /// This server does not have the feature (an older or self-hosted one).
    NotOffered,
    Error,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::SignedOut => "signed_out",
            State::Offline => "offline",
            State::NotAllowed => "not_allowed",
            State::NotOffered => "not_offered",
            State::Error => "error",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub state: State,
    pub message: String,
    /// When `data` was read from the server, in ms. 0 without data.
    pub fetched_at: u64,
    /// The HTTP status, 0 when nothing answered (202: accepted, waiting for an approval).
    pub http: u16,
    pub data: Value,
}

impl Answer {
    pub fn ok(data: Value) -> Answer {
        Answer { state: State::Ok, message: String::new(), fetched_at: now_ms(), http: 200, data }
    }
    pub fn of(state: State, message: impl Into<String>) -> Answer {
        Answer { state, message: message.into(), fetched_at: 0, http: 0, data: Value::Null }
    }
    pub fn error(message: impl Into<String>) -> Answer { Self::of(State::Error, message) }
    pub fn is_ok(&self) -> bool { self.state == State::Ok }
    /// The same answer with `data` reshaped, when it has any (also the remembered data of an `offline` one).
    pub fn map(mut self, f: impl FnOnce(Value) -> Value) -> Answer {
        if !self.data.is_null() { self.data = f(self.data); }
        self
    }
    pub fn json(&self) -> Value {
        json!({"state": self.state.as_str(), "message": self.message, "fetched_at": self.fetched_at, "http": self.http, "data": self.data})
    }
}

/// `<area>.<verb>` of the `enterprise` RPC, from any socket. The policy is asked here too, so no way in is unchecked.
pub(crate) async fn dispatch(ent: &Arc<Enterprise>, op: &str, p: &Value) -> Value {
    let home = &ent.hub.cfg.home;
    let mut asked = p.clone();
    asked["op"] = json!(op); // what is checked is what runs
    if let Err(no) = super::policy::check_rpc(home, "enterprise", &asked) { return denied(home, op, no) }
    let (area, verb) = op.split_once('.').unwrap_or((op, ""));
    let a = match area {
        "teams" => super::teams::op(ent, verb, &asked).await,
        "home" => super::home::op(ent, verb, &asked).await,
        "libraries" => super::libraries::op(ent, verb, &asked).await,
        "orders" => super::orders::op(ent, verb, &asked).await,
        _ => Answer::error(format!("unknown enterprise op {op:?}")),
    };
    told(home, op, &a)
}

/// A refusal before the server was asked, in the shape every other answer has. Only the organization's own no is "not allowed":
/// an ended sign-in asks for a new one, and a policy not read yet is the network's.
pub(crate) fn denied(home: &Path, op: &str, no: super::policy::PolicyDenial) -> Value { told(home, op, &refused(no)) }

fn refused(no: super::policy::PolicyDenial) -> Answer {
    match no.code {
        "enterprise_session_revoked" => judge(401, "", Kind::List), // word for word what the 401 itself said
        "enterprise_policy_unverified" => Answer::of(State::Offline, no.message),
        "enterprise_unknown_operation" => Answer::error(no.message),
        _ => Answer::of(State::NotAllowed, no.message),
    }
}

fn told(home: &Path, op: &str, a: &Answer) -> Value {
    let mut v = a.json();
    v["op"] = json!(op);
    // "Not allowed by <org>" in the same words on every client.
    v["org"] = json!(read_secrets(home).map(|s| if s.org_name.is_empty() { s.org_slug } else { s.org_name }).unwrap_or_default());
    v
}

/// An id from `params`, safe to put in a path: no slash, dot, query or escape can change which route is asked.
pub fn id<'a>(p: &'a Value, key: &str) -> Result<&'a str, Answer> {
    let s = p[key].as_str().unwrap_or("");
    let fine = !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if fine { Ok(s) } else { Err(Answer::error(format!("{key} is missing or not valid."))) }
}

/// Read a list or a summary. Remembered, and a 404 means the server does not offer it.
pub async fn get(ent: &Arc<Enterprise>, path: &str) -> Answer { ask(ent, "GET", path, None, Kind::List).await }
/// Read one record. A 404 means that record is not there.
pub async fn item(ent: &Arc<Enterprise>, path: &str) -> Answer { ask(ent, "GET", path, None, Kind::One).await }
/// Change something. Never remembered and never retried.
pub async fn send(ent: &Arc<Enterprise>, method: &str, path: &str, body: Option<&Value>) -> Answer { ask(ent, method, path, body, Kind::One).await }

#[derive(Clone, Copy, PartialEq)]
enum Kind { List, One }

const SIGNED_OUT: &str = "Sign in to Backplane Enterprise to see this.";
const EXPIRED: &str = "Your Enterprise sign-in has ended. Sign in again.";
const OFFLINE: &str = "The Enterprise server did not answer.";
const NOT_ALLOWED: &str = "Your organization does not allow this for your account.";
const NOT_OFFERED: &str = "This Enterprise server does not offer this yet.";

async fn ask(ent: &Arc<Enterprise>, method: &str, path: &str, body: Option<&Value>, kind: Kind) -> Answer {
    let home = ent.hub.cfg.home.clone();
    let Some(s) = read_secrets(&home) else {
        forget(&home);
        return Answer::of(State::SignedOut, SIGNED_OUT);
    };
    let (url, token, method, text) = (format!("{}{path}", s.url), s.token.clone(), method.to_string(), body.map(Value::to_string));
    let h = home.clone();
    let got = tokio::task::spawn_blocking(move || super::curl_request(&h, &method, &url, Some(&token), text.as_deref())).await;
    let (http, text) = match got {
        Ok(Ok(v)) => v,
        _ => (0, String::new()),
    };
    // The account changed while this was on its way: the answer belongs to the old one.
    if read_secrets(&home).as_ref().map(who) != Some(who(&s)) {
        return Answer::of(State::SignedOut, SIGNED_OUT);
    }
    let a = judge(http, &text, kind);
    if http == 401 {
        forget(&home);
        // The sign-in's own check says so everywhere (health, policy), not only on this screen.
        let e = ent.clone();
        tokio::spawn(async move { let _ = e.refresh().await; });
        return a;
    }
    if kind == Kind::One { return a }
    remember(&home, &s, path, a)
}

fn judge(http: u16, text: &str, kind: Kind) -> Answer {
    let body: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let why = body["error"]["message"].as_str().unwrap_or("").to_string();
    let mut a = match http {
        200..=299 if body.is_null() && !text.trim().is_empty() && text.trim() != "null" => Answer::error("The Enterprise server sent an answer that could not be read."),
        200..=299 => Answer::ok(body),
        401 => Answer::of(State::SignedOut, EXPIRED),
        403 => Answer::of(State::NotAllowed, NOT_ALLOWED),
        404 | 405 | 501 if kind == Kind::List => Answer::of(State::NotOffered, NOT_OFFERED),
        404 => Answer::error("This was not found. It may have been removed."),
        429 => Answer::error("The Enterprise server is busy. Try again in a minute."),
        0 | 502..=504 => Answer::of(State::Offline, OFFLINE),
        400..=499 if !why.is_empty() => Answer::error(why),
        c => Answer::error(format!("The Enterprise server answered with an error (HTTP {c}).")),
    };
    a.http = http;
    a
}

// ---- the last good lists, of one account per hub home ----

struct Seen { account: (String, String), lists: HashMap<String, (u64, Value)> }
fn seen() -> &'static Mutex<HashMap<PathBuf, Seen>> {
    static SEEN: OnceLock<Mutex<HashMap<PathBuf, Seen>>> = OnceLock::new();
    SEEN.get_or_init(Default::default)
}
fn who(s: &Secrets) -> (String, String) { (s.url.clone(), s.token.clone()) }

/// Drop everything remembered (sign-out, a refused sign-in).
pub fn forget(home: &Path) { seen().lock().unwrap_or_else(|e| e.into_inner()).remove(home); }

/// Keep a good answer; give a failed one the last good data of the same account, unless the server took the access away.
fn remember(home: &Path, s: &Secrets, path: &str, mut a: Answer) -> Answer {
    const MOST: usize = 64;
    let mut all = seen().lock().unwrap_or_else(|e| e.into_inner());
    let mine = all.entry(home.to_path_buf()).or_insert_with(|| Seen { account: who(s), lists: HashMap::new() });
    if mine.account != who(s) { *mine = Seen { account: who(s), lists: HashMap::new() }; }
    match a.state {
        State::Ok => {
            if mine.lists.len() >= MOST && !mine.lists.contains_key(path) {
                if let Some(old) = mine.lists.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| k.clone()) { mine.lists.remove(&old); }
            }
            mine.lists.insert(path.to_string(), (a.fetched_at, a.data.clone()));
        }
        State::Offline | State::Error => {
            if let Some((at, v)) = mine.lists.get(path) { a.fetched_at = *at; a.data = v.clone(); }
        }
        _ => { mine.lists.remove(path); }
    }
    a
}

// ---- files ----

/// Save a file from the server to `dest` (its folder exists). Nothing is left behind, and an existing `dest` stays as it was, unless the whole file
/// arrived. `data` is `{path, bytes, type}`.
pub async fn file(ent: &Arc<Enterprise>, path: &str, dest: &Path, max_bytes: u64) -> Answer {
    let home = ent.hub.cfg.home.clone();
    let Some(s) = read_secrets(&home) else { return Answer::of(State::SignedOut, SIGNED_OUT) };
    let (url, dest) = (format!("{}{path}", s.url), dest.to_path_buf());
    tokio::task::spawn_blocking(move || file_now(&home, &url, &s.token, &dest, max_bytes)).await.unwrap_or_else(|_| Answer::error("The download stopped."))
}

fn file_now(home: &Path, url: &str, token: &str, dest: &Path, max: u64) -> Answer {
    let Some(dir) = dest.parent() else { return Answer::error("There is no folder to save the file in.") };
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let part = dir.join(format!(".ent-{}-{:x}-{n}.part", now_ms(), std::process::id()));
    let a = fetch(home, url, token, &part, max).unwrap_or_else(Answer::error);
    if !a.is_ok() {
        let _ = std::fs::remove_file(&part);
        return a;
    }
    if let Err(e) = std::fs::rename(&part, dest) {
        let _ = std::fs::remove_file(&part);
        return Answer::error(format!("The file could not be saved: {e}"));
    }
    a.map(|mut d| { d["path"] = json!(dest.to_string_lossy()); d })
}

fn fetch(home: &Path, url: &str, token: &str, part: &Path, max: u64) -> Result<Answer, String> {
    let tmp = home.join("tmp");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&tmp).map_err(|e| e.to_string())?;
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(part).map_err(|e| format!("The file could not be saved: {e}"))?;
    let mut child = crate::proc::std_cmd(crate::proc::Kind::Net, "curl")
        // No redirects: the bearer goes to the server the person signed in to and nowhere else.
        .args(["-sS", "--proto", "=http,https", "--connect-timeout", "15", "--max-time", "300", "--max-redirs", "0", "-H", "@-"])
        .args(["--max-filesize", &max.to_string(), "-w", "%{http_code} %{size_download} %{content_type}", "-o"])
        .arg(part)
        .args(["--url", url])
        .current_dir(&tmp)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| "curl is missing".to_string())?;
    if let Some(mut i) = child.stdin.take() { let _ = i.write_all(format!("Authorization: Bearer {token}\n").as_bytes()); }
    let out = child.wait_with_output().map_err(|_| OFFLINE.to_string())?;
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    let mut w = said.trim().splitn(3, ' ');
    let http = w.next().and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
    let bytes = w.next().and_then(|c| c.parse::<u64>().ok()).unwrap_or(0);
    let ctype = w.next().unwrap_or("").to_string();
    if out.status.code() == Some(63) || bytes > max { return Err("The file is larger than Backplane takes here.".into()) }
    if (300..400).contains(&http) { return Err("The Enterprise server sent the file from another address, which Backplane does not follow.".into()) }
    if !(200..300).contains(&http) {
        // The error's own JSON is in the file; small, and read only for its message.
        let text = if bytes < 65_536 { std::fs::read_to_string(part).unwrap_or_default() } else { String::new() };
        return Ok(judge(http, &text, Kind::One));
    }
    if !out.status.success() { return Ok(Answer::of(State::Offline, "The connection to the Enterprise server was lost during the download.")) }
    let mut a = Answer::ok(json!({"bytes": bytes, "type": ctype}));
    a.http = http;
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acct(token: &str) -> Secrets { Secrets { url: "https://example.com".into(), token: token.into(), ..Default::default() } }

    #[test]
    fn each_status_is_one_state() {
        for (http, kind, state) in [
            (200, Kind::List, State::Ok),
            (202, Kind::One, State::Ok),
            (401, Kind::List, State::SignedOut),
            (403, Kind::List, State::NotAllowed),
            (404, Kind::List, State::NotOffered),
            (404, Kind::One, State::Error),
            (409, Kind::One, State::Error),
            (429, Kind::List, State::Error),
            (500, Kind::List, State::Error),
            (503, Kind::List, State::Offline),
            (0, Kind::List, State::Offline),
        ] {
            let a = judge(http, "{}", kind);
            assert_eq!((a.state, a.http), (state, http), "HTTP {http}");
            assert_eq!(a.message.is_empty(), state == State::Ok, "HTTP {http} says why");
        }
        assert_eq!(judge(204, "", Kind::One).state, State::Ok);
        assert_eq!(judge(200, "<html>", Kind::List).state, State::Error);
        assert_eq!(judge(422, r#"{"error":{"code":"invalid","message":"invalid request: seats"}}"#, Kind::One).message, "invalid request: seats");
    }

    #[test]
    fn the_last_list_shows_offline_and_goes_with_the_access() {
        let tmp = crate::plat::tmp::dir("ent-client-seen");
        let (home, me) = (tmp.to_path_buf(), acct("a"));
        let good = || remember(&home, &me, "/v1/x", judge(200, "[1]", Kind::List));
        let at = good().fetched_at;
        let off = remember(&home, &me, "/v1/x", judge(0, "", Kind::List));
        assert_eq!((off.state, off.data.clone(), off.fetched_at), (State::Offline, json!([1]), at));
        // another account never sees it
        assert!(remember(&home, &acct("b"), "/v1/x", judge(0, "", Kind::List)).data.is_null());
        // nor does this one after a refusal
        good();
        assert!(remember(&home, &me, "/v1/x", judge(403, "", Kind::List)).data.is_null());
        assert!(remember(&home, &me, "/v1/x", judge(0, "", Kind::List)).data.is_null());
        good();
        forget(&home);
        assert!(remember(&home, &me, "/v1/x", judge(0, "", Kind::List)).data.is_null());
    }

    /// The first 401 ends the policy too, so the second question never reaches the server: it must say the same as the first.
    #[test]
    fn an_ended_sign_in_is_not_the_organizations_no() {
        use crate::enterprise::policy::PolicyState;
        let asked = json!({"op": "orders.list"});
        for (policy, state) in [
            (PolicyState::Revoked { reason: "401".into() }, State::SignedOut),
            (PolicyState::Unverified { reason: "offline".into() }, State::Offline),
            (PolicyState::Invalid { reason: "signature".into() }, State::NotAllowed),
        ] {
            let a = refused(policy.check_rpc("enterprise", &asked).unwrap_err());
            assert_eq!(a.state, state);
            assert!(!a.message.is_empty());
        }
        let (ended, first) = (refused(PolicyState::Revoked { reason: "401".into() }.check_rpc("enterprise", &asked).unwrap_err()), judge(401, "{}", Kind::List));
        assert_eq!((ended.http, ended.message.as_str()), (401, first.message.as_str()));
    }

    #[test]
    fn an_id_cannot_change_the_route() {
        assert!(id(&json!({"id": "0b0e4c2a-1111-4222-8333-444455556666"}), "id").is_ok());
        for bad in ["", "..", "a/b", "a?b", "a%2fb", "a b", "a#b"] { assert!(id(&json!({"id": bad}), "id").is_err(), "{bad:?}"); }
        assert!(id(&json!({}), "id").is_err());
    }
}
