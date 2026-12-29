//! `link_open`: an agent opens one link for the person, now (docs/links.md). The hub decides everything here: what the link is, whether it may
//! open without a click, and which one window opens it. The window gets `{t:"link.open", thread, url}` with a canonical link and opens it as if
//! it had been pressed. Only a web address, a mail address, a Backplane link and a file Backplane itself draws pass; a file is never handed to
//! the system's own app from here (that could run it).
use crate::{agents::mcp::ToolSet, api::Fut, hub::Hub, settings::alerts::Look};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex}, time::{Duration, Instant}};

pub const NAME: &str = "link_open";
/// At most this many links of one thread open in `SPAN`.
const MOST: usize = 5;
const SPAN: Duration = Duration::from_secs(60);
const AWAY: &str = "Nobody is at a Backplane window now, so nothing opened. Put the link in your reply.";

/// What a link is, before any of it is looked up.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// http(s), or mailto: as it goes to the browser or the mail app
    Web(String),
    Ref(crate::md::refs::Ref),
    /// a path or a file:// address, still to be found in a project
    File(String),
}

fn mail_ok(a: &str) -> bool {
    let Some((name, host)) = a.split_once('@') else { return false };
    !name.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c)) && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
}

/// Keep the authority seen by the browser identical to the one checked by
/// enterprise policy. Use ASCII DNS (including punycode) and canonical IPs.
/// Percent escapes remain fine in the path, query and fragment.
fn plain_authority(authority: &str) -> bool {
    let port = |s: &str| s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u16>().is_ok();
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((addr, suffix)) = rest.split_once(']') else { return false };
        return addr.parse::<std::net::Ipv6Addr>().is_ok_and(|ip| ip.to_string() == addr)
            && (suffix.is_empty() || suffix.strip_prefix(':').is_some_and(port))
    }
    let host = match authority.split_once(':') {
        Some((h, p)) if port(p) => h,
        Some(_) => return false,
        None => authority,
    };
    if host.parse::<std::net::Ipv4Addr>().is_ok() { return true }
    // Browsers can interpret shortened, octal and hexadecimal numeric hosts as IPv4.
    let last = host.rsplit('.').next().unwrap_or("");
    if last.bytes().all(|b| b.is_ascii_digit()) || last.strip_prefix("0x").is_some_and(|s| s.bytes().all(|b| b.is_ascii_hexdigit())) { return false }
    host.len() <= 253 && host.split('.').all(|label| !label.is_empty() && label.len() <= 63
        && !label.starts_with('-') && !label.ends_with('-')
        && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

/// Which kind of link `raw` is, or in plain words why it does not open. Pure.
pub fn kind(raw: &str) -> Result<Kind, &'static str> {
    let u = raw.trim();
    if u.is_empty() || u.len() > 4096 { return Err("That link is empty or too long.") }
    if u.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) { return Err("That link has control characters in it.") }
    let low = u.to_ascii_lowercase();
    if let Some(rest) = low.strip_prefix("https://").or_else(|| low.strip_prefix("http://")) {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        if host.is_empty() || host.starts_with(':') { return Err("That address has no host.") }
        if !plain_authority(host) || u.contains(char::is_whitespace) { return Err("That address is not a plain web address.") }
        return Ok(Kind::Web(u.to_string()))
    }
    if low.starts_with("mailto:") {
        let (to, q) = u[7..].split_once('?').unwrap_or((&u[7..], ""));
        let to_ok = |list: &str| list.split(',').all(|a| mail_ok(a.trim()));
        if to.contains('%') || !to_ok(to) || u.contains(char::is_whitespace) { return Err("That is not a mail address.") }
        for p in q.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = p.split_once('=').unwrap_or((p, "")); let v = crate::md::refs::unpct(v);
            // a line break in a header's value would start another header
            let line = !v.chars().any(char::is_control);
            let ok = match k.to_ascii_lowercase().as_str() { "subject" => line, "body" => !v.contains('\0'), "cc" | "bcc" => line && to_ok(&v), _ => false };
            if !ok { return Err("A mail link takes only a subject, a body, cc and bcc, in plain words.") }
        }
        return Ok(Kind::Web(u.to_string()))
    }
    if low.starts_with("backplane://") {
        return match crate::present::linkopen::destination(u) {
            Some(r) if matches!(r.kind.as_str(), "thread" | "project" | "room" | "bot" | "settings" | "file") => Ok(Kind::Ref(r)),
            _ => Err("That is not a Backplane link that opens a screen."),
        }
    }
    if let Some(r) = crate::md::refs::bare(u) {
        return if matches!(r.kind.as_str(), "thread" | "project" | "room" | "bot") { Ok(Kind::Ref(r)) } else { Err("That is not a Backplane link that opens a screen.") }
    }
    if u.contains('@') && u.contains('%') && !u.contains(['/', '\\']) {
        return Err("That is not a mail address.")
    }
    if mail_ok(u) && !u.contains('/') { return Ok(Kind::Web(format!("mailto:{u}"))) }
    if low.starts_with("file://") { return Ok(Kind::File(u.to_string())) }
    // every other scheme (javascript:, vscode:, smb:, ssh:, an app's own ...); one letter is a Windows drive, and `name.rs:12` is a line of a file
    if let Some((s, rest)) = u.split_once(':') {
        let scheme = s.len() > 1 && s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
        let line = !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || matches!(c, 'L' | '-' | ':'));
        if scheme && !line { return Err("Only web, mail, Backplane and file links open.") }
    }
    if u.starts_with("\\\\") || u.starts_with("//") { return Err("A network share does not open from here.") }
    Ok(Kind::File(u.to_string()))
}

/// The one window that opens a link of `thread`: the desk in use that shows it, else the desk used last. None when nobody is at one.
pub fn window(desks: &[(u64, Look)], thread: &str, now: u64, timeout_s: u64) -> Option<u64> {
    let t = if timeout_s == 0 { crate::settings::alerts::WINDOW_S } else { timeout_s };
    desks.iter().filter(|(_, l)| l.active(now, t)).max_by_key(|(c, l)| (l.thread == thread, l.active_at, *c)).map(|(c, _)| *c)
}

/// Whether one more link of `thread` may open at `now`.
fn spare(seen: &mut HashMap<String, Vec<Instant>>, thread: &str, now: Instant) -> bool {
    seen.retain(|_, v| { v.retain(|t| now.saturating_duration_since(*t) < SPAN); !v.is_empty() });
    let v = seen.entry(thread.to_string()).or_default();
    if v.len() >= MOST { return false }
    v.push(now); true
}
static SEEN: Mutex<Option<HashMap<String, Vec<Instant>>>> = Mutex::new(None);
fn may(thread: &str) -> bool { spare(SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new), thread, Instant::now()) }

/// Whether Backplane's own viewers draw a file of this name.
fn drawn(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    !crate::files::fm::preview(name).is_empty() || !crate::present::filelink::design_kind(name).is_empty()
}

/// The canonical link a window opens for `k`, looked up from `thread`; or why not.
async fn canonical(hub: &Arc<Hub>, thread: &str, k: Kind) -> Result<String, String> {
    let url = match &k {
        Kind::Web(u) => return Ok(u.clone()),
        Kind::Ref(r) if r.kind == "settings" => {
            let u = crate::md::refs::uri(r);
            return if crate::present::screen::settings_link(&u).is_some() || r.rest[0] == "accounts" { Ok(u) } else { Err("Settings has no such page.".into()) }
        }
        Kind::Ref(r) => crate::md::refs::uri(r),
        Kind::File(p) => p.clone(),
    };
    let v = crate::data::link::resolve(hub, &json!({"thread":thread, "url":url})).await.map_err(|e| e["error"].as_str().unwrap_or("That link does not open.").to_string())?;
    let g = |k: &str| v[k].as_str().unwrap_or("").to_string();
    match (v["kind"].as_str().unwrap_or(""), k) {
        ("none", _) => Err(g("note")),
        ("file", _) => {
            let (rel, project) = (g("path"), g("project"));
            if !drawn(&rel) { return Err("Backplane has no viewer for that kind of file. Link it in your reply instead.".into()) }
            let frag = match (v["line"].as_u64().unwrap_or(0), v["endLine"].as_u64().unwrap_or(0)) { (0, _) => String::new(), (a, b) if b > a => format!("L{a}-L{b}"), (a, _) => format!("L{a}") };
            let made = |scope: String, rel: &str| crate::md::refs::Ref { kind:"file".into(), rest: std::iter::once(scope).chain(rel.split('/').map(String::from)).collect(), frag: frag.clone() };
            if project.contains('~') { return Ok(crate::md::refs::uri(&made(g("thread"), &rel))) }
            let abs = g("absPath");
            if abs.is_empty() { return Err("That file is not on this hub.".into()) }
            // what the press would do, asked before it is done: only a screen of Backplane's. The disk is read before the state is held.
            let beside: Vec<String> = abs.strip_suffix(".kicad_pro").map(|s| [".kicad_pcb", ".kicad_sch"].map(|e| format!("{s}{e}"))).into_iter().flatten().filter(|p| std::path::Path::new(p).is_file()).collect();
            let home = crate::plat::dirs::home_or_empty();
            let r = crate::statehost::with_state_of(hub, |st| {
                use crate::present::filelink::{file_ref, owner, plan, Plan};
                let Some((scope, rel)) = owner(st, &abs).map(|(p, r)| (p.to_string(), r)) else { return Err("That file is in no project here.") };
                let r = made(scope, &rel);
                let path = file_ref(st, &r.rest).ok_or("That file is not on this hub.")?;
                match plan(st, thread, &path, &home, &|p| beside.iter().any(|b| b == p)) { Plan::Open { .. } | Plan::Scoped { .. } => Ok(r), Plan::Note(n) => Err(n), Plan::Os(_) => Err("That file has no screen in Backplane. Link it in your reply instead.") }
            }).unwrap_or(Err("The hub is still starting."))?;
            Ok(crate::md::refs::uri(&r))
        }
        ("thread", _) => Ok(crate::md::refs::uri(&crate::md::refs::Ref { kind:"thread".into(), rest: vec![g("thread")], frag: g("msg") })),
        ("project", _) => Ok(crate::md::refs::uri(&crate::md::refs::Ref { kind:"project".into(), rest: vec![g("project")], frag: String::new() })),
        ("room", _) => Ok(crate::md::refs::uri(&crate::md::refs::Ref { kind:"room".into(), rest: vec![g("room")], frag: String::new() })),
        _ => Err("That link does not open here.".into()),
    }
}

async fn show(hub: &Arc<Hub>, thread: &str, url: &str, on_show: bool) -> bool {
    let timeout = crate::push::desk_timeout_s(hub.setting(crate::push::DESK_TIMEOUT).await.as_deref());
    let desks = hub.desks.live(hub);
    let Some(c) = window(&desks, thread, crate::hub::now_ms() / 1000, timeout) else { return false };
    if on_show && !desks.iter().any(|(x, l)| *x == c && l.thread == thread) { return false }
    hub.push(c, json!({"t":"link.open", "thread":thread, "url":url}));
    true
}

/// One decoded part of a file link's path.
fn segment(s: &str) -> bool { !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', ':']) && !s.chars().any(char::is_control) }
/// `link` as seen through the link `via` it came by: an id of that machine's is `<via>~<id>` here. None for what means nothing here.
pub fn through(via: &str, url: &str) -> Option<String> {
    match kind(url).ok()? {
        Kind::Web(u) => Some(u),
        // a room's id is the same on every machine that mirrors it
        Kind::Ref(r) if r.kind == "room" && !r.rest[0].contains('~') => Some(crate::md::refs::uri(&r)),
        Kind::Ref(r) if r.kind == "file" && !(r.rest.len() > 1 && r.rest[1..].iter().all(|s| segment(s)) && drawn(&r.rest[r.rest.len() - 1])) => None,
        Kind::Ref(mut r) if matches!(r.kind.as_str(), "thread" | "project" | "file") && !r.rest[0].contains('~') => { r.rest[0] = crate::net::far::id(via, &r.rest[0]); Some(crate::md::refs::uri(&r)) }
        _ => None,
    }
}

/// `link.open` from the owner's machine `via`, whose agent opened a link in a thread that may be on show here.
pub async fn far(hub: &Arc<Hub>, via: &str, p: &Value) -> Value {
    let (th, url) = (p["thread"].as_str().unwrap_or(""), p["url"].as_str().unwrap_or(""));
    if th.is_empty() || th.contains('~') || th.len() > 200 { return json!({"t":"reply","ok":true,"result":{"opened":false}}) }
    let th = crate::net::far::id(via, th);
    let opened = match through(via, url) { Some(u) if allowed(hub, &u) && may(&th) => show(hub, &th, &u, true).await, _ => false };
    json!({"t":"reply","ok":true,"result":{"opened":opened}})
}
fn allowed(hub: &Arc<Hub>, url: &str) -> bool { crate::enterprise::policy::check_tool(&hub.cfg.home, NAME, &json!({"url":url})).is_ok() }

pub async fn open(hub: &Arc<Hub>, thread: &str, raw: &str) -> Result<Value, String> {
    let url = canonical(hub, thread, kind(raw)?).await?;
    if !allowed(hub, &url) { return Err("That link is blocked by enterprise policy.".into()) }
    if !may(thread) { return Err(format!("That is {MOST} links in a minute. Put the rest in your reply.")) }
    if show(hub, thread, &url, false).await { return Ok(json!({"opened":true, "url":url})) }
    // the thread may be on show at another of the owner's machines
    let q = json!({"thread":thread, "url":url});
    for (link, ..) in hub.far_machines() {
        // no answer in time: that window may have opened it, so no other is asked
        let Ok((code, body)) = tokio::time::timeout(Duration::from_secs(4), hub.far_raw(&link, "link.open", &q)).await else { return Ok(json!({"opened":false, "url":url, "note":"Another of the person's machines did not answer in time; it may have opened. Put the link in your reply too."})) };
        if code != 200 { continue }
        if serde_json::from_str::<Value>(&body).is_ok_and(|v| v["result"]["opened"] == true) { return Ok(json!({"opened":true, "url":url})) }
    }
    Ok(json!({"opened":false, "url":url, "note":AWAY}))
}

pub struct Tools(pub Arc<Hub>);
pub fn register(hub: &Arc<Hub>, ag: &Arc<crate::agents::Agents>) { ag.add_tools(Arc::new(Tools(hub.clone()))) }
pub(crate) fn def() -> Value { json!({"name":NAME,
    "description":"Open one link for the person now, in the window they are using, as if they had clicked it. Use it when they ask to open or see something; otherwise put the link in your reply. Answers opened: false when nobody is at a window. To show a design in the viewer use viewer_show.",
    "inputSchema":{"type":"object","properties":{"url":{"type":"string","description":"A web address, a mail address or mailto:, a Backplane link or id (backplane://thread/<id>, backplane://project/<id>, backplane://room/<id>, backplane://settings/<page>), or a file: absolute, from the project root or file://, with :12 or #L12 for a line."}},"required":["url"]}}) }
impl ToolSet for Tools {
    fn list(&self, _thread: &str) -> Vec<Value> { vec![def()] }
    fn owns(&self, name: &str) -> bool { name == NAME }
    fn call<'a>(&'a self, thread: &'a str, _name: &'a str, a: &'a Value) -> Fut<'a, (bool, Value)> {
        Box::pin(async move { match open(&self.0, thread, a["url"].as_str().unwrap_or("")).await { Ok(v) => (true, v), Err(e) => (false, json!({"error":e})) } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn web_authorities_and_mail_recipients_have_one_spelling() {
        for ok in ["https://example.org/a%20b?q=x%40example.org", "http://127.0.0.1:3000", "https://[::1]:443/", "https://xn--bcher-kva.example"] {
            assert_eq!(kind(ok), Ok(Kind::Web(ok.into())));
        }
        for bad in ["https://example.org./", "https://example%2eorg/", "https://example。org/",
            "http://127.1", "http://0x7f000001", "https://[::1]extra/", "https://example.org:65536/",
            "alex%0d%0a@example.org", "mailto:alex@example.org?cc=sam%250a@example.org"] {
            assert!(kind(bad).is_err(), "{bad}");
        }
    }
    #[test] fn only_known_schemes_pass() {
        for ok in ["https://example.com/a?b=c#d", "http://localhost:3000/", "HTTPS://Example.com", "mailto:person@example.com?subject=Hi%20there&body=x%0D%0Ay&cc=alex@example.com,sam@example.com"] { assert_eq!(kind(ok), Ok(Kind::Web(ok.into())), "{ok}"); }
        assert_eq!(kind(" person@example.com "), Ok(Kind::Web("mailto:person@example.com".into())));
        for bad in ["", "javascript:alert(1)", "JaVaScRiPt:alert(1)", "data:text/html,x", "vscode://file/x", "ssh://host", "smb://host/x", "ms-settings:", "x-apple.systempreferences:a", "https://good.example@evil.example/", "https://", "https://a.example\\@b.example/",
            "https://example.com/\nx", "https://example.com/\u{202e}gpj", "mailto:person@example.com?attach=/etc/passwd", "mailto:person@example.com?Attachment=x", "mailto:x", "mailto:person%0d%0aBcc:a@example.com", "mailto:person@example.com?subject=a%0d%0aBcc:x@example.com", "mailto:person@example.com?cc=x%0ay@example.com", "mailto:person@example.com?bcc=nobody", "\\\\host\\share\\a.md", "//host/a.md", "backplane://nothing/x", "backplane://decision/a/b"] { assert!(kind(bad).is_err(), "{bad}"); }
    }
    #[test] fn ids_refs_and_files_are_told_apart() {
        for r in ["t1700000000-1", "ab12~t1700000000-1", "backplane://thread/t1700000000-1#m2", "backplane://open?thread=t1700000000-1", "backplane://project/p1700000000-1", "backplane://settings/agents", "backplane://file/p1700000000-1/src/a.rs#L12"] { assert!(matches!(kind(r), Ok(Kind::Ref(_))), "{r}: {:?}", kind(r)); }
        for f in ["/home/user/a.md", "~/a.md", "src/a.rs:12", "a.rs:L12-L20", "main.kicad_pcb", "file:///home/user/a%20b.png", "C:\\work\\a.md", "C:/work/a.md:3"] { assert!(matches!(kind(f), Ok(Kind::File(_))), "{f}: {:?}", kind(f)); }
    }
    #[test] fn one_window_the_one_that_shows_the_thread_else_the_last_used() {
        let l = |t: &str, focused, active_at, k: &str| Look { thread: t.into(), focused, at: 1000, active_at, kind: k.into() };
        let d = [(1, l("a", true, 990, "desktop")), (2, l("b", true, 999, "web")), (3, l("a", false, 1000, "desktop")), (4, l("a", true, 1000, "mobile"))];
        assert_eq!(window(&d, "a", 1000, 60), Some(1));
        assert_eq!(window(&d, "z", 1000, 60), Some(2));
        assert_eq!(window(&d, "a", 5000, 60), None, "nobody is there");
        assert_eq!(window(&d[2..], "a", 1000, 60), None, "a window behind another, and a phone");
    }
    #[test] fn a_thread_opens_five_a_minute() {
        let (mut m, t) = (HashMap::new(), Instant::now());
        for _ in 0..MOST { assert!(spare(&mut m, "a", t)); }
        assert!(!spare(&mut m, "a", t)); assert!(spare(&mut m, "b", t)); assert!(spare(&mut m, "a", t + SPAN));
    }
    #[test] fn a_link_from_a_linked_machine_names_that_machine() {
        assert_eq!(through("ab", "backplane://thread/t1700000000-1").as_deref(), Some("backplane://thread/ab~t1700000000-1"));
        assert_eq!(through("ab", "backplane://file/p1/src/a.rs#L3-L9").as_deref(), Some("backplane://file/ab~p1/src/a.rs#L3-L9"));
        assert_eq!(through("ab", "backplane://room/r1700000000-1").as_deref(), Some("backplane://room/r1700000000-1"));
        assert_eq!(through("ab", "https://example.com/").as_deref(), Some("https://example.com/"));
        for no in ["backplane://settings/agents", "backplane://thread/cd~t1700000000-1", "/home/user/a.md", "javascript:x", "backplane://file/p1/..%2fx.md", "backplane://file/p1/a%5c..%5cx.md", "backplane://file/p1/a.exe", "backplane://file/p1"] { assert_eq!(through("ab", no), None, "{no}"); }
    }
    #[test] fn only_files_backplane_draws() { for y in ["a.md", "b/c.rs", "x.png", "m.kicad_pcb", "m.step"] { assert!(drawn(y), "{y}"); } for n in ["a.exe", "a.desktop", "a.AppImage", "a", "a.bat", "a.lnk"] { assert!(!drawn(n), "{n}"); } }
}
