//! Backup of the shared settings to the person's Backplane Enterprise account (docs/settings-backup.md).
//!
//! What is backed up is exactly the shared-settings allowlist the owner's machines already sync (`settings_sync::is_shared`: theme, language, quiet
//! hours, notifications, default/favorite models, project pins/icons/groups); folders, ports, pane and build state, accounts and secrets never leave.
//! The document is `{"v":1,"entries":{key:{"value","at"}}}`, the same per-key `Entry` the owner link carries.
//!
//! One round trip does both directions: `PUT <url>/v1/me/settings-backup` sends this machine's copy, the server merges it per key (last write
//! wins by `at`) and answers the merged copy, which is merged back here through `settings_sync::merge` (so a newer local value is never
//! overwritten, and a new machine restores at start). It runs a few seconds after a shared setting changes (`changed`, from `push_now`), at start
//! and every six hours. The server's URL and token are the machine-local `<home>/secrets/enterprise.json` the push gateway uses; without it
//! nothing runs. The token goes to curl on stdin, never on a command line, and is never logged or answered.
//!
//! The clients' `settings.backup` request: `{op:"status"}` (default), `{op:"now"}` (back up now), `{op:"export"}` (the document, for a file) and
//! `{op:"restore", doc}` (merge a document, as from that file; never overwrites a newer local value).
use super::settings_sync::{self, Entry};
use crate::api::{Caller, Fut, RpcHandler};
use crate::hub::{now_ms, Hub};
use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
use serde_json::{json, Map, Value};
use std::{collections::BTreeMap, io::Write, path::Path, sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex}, time::Duration};

pub const VERSION: u64 = 1;
pub const PATH: &str = "/v1/me/settings-backup";
/// After a change, the wait for more before backing up (a theme dragged through, a run of pins).
const SETTLE: Duration = Duration::from_secs(5);
const FIRST: Duration = Duration::from_secs(15);
const EVERY: Duration = Duration::from_secs(6 * 3600);

static GEN: AtomicU64 = AtomicU64::new(0);
static SEQ: AtomicU64 = AtomicU64::new(0);

/// The last round: when (unix s), how many entries went, how many came back changed, and why it failed (never the URL or the token).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Last { pub at: u64, pub sent: usize, pub restored: usize, pub error: Option<String> }
static LAST: Mutex<Option<Last>> = Mutex::new(None);
fn last() -> Option<Last> { LAST.lock().unwrap().clone() }
pub fn last_status() -> Option<Last> { last() }

/// A key the server takes. The hub's allowlist, and (as the server checks too) nothing whose name reads as a credential.
pub fn backed_up(key: &str) -> bool {
    let l = key.to_ascii_lowercase();
    settings_sync::is_shared(key) && !key.chars().any(char::is_control) && !["secret", "token", "password", "apikey", "api_key", "credential"].iter().any(|w| l.contains(w))
}

/// The document for `entries`: only the keys that are backed up.
pub fn document(entries: &BTreeMap<String, Entry>) -> Value {
    let mut o = Map::new();
    for (k, e) in entries.iter().filter(|(k, _)| backed_up(k)) { o.insert(k.clone(), json!({"value": e.value, "at": e.at})); }
    json!({"v": VERSION, "entries": Value::Object(o)})
}

/// A document's entries (another version is refused; keys that are not backed up and bad values are dropped, as from a peer).
pub fn entries_of(doc: &Value) -> Result<BTreeMap<String, Entry>, String> {
    if doc["v"].as_u64() != Some(VERSION) { return Err(format!("not a settings backup (v {VERSION})")) }
    if !doc["entries"].is_object() { return Err("not a settings backup (no entries)".into()) }
    Ok(settings_sync::parse_entries(&doc["entries"]).into_iter().filter(|(k, _)| backed_up(k)).collect())
}

/// What the server's answer means: the merged copy, or why there is none.
pub fn reply_of(code: u16, body: &str) -> Result<BTreeMap<String, Entry>, String> {
    match code {
        200 => entries_of(&serde_json::from_str::<Value>(body).map_err(|_| "Enterprise settings backup: unreadable answer".to_string())?),
        401 | 403 => Err("Enterprise settings backup: sign-in expired or revoked (a full user token is needed)".into()),
        404 => Err("Enterprise settings backup: this server does not keep settings backups yet".into()),
        429 => Err("Enterprise settings backup: rate limited".into()),
        0 => Err("Enterprise settings backup: the server did not answer".into()),
        c => Err(match reason_of(body) { Some(r) => format!("Enterprise settings backup: HTTP {c}: {r}"), None => format!("Enterprise settings backup: HTTP {c}") }),
    }
}

/// Why the server refused, in its own words (`{"error":{"message"}}`): one line, bounded. It names a key or a limit, never a value or the token.
fn reason_of(body: &str) -> Option<String> {
    let v = serde_json::from_str::<Value>(body).ok()?;
    let m = v["error"]["message"].as_str().or_else(|| v["error"].as_str())?;
    let one: String = m.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(200).collect();
    (!one.is_empty()).then_some(one)
}

/// The sent key a 422 names (the server refuses a whole document for one key it does not take: its allowlist mirrors `settings_sync::is_shared`
/// and can be a release behind).
fn refused_key<'a>(code: u16, body: &str, mut sent: impl Iterator<Item = &'a String>) -> Option<&'a String> {
    if code != 422 { return None }
    let why = reason_of(body)?;
    sent.find(|k| why.contains(&format!("{k:?}")))
}

fn put(home: &Path, url: &str, token: &str, body: &str) -> Result<(u16, String), String> {
    let tmp = home.join("tmp"); std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let d = tmp.join(format!("settings-backup-{}-{:x}-{}", now_ms(), std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
    std::fs::DirBuilder::new().mode(0o700).create(&d).map_err(|e| e.to_string())?;
    let file = d.join("body.json");
    let r = (|| {
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&file).and_then(|mut x| x.write_all(body.as_bytes())).map_err(|e| e.to_string())?;
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Net, "curl");
        c.args(["-sS", "--proto", "=http,https", "--max-time", "15", "--max-redirs", "0", "-X", "PUT", "-H", "@-", "--data-binary"]).arg(format!("@{}", file.display()))
            .args(["-w", "\n%{http_code}", "--url"]).arg(format!("{url}{PATH}")).current_dir(&d)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(|_| "curl is missing".to_string())?;
        let headers = format!("Authorization: Bearer {token}\nContent-Type: application/json\n");
        if let Some(mut i) = child.stdin.take() { let _ = i.write_all(headers.as_bytes()); }
        let out = child.wait_with_output().map_err(|_| "the Enterprise server did not answer".to_string())?;
        let text = String::from_utf8_lossy(&out.stdout); let (b, code) = text.rsplit_once('\n').unwrap_or(("", text.as_ref()));
        Ok((code.trim().parse::<u16>().unwrap_or(0), b.to_string()))
    })();
    let _ = std::fs::remove_dir_all(&d);
    r
}

/// One round with the server at `url`: send this machine's copy, merge back what it answers. Ok((sent, restored)).
pub async fn sync_to(hub: &Arc<Hub>, url: &str, token: &str) -> Result<(usize, usize), String> {
    let mut entries: BTreeMap<String, Entry> = settings_sync::collect(hub).into_iter().filter(|(k, _)| backed_up(k)).collect();
    // A kind of setting the server does not take yet is left out and the rest still backs up (Dec 2: the folders' keys, new here, made every
    // round an HTTP 422 and nothing was backed up). Each refusal drops a whole kind, so this ends within the kinds there are.
    let mut left_out: Vec<String> = Vec::new();
    let (sent, code, body) = loop {
        let doc = document(&entries);
        let (home, url, token, body) = (hub.cfg.home.clone(), url.to_string(), token.to_string(), doc.to_string());
        let (code, body) = tokio::task::spawn_blocking(move || put(&home, &url, &token, &body)).await.map_err(|_| "settings backup task failed".to_string())??;
        let Some(kind) = refused_key(code, &body, entries.keys()).map(|k| settings_sync::family(k).to_string()) else { break (entries.len(), code, body) };
        entries.retain(|k, _| settings_sync::family(k) != kind);
        left_out.push(kind);
    };
    if !left_out.is_empty() { eprintln!("settings: Enterprise backup: this server does not take {} yet; left out", left_out.join(", ")) }
    let merged = reply_of(code, &body)?;
    let restored = settings_sync::apply_remote(hub, &merged).await?;
    Ok((sent, restored))
}

/// A round with the person's Enterprise server, when one is set; the outcome is kept for `status`. None: no server set.
pub async fn sync(hub: &Arc<Hub>) -> Option<Result<(usize, usize), String>> {
    if crate::copy::on() { return None }
    let (url, token) = crate::push::enterprise::credentials(hub).await?;
    let r = sync_to(hub, &url, &token).await;
    let at = now_ms() / 1000;
    *LAST.lock().unwrap() = Some(match &r { Ok((sent, restored)) => Last { at, sent: *sent, restored: *restored, error: None }, Err(e) => Last { at, error: Some(e.clone()), ..Default::default() } });
    match &r { Ok((s, n)) => eprintln!("settings: Enterprise backup: {s} sent, {n} restored"), Err(e) => eprintln!("settings: {e}") }
    Some(r)
}

/// A shared setting changed here: back up once the changes settle.
pub fn changed(hub: Arc<Hub>) {
    if crate::copy::on() { return }
    let g = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    tokio::spawn(async move {
        tokio::time::sleep(SETTLE).await;
        if GEN.load(Ordering::SeqCst) == g { let _ = sync(&hub).await; }
    });
}

/// Registers `settings.backup` and starts the rounds (at start, which restores a new machine, then every six hours).
pub fn start(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(BackupRpc));
    if crate::copy::on() { return }
    let h = Arc::downgrade(hub);
    tokio::spawn(async move {
        tokio::time::sleep(FIRST).await;
        loop {
            let Some(hub) = h.upgrade() else { return };
            let _ = sync(&hub).await;
            drop(hub);
            tokio::time::sleep(EVERY).await;
        }
    });
}

fn status_json(configured: bool, l: Option<Last>) -> Value {
    json!({"configured": configured, "last": l.map(|l| json!({"at": l.at, "sent": l.sent, "restored": l.restored, "error": l.error}))})
}

pub struct BackupRpc;
impl RpcHandler for BackupRpc {
    fn methods(&self) -> &'static [&'static str] { &["settings.backup"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let ok = |r: Value| vec![json!({"t":"reply","id":id,"ok":true,"result":r})];
            let err = |e: String| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            match p["op"].as_str().unwrap_or("status") {
                "status" => ok(status_json(crate::push::enterprise::credentials(hub).await.is_some(), last())),
                "now" => match sync(hub).await {
                    None => err("No Enterprise server is set on this machine (secrets/enterprise.json).".into()),
                    Some(Err(e)) => err(e),
                    Some(Ok((sent, restored))) => ok(json!({"sent": sent, "restored": restored})),
                },
                "export" => ok(document(&settings_sync::collect(hub))),
                "restore" => match entries_of(&p["doc"]) {
                    Err(e) => err(e),
                    Ok(m) => match settings_sync::apply_remote(hub, &m).await { Ok(n) => { if n > 0 { settings_sync::push_now(hub.clone()) } ok(json!({"restored": n})) } Err(e) => err(e) },
                },
                o => err(format!("unknown settings.backup op {o:?}")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hub::Cfg, presenter::Canned};
    use std::io::Read;

    fn e(v: &str, at: u64) -> Entry { Entry { value: v.into(), at } }

    async fn hub(tag: &str) -> crate::hub::TestHub {
        let dir = crate::plat::tmp::dir(&format!("settings-backup-{tag}"));
        std::fs::write(dir.join("events.jsonl"), "").unwrap(); std::fs::write(dir.join("token"), "tok").unwrap();
        let h = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        crate::hub::TestHub::new(h, dir)
    }
    /// A server that answers one request with `status` and `reply`, and hands back the raw request it got.
    fn serve(status: u16, reply: String) -> (String, std::thread::JoinHandle<String>) {
        let (url, t) = serve_all(vec![(status, reply)]);
        (url, std::thread::spawn(move || t.join().unwrap().remove(0)))
    }
    /// A server that answers one request with each of `replies` in turn, and hands back the raw requests it got.
    fn serve_all(replies: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        (url, std::thread::spawn(move || replies.into_iter().map(|(status, reply)| {
            let (mut s, _) = l.accept().unwrap(); let mut got = Vec::new(); let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).unwrap(); got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                    if rest.len() >= len { break }
                }
                if n == 0 { break }
            }
            let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
            String::from_utf8_lossy(&got).to_string()
        }).collect()))
    }

    #[test] fn only_the_shared_allowlist_is_backed_up() {
        let m: BTreeMap<String, Entry> = [("ui.theme", "dark"), ("notify.quiet", "22:00-07:00"), ("sidebar.pin.p1", "1"), ("notify.token", "x")].into_iter().map(|(k, v)| (k.to_string(), e(v, 1))).collect();
        let doc = document(&m);
        assert_eq!(doc["v"], 1);
        let keys: Vec<&String> = doc["entries"].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["notify.quiet", "sidebar.pin.p1", "ui.theme"], "a credential-like name is never sent, even under an allowed prefix");
        for k in ["secret.openai", "enterprise.url", "kicad.embed.pane", "home.at", "files.max.mb", "account.thread.t1.claude", "project.link.p1"] { assert!(!backed_up(k), "{k}") }
    }
    #[test] fn a_document_is_read_back_and_foreign_keys_are_dropped() {
        let doc = json!({"v":1,"entries":{"ui.theme":{"value":"light","at":9},"secret.x":{"value":"k","at":9},"notify.quiet":{"value":"not a window","at":9}}});
        let m = entries_of(&doc).unwrap();
        assert_eq!(m.len(), 1); assert_eq!(m["ui.theme"], e("light", 9));
        assert!(entries_of(&json!({"v":2,"entries":{}})).is_err()); assert!(entries_of(&json!({"entries":{}})).is_err()); assert!(entries_of(&json!({"v":1})).is_err());
    }
    #[test] fn the_servers_answers_read_plainly() {
        assert!(reply_of(401, "").unwrap_err().contains("sign-in")); assert!(reply_of(404, "").unwrap_err().contains("does not keep")); assert!(reply_of(0, "").is_err());
        assert!(reply_of(200, "<html>").is_err());
        assert_eq!(reply_of(200, r#"{"v":1,"entries":{"lang":{"value":"ja","at":3}}}"#).unwrap()["lang"], e("ja", 3));
    }
    #[tokio::test] async fn a_round_sends_the_shared_settings_and_restores_only_what_is_newer() {
        let h = hub("round").await;
        h.commit_many(&[json!({"$":"SettingSet","key":"ui.theme","value":"dark","at":100}), json!({"$":"SettingSet","key":"files.max.mb","value":"64","at":100})]).await.unwrap();
        // the server holds an older theme and a language this machine never had
        let reply = json!({"v":1,"entries":{"ui.theme":{"value":"light","at":50},"lang":{"value":"ja","at":60}}}).to_string();
        let (url, srv) = serve(200, reply);
        let (sent, restored) = sync_to(&h.hub, &url, "bpe_u_secret").await.unwrap();
        assert_eq!((sent, restored), (1, 1));
        let req = srv.join().unwrap();
        assert!(req.starts_with(&format!("PUT {PATH} ")), "{req}");
        assert!(req.to_ascii_lowercase().contains("authorization: bearer bpe_u_secret"), "{req}");
        let body: Value = serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({"v":1,"entries":{"ui.theme":{"value":"dark","at":100}}}), "only the shared allowlist leaves the machine");
        assert_eq!(h.setting("ui.theme").await.as_deref(), Some("dark"), "a newer local value is never overwritten");
        assert_eq!(h.setting("lang").await.as_deref(), Some("ja"), "a new machine restores");
        assert!(std::fs::read_dir(h.cfg.home.join("tmp")).unwrap().next().is_none(), "the round's folder is removed");
    }
    #[test] fn a_refusal_says_the_servers_reason_in_one_bounded_line() {
        let e = reply_of(422, r#"{"error":{"code":"invalid","message":"invalid request: \"sidebar.folder.def.f1\" is not a shared setting"}}"#).unwrap_err();
        assert_eq!(e, r#"Enterprise settings backup: HTTP 422: invalid request: "sidebar.folder.def.f1" is not a shared setting"#);
        assert_eq!(reply_of(422, "<html>").unwrap_err(), "Enterprise settings backup: HTTP 422");
        assert_eq!(reply_of(500, r#"{"error":{"code":"internal","message":""}}"#).unwrap_err(), "Enterprise settings backup: HTTP 500");
        let long = reply_of(400, &json!({"error":{"message": format!("line one\nline two {}", "x".repeat(900))}}).to_string()).unwrap_err();
        assert!(long.starts_with("Enterprise settings backup: HTTP 400: line one line two xxx") && long.len() < 260 && !long.contains('\n'), "{long}");
    }
    // Dec 2: the folders' keys (sidebar.folder.*) were shared here before the server's allowlist took them: every round was "HTTP 422", nothing backed up
    #[tokio::test] async fn a_kind_the_server_does_not_take_yet_is_left_out_and_the_rest_backs_up() {
        let h = hub("refused-kind").await;
        h.commit_many(&[json!({"$":"SettingSet","key":"ui.theme","value":"dark","at":100}), json!({"$":"SettingSet","key":"sidebar.folder.def.f1","value":"p1,p2","at":100}),
            json!({"$":"SettingSet","key":"sidebar.folder.def.f2","value":"p3","at":100}), json!({"$":"SettingSet","key":"sidebar.folder.name.f1","value":"Boards","at":100})]).await.unwrap();
        let no = |k: &str| json!({"error":{"code":"invalid","message":format!("invalid request: {k:?} is not a shared setting")}}).to_string();
        let (url, srv) = serve_all(vec![(422, no("sidebar.folder.def.f1")), (422, no("sidebar.folder.name.f1")), (200, json!({"v":1,"entries":{"ui.theme":{"value":"dark","at":100}}}).to_string())]);
        let (sent, restored) = sync_to(&h.hub, &url, "t").await.unwrap();
        assert_eq!((sent, restored), (1, 0));
        let bodies: Vec<Value> = srv.join().unwrap().iter().map(|r| serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap()).collect();
        let keys = |b: &Value| b["entries"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&bodies[0]), ["sidebar.folder.def.f1", "sidebar.folder.def.f2", "sidebar.folder.name.f1", "ui.theme"]);
        assert_eq!(keys(&bodies[1]), ["sidebar.folder.name.f1", "ui.theme"], "the whole refused kind goes at once, not a key a round");
        assert_eq!(keys(&bodies[2]), ["ui.theme"]);
        assert_eq!(h.setting("sidebar.folder.def.f1").await.as_deref(), Some("p1,p2"), "what the server does not take stays here");
    }
    #[tokio::test] async fn a_refusal_that_names_no_sent_key_is_the_error_with_its_reason() {
        let h = hub("refused-other").await;
        h.commit_many(&[json!({"$":"SettingSet","key":"ui.theme","value":"dark","at":100})]).await.unwrap();
        let (url, srv) = serve(422, r#"{"error":{"code":"invalid","message":"invalid request: v must be 1"}}"#.into());
        assert_eq!(sync_to(&h.hub, &url, "t").await.unwrap_err(), "Enterprise settings backup: HTTP 422: invalid request: v must be 1"); srv.join().unwrap();
    }
    #[tokio::test] async fn a_refused_token_is_an_error_and_changes_nothing() {
        let h = hub("refused").await;
        let (url, srv) = serve(403, r#"{"error":{"code":"forbidden"}}"#.into());
        assert!(sync_to(&h.hub, &url, "t").await.unwrap_err().contains("sign-in")); srv.join().unwrap();
        assert_eq!(h.setting("ui.theme").await, None);
    }
    #[tokio::test] async fn export_and_restore_round_trip_through_the_request() {
        let h = hub("rpc").await;
        h.commit_many(&[json!({"$":"SettingSet","key":"notify.quiet","value":"22:00-07:00","at":10})]).await.unwrap();
        let who = Caller { gen: String::new(), client: 1 };
        let out = BackupRpc.call(&h.hub, &who, &json!(1), "settings.backup", &json!({"op":"export"})).await;
        let doc = out[0]["result"].clone();
        assert_eq!(doc["entries"]["notify.quiet"]["value"], "22:00-07:00");
        let other = hub("rpc2").await;
        let out = BackupRpc.call(&other.hub, &who, &json!(2), "settings.backup", &json!({"op":"restore","doc":doc})).await;
        assert_eq!(out[0]["result"]["restored"], 1, "{out:?}");
        assert_eq!(other.setting("notify.quiet").await.as_deref(), Some("22:00-07:00"));
        let st = BackupRpc.call(&other.hub, &who, &json!(3), "settings.backup", &json!({})).await;
        assert_eq!(st[0]["result"]["configured"], false, "no Enterprise server set here");
        let bad = BackupRpc.call(&other.hub, &who, &json!(4), "settings.backup", &json!({"op":"restore","doc":{"v":9}})).await;
        assert_eq!(bad[0]["ok"], false);
    }
}
