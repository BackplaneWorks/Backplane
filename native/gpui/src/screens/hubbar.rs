//! Restart hub: a strip at the top of the window when the hub needs the person (safe mode, a part not running, a build gone back, no answer), and the commands in the palette.
//! It asks the hub over plain HTTP, on its own, never through the socket or a view, so it works when those are what broke. What it offers comes from the hub or its guard (`/hub/status`,
//! docs/HUB-RESILIENCE.md). With no answer at all, a window on the hub's machine leaves the guard a request in `<home>/guard/`, beside the token file.
use super::attach::Target;
use crate::{theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{io::{Read, Write}, net::{TcpStream, ToSocketAddrs}, path::{Path, PathBuf}, time::{Duration, Instant}};

/// How often the hub is asked while it answers, and while it does not.
const WELL: Duration = Duration::from_secs(10);
const ILL: Duration = Duration::from_secs(3);
/// How long the confirming click stays asked for.
pub const CONFIRM: Duration = Duration::from_secs(6);
/// Unanswered asks before the strip says so: a hub restarting for a new build is gone for a moment.
const PATIENCE: u32 = 3;
/* i18n-ok: English, compared and tested; strip draws it through trs */ const NO_ANSWER: &str = "The hub is not answering";

#[derive(Clone, Debug, PartialEq)]
pub struct Act { pub id: String, pub label: String }
#[derive(Clone, Debug, PartialEq)]
pub struct Bar { pub text: String, pub tone: String, pub acts: Vec<Act> }

#[derive(Default)]
pub struct State {
    /// HTTP and the socket hello can both succeed before a usable view arrives.
    pub snapshot: bool,
    pub starting: bool,
    /** the hub said it is restarting (`hub.restarting`): its words, and when */ pub restarting: Option<(String, Instant)>, pub ever: bool, pub well: bool, pub bar: Option<Bar>, pub said: String, pub confirm: Option<(String, Instant)>, pub target: Option<Target>, pub guard: Option<PathBuf>, pub epoch: u64 }

/* i18n-ok: English, compared and tested; strip draws it through trs */ fn restart() -> Act { Act { id: "restart".into(), label: "Restart hub".into() } }
fn acts(v: &Value) -> Vec<Act> { v.as_array().into_iter().flatten().filter_map(|a| Some(Act { id: a["id"].as_str()?.into(), label: a["label"].as_str()?.into() })).collect() }
fn or_restart(a: Vec<Act>) -> Vec<Act> { if a.is_empty() { vec![restart()] } else { a } }

/// The window's socket to the hub: `live` while it is Connected, `ever` once it has been (or `/healthz` has answered) since the window opened.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sock { pub live: bool, pub ever: bool }
/// What the strip shows, from `/healthz` and `/hub/status` (None: no answer), after `misses` unanswered asks in a row. None: nothing to say.
/// A hub whose socket is Connected is answering, whatever its HTTP side says; before the first connection the window says "Connecting…" itself, so the strip waits twice as long.
pub fn bar_of(health: Option<&Value>, status: Option<&Value>, misses: u32, sock: Sock) -> Option<Bar> {
    let patience = if sock.ever { PATIENCE } else { 2 * PATIENCE };
    let Some(h) = health else { return (!sock.live && misses >= patience).then(|| Bar { text: NO_ANSWER.into(), tone: "bad".into(), acts: vec![restart()] }) };
    let guard = status.map_or(&Value::Null, |s| &s["guard"]);
    match h["status"].as_str().unwrap_or("") {
        "starting" => Some(Bar { text: match h["phase"].as_str() {
            Some("step:bots") => crate::i18n::t("gpui.startup.bots"),
            Some("store indexed" | "step:agents" | "step:commands") => crate::i18n::t("gpui.startup.workspace"),
            Some(p) if !p.is_empty() => crate::i18n::tf("gpui.hubbar.starting.phase", &[("phase", p.into())]),
            _ => crate::i18n::t("gpui.the.hub.is.starting") }, tone: "info".into(), acts: vec![] }),
        /* i18n-ok: English, compared and tested; strip draws it through trs */ "down" => Some(Bar { text: guard["text"].as_str().filter(|t| !t.is_empty()).map_or_else(|| format!("The hub is down: {}", h["why"].as_str().unwrap_or("")), str::to_string), tone: "bad".into(), acts: or_restart(acts(&guard["actions"])) }),
        /* i18n-ok: English, compared and tested; strip draws it through trs */ "hung" => Some(Bar { text: format!("The hub is stuck in {}", h["hung"].as_array().map_or(String::new(), |a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))), tone: "bad".into(), acts: or_restart(acts(&guard["actions"])) }),
        _ => {
            let n = status.map_or(&Value::Null, |s| &s["notice"]);
            let t = n["text"].as_str().unwrap_or("");
            (!t.is_empty()).then(|| Bar { text: t.to_string(), tone: n["tone"].as_str().unwrap_or("info").to_string(), acts: acts(&n["actions"]) })
        }
    }
}

/// A confirmed outage still has no workspace to show on the first connection.
/// After a real snapshot an unexpected disconnect keeps the last view and draft.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Workspace { Starting, Restarting, Unavailable, Loaded }

impl State {
    pub fn workspace(&self, relaunching: bool, now: Instant) -> Workspace {
        if self.bar.as_ref().is_some_and(|b| b.tone == "bad") && !self.snapshot {
            Workspace::Unavailable
        } else if relaunching || restart_bar(self.restarting.as_ref(), false, now).is_some() {
            Workspace::Restarting
        } else if !self.snapshot || self.starting {
            Workspace::Starting
        } else {
            Workspace::Loaded
        }
    }
}

/// One request, over TLS when the hub is (a hub behind `tailscale serve`: plain HTTP to it never answers): (status, body), None when nothing answered.
fn call(t: &Target, method: &str, path: &str, token: &str, body: &str) -> Option<(u16, String)> {
    let addr = t.addr.as_str();
    let a = addr.to_socket_addrs().ok()?.next()?; let d = Duration::from_secs(5);
    let tcp = TcpStream::connect_timeout(&a, d).ok()?; tcp.set_read_timeout(Some(d)).ok()?; tcp.set_write_timeout(Some(d)).ok()?;
    let mut s = crate::pairing::wrap(addr, tcp, t.tls).ok()?;
    /* i18n-ok: HTTP */ s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).ok()?;
    let mut out = Vec::new(); let _ = s.take(1 << 20).read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out);
    Some((text.split_whitespace().nth(1)?.parse().ok()?, text.split_once("\r\n\r\n").map_or(String::new(), |x| x.1.to_string())))
}
fn ask(t: &Target) -> (Option<Value>, Option<Value>) {
    let parse = |r: Option<(u16, String)>| r.and_then(|(_, b)| serde_json::from_str::<Value>(&b).ok());
    /* i18n-ok: HTTP */ let h = parse(call(t, "GET", "/healthz", "", ""));
    /* i18n-ok: HTTP */ let s = if h.is_some() { call(t, "GET", "/hub/status", &t.token, "").filter(|r| r.0 == 200).and_then(|r| serde_json::from_str(&r.1).ok()) } else { None };
    (h, s)
}
/// The request a window on the hub's machine leaves the guard when nothing answers on the network: whole, and renamed into place.
pub fn leave_request(dir: &Path, action: &str) -> std::io::Result<()> {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let tmp = dir.join(format!(".request.{}", std::process::id()));
    std::fs::write(&tmp, json!({"id": format!("w{at}-{}", std::process::id()), "action": action, "build": "", "from": "local", "at": at}).to_string())?;
    std::fs::rename(&tmp, dir.join("request"))
}
/// Do it, and say how it went.
fn send(t: Option<&Target>, guard: Option<&Path>, action: &str) -> String {
    if let Some(t) = t {
        /* i18n-ok: HTTP */ if let Some((code, b)) = call(t, "POST", "/hub/control", &t.token, &json!({"action": action}).to_string()) {
            let said = serde_json::from_str::<Value>(&b).ok().and_then(|v| v["text"].as_str().map(str::to_string)).unwrap_or_default();
            /* i18n-ok: English, compared and tested; strip draws it through trs */ return if said.is_empty() { format!("The hub said {code}") } else { said };
        }
    }
    /* i18n-ok: English, compared and tested; strip draws it through trs */ match guard.filter(|g| g.is_dir()).map(|g| leave_request(g, action)) { Some(Ok(())) => "Asked the guard on this machine".into(), _ => "The hub's machine cannot be reached".into() }
}

/// Look now and then. The window is redrawn only when what it shows changes.
/// Calling `watch` again after an in-process hub switch bumps `gen` so the previous watcher stops cleanly.
pub fn watch(cx: &mut Context<Backplane>, target: Option<Target>, token_file: &Path) {
    let guard = token_file.parent().map(|h| h.join("guard"));
    let Some(t) = target.clone() else { return };
    cx.spawn(async move |weak, cx| {
        let mut misses = 0u32;
        let Ok(my_epoch) = weak.update(cx, |this, _| {
            let b = &mut this.screens.hubbar;
            b.epoch = b.epoch.wrapping_add(1);
            b.starting = false; b.restarting = None; b.ever = false; b.well = false; b.bar = None; b.said.clear(); b.confirm = None;
            b.target = target; b.guard = guard;
            b.epoch
        }) else { return };
        loop {
            let t2 = t.clone();
            let (h, s) = cx.background_executor().spawn(async move { ask(&t2) }).await;
            misses = if h.is_some() { 0 } else { misses + 1 };
            let keep = weak.update(cx, |this, cx| {
                if this.screens.hubbar.epoch != my_epoch { return false; }
                let live = this.status == "Connected";
                let b = &mut this.screens.hubbar; b.ever |= live || h.is_some();
                let starting = h.as_ref().is_some_and(|h| h["status"] == "starting");
                // A slow HTTP probe can race the first picture.
                if starting && !live { b.snapshot = false; }
                b.starting = starting && !live;
                let now = restart_bar(b.restarting.as_ref(), live, Instant::now()).or_else(|| {
                    if live && starting { None } else { bar_of(h.as_ref(), s.as_ref(), misses, Sock { live, ever: b.ever }) }
                });
                b.well = now.is_none() && (h.is_some() || live); let stale = b.confirm.as_ref().map_or(false, |c| c.1.elapsed() > CONFIRM);
                if stale { b.confirm = None; }
                if b.bar != now || stale { if now.is_none() { b.said.clear(); } b.bar = now; cx.notify(); }
                true
            }).unwrap_or(false);
            if !keep { break; }
            let well = weak.update(cx, |this, _| this.screens.hubbar.epoch == my_epoch && this.screens.hubbar.well).unwrap_or(false);
            cx.background_executor().timer(if well { WELL } else { ILL }).await;
        }
    }).detach();
}

/// The strip as this window says it. No answer from a hub on another machine (`far`: its short name) is most often this computer's own line: the strip
/// says that, and that the window goes on by itself, and offers no restart, which would not get there. What a hub says of itself stays as it is.
fn said_of(bar: Option<&Bar>, far: Option<&str>) -> Option<Bar> {
    match (bar?, far) {
        (b, Some(machine)) if b.text == NO_ANSWER => Some(Bar { text: crate::i18n::tf("gpui.hubbar.far.away", &[("machine", machine.into())]), acts: vec![], ..b.clone() }),
        (b, _) => Some(b.clone()),
    }
}
/// The strip: the words, the hub's actions, and the confirming click. Shown when there is something to say, or a palette command asks to be sure.
/// `far`: the short name of the hub's machine when it is not this computer.
pub fn strip(cx: &mut Context<Backplane>, s: &State, far: Option<&str>, light: bool) -> Option<AnyElement> {
    let bar = said_of(s.bar.as_ref(), far);
    let (bar, asked) = (bar.as_ref(), s.confirm.as_ref().map(|c| c.0.clone()));
    if bar.is_none() && asked.is_none() && s.said.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let hue = match bar.map_or("info", |b| b.tone.as_str()) { "bad" => c("bad"), "warn" => c("warn"), _ => c("accent") };
    let text = if s.said.is_empty() { bar.map_or(String::new(), |b| b.text.clone()) } else { s.said.clone() };
    let mut acts = bar.map_or(vec![], |b| b.acts.clone());
    if let Some(a) = &asked { if !acts.iter().any(|x| x.id == *a) { acts.push(Act { id: a.clone(), label: label_of(a).into() }); } }
    let mut row = div().flex().items_center().gap_1();
    for a in acts {
        let sure = asked.as_deref() == Some(a.id.as_str());
        let (id, label) = (a.id.clone(), if sure { crate::i18n::tf("gpui.hubbar.click.again", &[("label", crate::i18n::trs(&a.label).into())]) } else { crate::i18n::trs(&a.label) });
        row = row.child(div().id(SharedString::from(format!("hub-{id}"))).px_2().h(px(16.)).flex().items_center().cursor_pointer().text_size(crate::scale::tpx(11.)).font_weight(FontWeight::BOLD)
            .bg(if sure { c("bad") } else { c("raise") }).text_color(if sure { c("on-accent") } else { c("text") }).child(label)
            .on_click(cx.listener(move |this, _, _, cx| { this.hub_click(&id, cx); })));
    }
    Some(div().h(crate::scale::tpx(22.)).flex_shrink_0().flex().items_center().justify_between().px_3().bg(c("raise")).border_b_1().border_color(hue)
        .child(div().text_size(crate::scale::tpx(11.)).text_color(c("text")).overflow_hidden().child(crate::i18n::trs(&text))).child(row).into_any_element())
}

/// How long a restart the hub announced stands for its absence; past it the window says what it says of any hub that does not answer.
pub const RESTART_FOR: Duration = Duration::from_secs(300);
/// The strip while the hub is away after it said it was restarting (docs/PHONE-DATA.md, Restarts): its words, calm, nothing to press.
pub fn restart_bar(r: Option<&(String, Instant)>, live: bool, now: Instant) -> Option<Bar> {
    let (text, at) = r?; (!live && !text.is_empty() && now.saturating_duration_since(*at) < RESTART_FOR).then(|| Bar { text: text.clone(), tone: "info".into(), acts: vec![] })
}
/// The hub said it is going: the strip says so at once.
pub fn restarting(s: &mut State, text: &str) { s.restarting = Some((text.to_string(), Instant::now())); s.said.clear(); s.bar = restart_bar(s.restarting.as_ref(), false, Instant::now()); }
/// The socket came up: the hub answers, so a strip that said it did not goes at once (the next ask decides anything else).
pub fn connected(s: &mut State) -> bool { s.ever = true; let starting = std::mem::take(&mut s.starting); let was = s.restarting.take().map(|r| r.0); if s.bar.as_ref().map_or(false, |b| starting || b.text == NO_ANSWER || (b.acts.is_empty() && Some(&b.text) == was.as_ref())) { s.bar = None; s.said.clear(); true } else { false } }

/* i18n-ok: English, compared and tested; strip draws it through trs */ pub fn label_of(action: &str) -> &'static str { match action { "safe" => "Restart in safe mode", "rollback" => "Roll back hub", _ => "Restart hub" } }

impl Backplane {
    pub(crate) fn workspace(&self) -> Workspace {
        let relaunching = self.screens.devbar.as_ref().is_some_and(|b| b.phase == "relaunching");
        self.screens.hubbar.workspace(relaunching, Instant::now())
    }

    /// The first click asks to be sure; the second, within CONFIRM, does it. The palette's commands come through here too.
    pub(crate) fn hub_click(&mut self, action: &str, cx: &mut Context<Self>) {
        let b = &mut self.screens.hubbar;
        if b.confirm.as_ref().is_some_and(|(a,t)| a == action && super::confirm::early(*t)) { return }
        match b.confirm.take() {
            Some((a, t)) if a == action && t.elapsed() <= CONFIRM => {
                let (t, g, a) = (b.target.clone(), b.guard.clone(), a.clone());
                /* i18n-ok: English, compared and tested; strip draws it through trs */ b.said = "Asking…".into();
                cx.spawn(async move |weak, cx| {
                    let said = cx.background_executor().spawn(async move { send(t.as_ref(), g.as_deref(), &a) }).await;
                    let _ = weak.update(cx, |this, cx| { this.screens.hubbar.said = said; cx.notify(); });
                }).detach();
            }
            _ => { b.said.clear(); b.confirm = Some((action.to_string(), Instant::now())); }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    #[test] fn only_this_computers_hub_offers_a_restart_when_it_does_not_answer() {
        let silent = bar_of(None, None, 9, UP);
        assert_eq!(said_of(silent.as_ref(), None), silent, "this computer's hub: as always, with Restart hub");
        let far = said_of(silent.as_ref(), Some("desktop")).unwrap();
        assert!(far.acts.is_empty() && far.text.contains("desktop") && far.text != NO_ANSWER, "{far:?}");
        // a far hub that answers and says it is stuck can be restarted from here
        let stuck = bar_of(Some(&json!({"status":"hung", "hung":["store"]})), None, 0, UP);
        assert!(!stuck.as_ref().unwrap().acts.is_empty()); assert_eq!(said_of(stuck.as_ref(), Some("desktop")), stuck);
        assert_eq!(said_of(None, Some("desktop")), None);
    }
    #[test] fn workspace_waits_for_a_picture_and_keeps_real_disconnects_visible() {
        let mut s = State::default();
        let now = Instant::now();
        assert_eq!(s.workspace(false, now), Workspace::Starting);
        connected(&mut s);
        assert_eq!(s.workspace(false, now), Workspace::Starting);
        s.bar = bar_of(None, None, 9, UP);
        assert_eq!(s.workspace(false, now), Workspace::Unavailable);
        s.bar = bar_of(Some(&json!({"status":"starting", "phase":"step:bots"})), None, 0, UP);
        s.starting = true;
        s.snapshot = true;
        assert_eq!(s.workspace(false, now), Workspace::Starting);
        connected(&mut s);
        assert!(s.bar.is_none());
        assert_eq!(s.workspace(false, now), Workspace::Loaded);
        assert_eq!(s.workspace(true, now), Workspace::Restarting);
        restarting(&mut s, "restart");
        assert_eq!(s.workspace(false, now), Workspace::Restarting);
        assert_eq!(s.workspace(false, now + RESTART_FOR + WELL), Workspace::Loaded);
        connected(&mut s);
        s.bar = bar_of(None, None, 9, UP);
        assert_eq!(s.workspace(false, now), Workspace::Loaded);
    }
    const UP: Sock = Sock { live: false, ever: true };
    #[test] fn an_announced_restart_is_said_calmly_until_the_hub_is_back() {
        let t0 = Instant::now(); let r = ("Restarting Backplane… (new build 2c25023cc9)".to_string(), t0);
        let b = restart_bar(Some(&r), false, t0 + Duration::from_secs(20)).unwrap(); assert_eq!((b.tone.as_str(), b.acts.len()), ("info", 0)); assert_eq!(b.text, r.0);
        assert_eq!(restart_bar(Some(&r), true, t0), None, "connected: nothing to say");
        assert_eq!(restart_bar(Some(&r), false, t0 + RESTART_FOR), None, "too long: the usual no-answer strip");
        assert_eq!(restart_bar(None, false, t0), None, "a drop with no word first keeps the usual look");
        let mut s = State::default(); restarting(&mut s, &r.0); assert_eq!(s.bar.as_ref().map(|b| b.text.as_str()), Some(r.0.as_str()));
        assert!(connected(&mut s) && s.bar.is_none() && s.restarting.is_none(), "back: the strip goes at once");
    }
    #[test] fn a_request_for_the_guard_lands_whole() {
        let d = crate::tmp::dir("hubbar");
        leave_request(&d, "restart").unwrap(); let v: Value = serde_json::from_str(&std::fs::read_to_string(d.join("request")).unwrap()).unwrap();
        assert_eq!((v["action"].as_str(), v["from"].as_str()), (Some("restart"), Some("local")));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "nothing left beside it");
    }
}
