//! Switching hubs: what the sidebar's switcher (screens/machines.rs) and the Hubs page of Settings do. Every decision (the order, what can be forgotten, what a
//! choice does) is `crate::hubs`'s; this draws it and carries it out. Switching keeps the choice, closes this window's socket by starting the client
//! again on the chosen hub (the way a new pairing already does), so nothing shown from the old hub is left.
use crate::{hubs::{self, Entry}, screens::settings::{Btn, Row}, Backplane};
use gpui::*;

/// `hub:menu`, `hub:add`, `hub:use:<key>`, `hub:forget:<key>`: the actions the picker, the page and a script name.
#[derive(Debug, PartialEq, Clone)]
pub enum Act { Menu, Add, Use(String), Forget(String) }
pub fn parse(action: &str) -> Option<Act> {
    let a = action.strip_prefix("hub:")?;
    match a { "menu" => Some(Act::Menu), "add" => Some(Act::Add), _ => a.strip_prefix("use:").map(|k| Act::Use(k.into())).or_else(|| a.strip_prefix("forget:").map(|k| Act::Forget(k.into()))) }
}
fn note(what: &str, text: &str) { eprintln!("GPUI_LOG {}", serde_json::json!({"hub": what, "text": text})); }
/// Resolve the active hub from `list` to `(ws_url, token_file, paired)` for in-process switching.
/// Returns `None` if switching to the local hub and no local token file exists yet (so `restart` can launch it).
pub fn resolve_target(list: &[hubs::Hub]) -> Option<(String, std::path::PathBuf, bool)> {
    resolve_target_with(
        list,
        |k| hubs::credential_saved(k).filter(|p| p.is_file()),
        || crate::plat::user_home().map(|h| std::path::PathBuf::from(h).join(".backplane-gpui/token")).filter(|p| p.is_file()),
    )
}
fn resolve_target_with(
    list: &[hubs::Hub],
    cred_for: impl Fn(&str) -> Option<std::path::PathBuf>,
    default_local_token: impl Fn() -> Option<std::path::PathBuf>,
) -> Option<(String, std::path::PathBuf, bool)> {
    match hubs::target(list, |k| cred_for(k).is_some()) {
        hubs::Target::Remote { key, ws } => Some((ws, cred_for(&key)?, true)),
        hubs::Target::Local => {
            if let Some((origin, token)) = hubs::local_target(list) {
                return Some((crate::pairing::ws_of(&origin), token, false));
            }
            let token = default_local_token()?;
            Some(("ws://127.0.0.1:3799".into(), token, false))
        }
    }
}
/// The client failed over to the home hub (`home`: its key), or came back to the chosen one: from here on the window uses that hub's files and
/// addresses, as after a choice of the person. The worker sends nothing to the hub before it has the answer, `Command::Moved`.
pub fn moved(this: &mut Backplane, home: Option<String>, ws: String, token_file: std::path::PathBuf, paired: bool, cx: &mut Context<Backplane>) {
    let chosen = this.hubs.first().map(|h| h.key.clone()).unwrap_or_default();
    let prev = this.screens.offers.on_home.take().unwrap_or_else(|| chosen.clone());
    let new = home.clone().unwrap_or(chosen);
    this.screens.offers.on_home = home;
    use_hub(this, &prev, &new, &ws, &token_file, paired, cx);
    // The worker empties the channel while it waits, so a full one has room in a moment.
    if let Err(e) = this.tx.try_send(crate::hub::Command::Moved) {
        let (tx, answer) = (this.tx.clone(), e.into_inner());
        cx.background_executor().spawn(async move { let _ = tx.send(answer).await; }).detach();
    }
    cx.notify();
}
/// Everything the window keeps for one hub (`prev`) is written and left, and `new`'s is opened: messages not sent yet, drafts, the saved place, the
/// addresses of uploads and pictures. One step for the person's own switch and for the failover, so neither can forget a part.
fn use_hub(this: &mut Backplane, prev: &str, new_key: &str, ws: &str, token_file: &std::path::Path, paired: bool, cx: &mut Context<Backplane>) {
    if !prev.is_empty() && this.data.is_object() {
        let mut previous = this.data.take();
        if let Some(thread) = previous.get_mut("thread") {
            super::history::release_pages(thread);
        }
        this.screens.offers.hub_cache.keep_snapshot(prev.to_string(), previous, 2 << 20);
    }
    this.thread_cache = Default::default();
    // what the box holds right now, also when its last letter is not in the drafts yet
    if this.project_page.is_none() && !this.selected.is_empty() {
        let text = this.input.read(cx).content.to_string();
        this.screens.drafts.set(&this.selected, if text.trim().is_empty() { "" } else { &text });
    }
    this.screens.drafts.flush();
    this.screens.unsent_rooms.flush();
    // Retarget every per-hub HTTP target, credential-beside file, and watcher so attachments,
    // images, improvements, drafts, place and hubbar all follow the new hub (no leak to the old hub).
    let new_target = crate::screens::attach::Target::from(ws, token_file);
    let drafts_path = crate::screens::place::beside_credential(token_file, "gpui-drafts.json");
    let saved_drafts = crate::screens::drafts::load(&drafts_path);
    // The previous socket can already have a page reply in the UI queue.
    this.screens.files.pdf.disconnect();
    this.screens.attacher.show("");
    this.screens.attacher = super::attach::Attacher::new(new_target.clone());
    this.screens.images = Default::default();
    crate::screens::place::retarget(token_file);
    this.screens.drafts.retarget(drafts_path.clone(), saved_drafts.clone());
    this.drafts = saved_drafts;
    this.screens.imp.retarget(&drafts_path, new_target.clone());
    this.screens.unsent = crate::screens::unsent::Unsent::open(drafts_path.with_file_name("gpui-unsent.json"));
    this.screens.unsent_rooms = crate::screens::unsent::Unsent::open_rooms(drafts_path.with_file_name("gpui-unsent-rooms.json"));
    crate::screens::hubbar::watch(cx, new_target, token_file);
    this.paired = paired;
    this.screens.elsewhere = hubs::elsewhere(ws);
    this.hub_upd_ready = false;
    this.screens.hubbar.snapshot = false;
    this.error.clear();
    this.note.clear();
    super::sound::reset();
    if let Some(cached) = this.screens.offers.hub_cache.take(new_key) {
        this.data = cached;
        this.selected = super::attach::raw_id(this.data["thread"]["id"].as_str().unwrap_or("")).to_string();
        this.ui_epoch += 1;
    } else {
        this.data = serde_json::Value::Null;
        this.selected.clear();
    }
    // The box shows this hub's draft: the words in it were for the other hub's thread, whose file has them. (Over a project's page they are the page's.)
    if this.project_page.is_none() {
        let draft = this.drafts.get(&this.selected).cloned().unwrap_or_default();
        this.screens.pending_draft = None;
        this.input.update(cx, |i, cx| i.set(draft, cx));
    }
    /* i18n-ok: connection status, compared with Connected; drawn through trs */ this.status = "Connecting…".into();
}
/// Switch to the first hub in `this.hubs` in-process (zero OS relaunch) with 0 ms cached paint when
/// returning to a previously visited hub; falls back to `restart` only when a local hub must be launched.
fn switch_hub(this: &mut Backplane, prev_key: &str, cx: &mut Context<Backplane>) {
    if this.pair.is_none() {
        if let Some((ws, token_file, paired)) = resolve_target(&this.hubs) {
            let new_key = this.hubs.first().map(|h| h.key.clone()).unwrap_or_default();
            let prev = this.screens.offers.on_home.take().unwrap_or_else(|| prev_key.to_string()); // what is on show is the home hub's while it is in use
            // The panes are only for a choice of the person: on a failover the editors and web pages stay as they are.
            crate::viewers::kicad_pane::release_all();
            this.screens.browser = None;
            this.screens.browser_kept.clear();
            this.screens.browser_tabs.clear();
            this.screens.browser_drive.clear();
            this.screens.browser_teach.clear();
            use_hub(this, &prev, &new_key, &ws, &token_file, paired, cx);
            if crate::selfupdate::switch_hub(paired && !hubs::is_loopback(&ws), &new_key) {
                this.ensure_app_updates(cx);
            }
            note("switch", &new_key);
            let _ = this.tx.try_send(crate::hub::Command::SwitchHub(ws, token_file, paired));
            cx.notify();
            return;
        }
    }
    restart(this, cx);
}
/// Start again on the saved list, whose first hub is the one to connect to. Returns only when that failed.
fn restart(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let me = cx.entity().downgrade();
    if !crate::closing::free(cx, move |cx| { let _ = me.update(cx, |this, cx| restart(this, cx)); }) { this.status = crate::i18n::trs("Restart Backplane to use the other hub."); cx.notify(); return }
    note("restart", this.hubs.first().map_or("", |h| h.key.as_str()));
    let e = crate::pairing::relaunch();
    this.status = crate::i18n::tf("gpui.could.not.restart", &[("why", e.to_string().into())]); cx.notify();
}
pub fn act(this: &mut Backplane, a: Act, cx: &mut Context<Backplane>) {
    match a {
        Act::Menu => { this.hub_menu = !this.hub_menu; this.screens.offers.forget_arm = None; cx.notify(); }
        Act::Add => crate::screens::pair::add(this, cx),
        Act::Use(k) => {
            this.hub_menu = false;
            let prev = this.hubs.first().map(|h| h.key.clone()).unwrap_or_default();
            match hubs::use_saved(&k) {
                Ok(Some(list)) => { this.hubs = list; note("use", &k); switch_hub(this, &prev, cx) }
                Ok(None) => cx.notify(),
                Err(_) => { this.status = crate::i18n::trs("The choice could not be saved here."); cx.notify() }
            }
        }
        Act::Forget(k) => {
            this.screens.offers.hub_cache.take(&k);
            match hubs::forget_saved(&k) {
                Ok(Some((list, moved))) => { this.hubs = list; note("forget", &k); if moved { switch_hub(this, "", cx) } else { cx.notify() } }
                Ok(None) => cx.notify(),
                Err(_) => { this.status = crate::i18n::trs("The hub could not be forgotten here."); cx.notify() }
            }
        }
    }
}

// ---- the home hub's offer (docs/pairing.md, Home hub): seen in info `hub.offer`, carried out with no dialog, reported with hub.offer.done ----

/// The tags of hub.offer.take's and hub.offer.done's answers.
pub const TAKE: u64 = 0x0f_0ff3_0001;
pub const DONE: u64 = 0x0f_0ff3_0002;
/// How often an offer is tried before it is reported failed, and the wait before each try again.
const TRIES: u32 = 3;
fn backoff(tried: u32) -> std::time::Duration { std::time::Duration::from_secs(2u64 << tried.min(4)) }
#[derive(Default)]
pub struct Offers {
    /// the offer being carried out, and how many times it was tried
    pub doing: Option<(hubs::Offer, u32)>,
    /// offers answered with hub.offer.done this run
    pub done: Vec<String>,
    /// the home hub's key while the connection failed over to it
    pub on_home: Option<String>,
    /// the picker's Forget pressed once on this hub: a second press forgets it
    pub forget_arm: Option<String>,
    /// last rendered picture per hub key, so switching back to a hub paints at 0 ms while reconnecting
    hub_cache: crate::ThreadCache,
}
/// The device token this client holds for the hub in use: a paired hub's credential; None on this computer's own hub (its home token: the client takes a link).
fn token_in_use(this: &Backplane) -> Option<String> {
    let h = this.hubs.first().filter(|h| !h.is_local())?;
    if this.screens.elsewhere.as_ref().map_or(false, |e| !h.key.starts_with(&e.1)) { return None }
    hubs::credential_saved(&h.key).and_then(|p| std::fs::read_to_string(p).ok()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}
/// The hub's offer, as it comes (at connect and on change): what it asks is decided by `hubs::plan`, and done here without a word to the person.
pub fn offered(this: &mut Backplane, text: &str, cx: &mut Context<Backplane>) {
    if this.screens.offers.on_home.is_some() || this.screens.offers.doing.is_some() { return } // only the hub in use offers; one at a time
    let Some(o) = hubs::offer(text) else { return };
    let token = token_in_use(this);
    let p = hubs::plan(text, &this.hubs, token.as_deref(), &this.screens.offers.done, |h| Some(h.key.clone()));
    note("offer", &format!("{} {:?}", o.url, std::mem::discriminant(&p)));
    match p {
        hubs::Plan::None => {}
        hubs::Plan::Known(k) => {
            if o.why == "home" { if let Ok(Some(l)) = hubs::home_saved(&k) { this.hubs = l; note("home", &k); } }
            done(this, &o.id, true);
            cx.notify();
        }
        hubs::Plan::Same { .. } => { let t = token.unwrap_or_default(); this.screens.offers.doing = Some((o.clone(), 0)); same(o, t, 0, cx) }
        hubs::Plan::Take(_) => { this.screens.offers.doing = Some((o.clone(), 0)); take(this, &o) }
    }
}
fn take(this: &mut Backplane, o: &hubs::Offer) { let _ = this.tx.try_send(crate::hub::Command::Ask("hub.offer.take".into(), serde_json::json!({"id": o.id}), TAKE)); }
fn done(this: &mut Backplane, id: &str, ok: bool) {
    this.screens.offers.doing = None;
    if !this.screens.offers.done.iter().any(|d| d == id) { this.screens.offers.done.push(id.to_string()) }
    note(if ok { "offer-done" } else { "offer-failed" }, id);
    let _ = this.tx.try_send(crate::hub::Command::Ask("hub.offer.done".into(), serde_json::json!({"id": id, "ok": ok}), DONE));
}
/// The same device token at the offered hub: kept once that hub takes it.
fn same(o: hubs::Offer, token: String, tried: u32, cx: &mut Context<Backplane>) {
    cx.spawn(async move |weak, cx| {
        if tried > 0 { cx.background_executor().timer(backoff(tried)).await; }
        let (url, t, home) = (o.url.clone(), token.clone(), o.why == "home");
        let r = cx.background_executor().spawn(async move { crate::pairing::takes(&url, &t)?; hubs::add_saved(&url, &t, home).map_err(|e| e.to_string()) }).await;
        let _ = weak.update(cx, |this, cx| finish(this, o, r, Some(token), tried, cx));
    }).detach();
}
/// The link hub.offer.take answered, redeemed as a scanned code is (pairing::exchange), kept without switching.
fn redeem(o: hubs::Offer, link: String, tried: u32, cx: &mut Context<Backplane>) {
    cx.spawn(async move |weak, cx| {
        let home = o.why == "home";
        let r = cx.background_executor().spawn(async move {
            /* i18n-ok: logged, never shown */ let i = crate::pairing::invitation(&link).ok_or_else(|| "not a pairing link".to_string())?;
            let (at, t) = crate::pairing::exchange(&i, &crate::pairing::name())?;
            hubs::add_saved(&at, &t, home).map_err(|e| e.to_string())
        }).await;
        let _ = weak.update(cx, |this, cx| finish(this, o, r, None, tried, cx));
    }).detach();
}
/// One try's end: kept (done ok), or tried again later (a take asks for a new link: each is single-use), or after the last try reported failed.
fn finish(this: &mut Backplane, o: hubs::Offer, r: Result<Vec<hubs::Hub>, String>, token: Option<String>, tried: u32, cx: &mut Context<Backplane>) {
    match r {
        Ok(l) => { this.hubs = l; note("added", &o.url); done(this, &o.id, true) }
        Err(e) if tried + 1 < TRIES => {
            note("offer-retry", &e);
            this.screens.offers.doing = Some((o.clone(), tried + 1));
            match token {
                Some(t) => same(o, t, tried + 1, cx),
                None => cx.spawn(async move |weak, cx| { cx.background_executor().timer(backoff(tried + 1)).await; let _ = weak.update(cx, |this, _| take(this, &o)); }).detach(),
            }
        }
        Err(e) => { note("offer-error", &e); done(this, &o.id, false) }
    }
    cx.notify();
}
/// hub.offer.take's and hub.offer.done's answers; false for any other.
pub fn answered(this: &mut Backplane, tag: u64, reply: &serde_json::Value, cx: &mut Context<Backplane>) -> bool {
    match tag {
        DONE => true,
        TAKE => {
            let Some((o, tried)) = this.screens.offers.doing.clone() else { return true };
            match reply["result"]["link"].as_str().filter(|_| reply["ok"] == true) {
                Some(link) => redeem(o, link.to_string(), tried, cx),
                None => finish(this, o, Err(crate::hub::rpc_error(reply)), None, tried, cx),
            }
            true
        }
        _ => false,
    }
}

/// The Hubs page of Settings.
pub fn rows(list: &[hubs::Hub]) -> Vec<Row> { rows_on(list, None) }
/// The page with the hub connected to now (`on_home`: the home's key while the client failed over to it).
pub fn rows_on(list: &[hubs::Hub], on_home: Option<&str>) -> Vec<Row> {
    let b = |label: &str, action: String, on: bool| Btn { label: label.into(), action, value: String::new(), on };
    let mut out: Vec<Row> = entries_rows(&hubs::entries_on(list, on_home));
    /* i18n-ok: settings rows, drawn through trs by row_el */ out.push(Row { label: "Add a hub".into(), note: "Pair this device with a hub on another machine.".into(), buttons: vec![b("Add a hub", "hub:add".into(), false)], fields: vec![], qr: vec![], qrnote: String::new(), local: true, tone: String::new(), ..Default::default() });
    out
}
fn entries_rows(es: &[Entry]) -> Vec<Row> {
    es.iter().map(|e| {
        let mut buttons = vec![];
        /* i18n-ok: settings rows, drawn through trs by row_el */ if e.on { buttons.push(Btn { label: "In use".into(), action: String::new(), value: String::new(), on: true }) } else { buttons.push(Btn { label: "Use".into(), action: format!("hub:use:{}", e.key), value: String::new(), on: false }) }
        /* i18n-ok: settings rows, drawn through trs by row_el */ if e.can_forget { buttons.push(Btn { label: "Forget".into(), action: format!("hub:forget:{}", e.key), value: String::new(), on: false }) }
        /* i18n-ok: settings rows, drawn through trs by row_el */ Row { label: e.label.clone(), note: note_of(e).into(), buttons, fields: vec![], qr: vec![], qrnote: String::new(), local: true, tone: String::new(), ..Default::default() }
    }).collect()
}

/* i18n-ok: settings notes, drawn through trs by row_el */
fn note_of(e: &Entry) -> &'static str {
    match (e.key == hubs::LOCAL, e.home, e.on && !e.in_use, e.in_use && !e.on) {
        /* i18n-ok: a note, drawn through trs */ (_, true, true, _) => "Home hub. In use while the hub you chose cannot be reached.",
        /* i18n-ok: a note, drawn through trs */ (_, true, _, _) => "Home hub. Used when the hub in use cannot be reached.",
        /* i18n-ok: a note, drawn through trs */ (_, _, _, true) => "Cannot be reached: the home hub is in use until it answers.",
        /* i18n-ok: a note, drawn through trs */ (true, ..) => "The hub on this computer.",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn resolve_target_picks_paired_remote_or_local_without_relaunch() {
        let remote = hubs::Hub::remote("https://box.ts.net:8451");
        let list = vec![remote.clone(), hubs::Hub::local()];
        let cred = std::path::PathBuf::from("/tmp/box.token");
        let got = resolve_target_with(&list, |k| (k == remote.key).then(|| cred.clone()), || None);
        assert_eq!(got, Some(("wss://box.ts.net:8451".into(), cred, true)));
        // Missing remote credential falls back to local; without local token returns None (triggers restart to launch local hub)
        assert_eq!(resolve_target_with(&list, |_| None, || None), None);
        let local_tok = std::path::PathBuf::from("/tmp/local.token");
        assert_eq!(resolve_target_with(&[hubs::Hub::local()], |_| None, || Some(local_tok.clone())), Some(("ws://127.0.0.1:3799".into(), local_tok, false)));
    }
}
