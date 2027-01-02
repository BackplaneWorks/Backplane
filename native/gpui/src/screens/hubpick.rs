//! Switching hubs: what the sidebar's switcher (screens/machines.rs) and the Hubs page of Settings do. Every decision (the order, what can be forgotten, what a
//! choice does) is `crate::hubs`'s; this draws it and carries it out. Switching keeps the choice, closes this window's socket by starting the client
//! again on the chosen hub (the way a new pairing already does), so nothing shown from the old hub is left.
use crate::{hubs::{self, Entry}, screens::settings::{Btn, Row}, Backplane};
use gpui::*;
use std::path::{Path, PathBuf};

/// `hub:menu`, `hub:add`, `hub:use:<key>`, `hub:copy:<key>` (what waits for that hub), `hub:forget:<key>`: the actions the picker, the page and a script name.
#[derive(Debug, PartialEq, Clone)]
pub enum Act { Menu, Add, Use(String), Copy(String), Forget(String) }
pub fn parse(action: &str) -> Option<Act> {
    let a = action.strip_prefix("hub:")?;
    match a { "menu" => Some(Act::Menu), "add" => Some(Act::Add), _ => a.strip_prefix("use:").map(|k| Act::Use(k.into())).or_else(|| a.strip_prefix("copy:").map(|k| Act::Copy(k.into()))).or_else(|| a.strip_prefix("forget:").map(|k| Act::Forget(k.into()))) }
}

/// What waits for the hubs the window is not on, by the hub's key: messages it has not taken, posts, and the words left in its boxes. A hub that never
/// comes back would keep them out of sight: the Hubs page shows them under that hub, to be copied out. Read when the window comes to a hub.
#[derive(Default)]
struct Waits { credentials: std::collections::BTreeMap<String, PathBuf>, texts: Vec<(String, Vec<String>)> }
thread_local! { static WAITS: std::cell::RefCell<Waits> = std::cell::RefCell::default(); } // (the window's own thread draws and changes it)
/// The window is on `key` now, whose files are beside `credential`.
pub fn on_hub(list: &[hubs::Hub], key: &str, credential: &Path) {
    let known = WAITS.with(|w| { let mut w = w.borrow_mut(); w.credentials.insert(key.to_string(), credential.to_path_buf()); w.credentials.clone() });
    let of = |h: &hubs::Hub| known.get(&h.key).cloned().or_else(|| if h.is_local() { Some(PathBuf::from(&h.token_file)).filter(|p| !p.as_os_str().is_empty()) } else { hubs::credential_saved(&h.key) });
    let texts = list.iter().filter(|h| h.key != key).filter_map(|h| Some((h.key.clone(), waiting_in(&of(h)?)))).filter(|(_, texts)| !texts.is_empty()).collect();
    WAITS.with(|w| w.borrow_mut().texts = texts);
}
/// The window starts on the hub at `url`. Only the first of the list is the person's choice: a window started on another address touches no list.
pub fn at_start(url: &str, credential: &Path) {
    let list = hubs::load(); let Some(first) = list.first().filter(|h| hubs::address(h) == crate::pairing::host_port(url).0 && !credential.as_os_str().is_empty()) else { return };
    if let Some(folder) = hubs::folder() {
        let theirs: Vec<_> = list.iter().skip(1).filter(|h| !h.is_local()).filter_map(|h| Some((hubs::address(h), hubs::credential_saved(&h.key)?))).collect();
        super::unsent::to_their_hubs(&folder, &theirs, credential);
    }
    on_hub(&list, &first.key, credential);
}
fn waiting_in(credential: &Path) -> Vec<String> {
    use super::{drafts, place::beside_credential, unsent::{shown, Unsent, FILES}};
    let mut out: Vec<String> = FILES.iter().flat_map(|f| Unsent::open(beside_credential(credential, f)).items).map(|i| {
        let (words, files) = shown(&i.text);
        // (a picture alone: its name)
        if words.trim().is_empty() { files.iter().map(|f| crate::string(f, "label")).chain(i.attachments).collect::<Vec<_>>().join(", ") } else { words.to_string() }
    }).collect();
    let mut boxes: Vec<(String, String)> = drafts::load(&beside_credential(credential, "gpui-drafts.json")).into_iter().collect(); boxes.sort();
    out.extend(boxes.into_iter().map(|(_, text)| text));
    out.retain(|t| !t.trim().is_empty()); out
}
fn waiting_for(key: &str) -> Vec<String> { WAITS.with(|w| w.borrow().texts.iter().find(|(k, _)| k == key).map(|(_, t)| t.clone()).unwrap_or_default()) }
/// The first words of each, three at most.
fn preview(texts: &[String]) -> String {
    let short = |t: &String| { let line = t.split_whitespace().collect::<Vec<_>>().join(" "); if line.chars().count() > 60 { format!("{}…", line.chars().take(60).collect::<String>()) } else { line } };
    let mut out = if crate::streamer::is_on() { vec![] } else { texts.iter().take(3).map(short).collect::<Vec<_>>() };
    if texts.len() > out.len() { out.push(format!("+{}", texts.len() - out.len())); }
    out.join(" · ")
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
    // on the home hub: what was meant for the other one waits there, and is not gone
    let left = if this.screens.offers.on_home.is_some() { waiting_for(&prev) } else { vec![] };
    if !left.is_empty() { this.note = format!("{}: {}", crate::i18n::t("gpui.unsent"), preview(&left)); }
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
    // before the drafts change files: the refused thread is this hub's, and so are the words left from it
    super::asks::save_boxes(this, cx);
    this.screens.ask_inputs.clear();
    this.screens.ask_owner.clear();
    super::asks::may_send_again();
    this.end_new_words(cx);
    this.leave_refused_list_on_hub_change(cx);
    if !prev.is_empty() && this.data.is_object() {
        let mut previous = this.data.take();
        // On the list, before its own picture came, the refused thread is still in the data: coming back would select it again, and Send went to it.
        if this.selected.is_empty() { previous["thread"] = serde_json::Value::Null; }
        if let Some(thread) = previous.get_mut("thread") {
            super::history::release_pages(thread);
        }
        this.screens.offers.hub_cache.keep_snapshot(prev.to_string(), previous, 2 << 20);
    }
    // (its line is gone, and a save is never sent to the other hub)
    super::codeedit::cut(this); super::codeedit::put_away(this, cx);
    this.first_cut(); // into the outbox of the hub left
    this.screens.queue_backs.clear(); // the drafts are the other hub's from here on
    this.thread_cache = Default::default();
    // what the box holds right now, also when its last letter is not in the drafts yet
    if this.project_page.is_none() && !this.selected.is_empty() {
        let text = this.input.read(cx).content.to_string();
        this.screens.drafts.set(&this.selected, if text.trim().is_empty() { "" } else { &text });
    }
    this.keep_list_words(cx);
    this.screens.drafts.flush();
    this.screens.unsent.flush(); this.screens.unsent_rooms.flush();
    super::small_files::flush();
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
    // what the other hub's threads show, and where the person left the Browser there (that hub's place has it)
    this.screens.browser_tabs.clear();
    this.screens.browser_reveal = Default::default();
    crate::screens::place::retarget(token_file);
    this.screens.drafts.retarget(drafts_path.clone());
    this.drafts = saved_drafts;
    this.screens.imp.retarget(&drafts_path, new_target.clone());
    this.screens.unsent = crate::screens::unsent::Unsent::open(crate::screens::unsent::beside(&drafts_path, crate::screens::unsent::FILES[0]));
    this.screens.unsent_rooms = crate::screens::unsent::Unsent::open_rooms(crate::screens::unsent::beside(&drafts_path, crate::screens::unsent::FILES[1]));
    crate::screens::hubbar::watch(cx, new_target, token_file);
    on_hub(&this.hubs, new_key, token_file);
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
        super::filesui::doc_follows(this, cx);
    } else {
        this.data = serde_json::Value::Null;
        this.selected.clear();
    }
    // The box shows this hub's draft: the words in it were for the other hub's thread or its list, and that hub's file has them. (Over a project's page
    // they are the page's.) This hub's list gets its own back with the hub's picture (`list_arrived`): it may open a thread instead.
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
    super::confirm::clear(cx);
    if this.pair.is_none() {
        if let Some((ws, token_file, paired)) = resolve_target(&this.hubs) {
            // asked of the hub that is left, before the switch: a terminal on another machine is reached only through it
            this.remote_hide(cx);
            let new_key = this.hubs.first().map(|h| h.key.clone()).unwrap_or_default();
            let prev = this.screens.offers.on_home.take().unwrap_or_else(|| prev_key.to_string()); // what is on show is the home hub's while it is in use
            // The panes are only for a choice of the person: on a failover the editors and web pages stay as they are.
            crate::viewers::kicad_pane::release_all();
            this.screens.browser = None;
            this.screens.browser_kept.clear();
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
    this.screens.drafts.flush(); this.screens.unsent.flush(); this.screens.unsent_rooms.flush(); this.screens.imp.settle(); super::small_files::flush(); // exec: no quit hook runs
    this.remote_leave()();
    let e = crate::pairing::relaunch();
    this.status = crate::i18n::tf("gpui.could.not.restart", &[("why", e.to_string().into())]); cx.notify();
}
pub fn act(this: &mut Backplane, a: Act, cx: &mut Context<Backplane>) {
    match a {
        Act::Menu => { this.hub_menu = !this.hub_menu; super::confirm::clear(cx); cx.notify(); }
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
        Act::Copy(k) => {
            let texts = waiting_for(&k);
            if !texts.is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(texts.join("\n\n"))); this.note = crate::i18n::trs("Copied"); note("copy", &texts.len().to_string()); }
            cx.notify();
        }
        Act::Forget(k) => {
            if !super::confirm::accept(cx, format!("hub:forget:{k}")) { return }
            this.hub_menu = false;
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

/// The Hubs page of Settings, with the hub connected to now (`on_home`: the home's key while the client failed over to it).
pub fn rows_on(list: &[hubs::Hub], on_home: Option<&str>) -> Vec<Row> {
    let b = |label: &str, action: String, on: bool| Btn { label: label.into(), action, value: String::new(), on };
    let mut out: Vec<Row> = vec![];
    for e in hubs::entries_on(list, on_home) {
        let texts = if e.on { vec![] } else { waiting_for(&e.key) };
        out.extend(entries_rows(std::slice::from_ref(&e)));
        if !texts.is_empty() { out.push(Row { label: crate::i18n::t("gpui.unsent"), note: preview(&texts), buttons: vec![Btn { label: crate::i18n::t("common.copy"), action: format!("hub:copy:{}", e.key), value: String::new(), on: false }], local: true, ..Default::default() }); }
    }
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
    /// Words typed on the list, with no thread open, belong to the hub they were typed on: they are back in the box when its list is, and never in another's.
    #[cfg(target_os = "linux")]
    #[test] fn words_typed_on_the_list_stay_with_their_hub() {
        let home = crate::tmp::dir("list-words-home");
        let o = crate::screens::size_matrix::child("screens::hubpick::tests::list_words_in_a_window", &home)
            .env("BACKPLANE_GPUI_LOCAL", home.join("picker/local.json")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[cfg(target_os = "linux")]
    #[test] #[ignore = "opens a window: words_typed_on_the_list_stay_with_their_hub runs it in a home of its own"]
    fn list_words_in_a_window() {
        use crate::{hub::Event, screens::{drafts, place::beside_credential}};
        type Win<'a, 'b> = &'a mut Context<'b, Backplane>;
        gpui::enable_headless_windows();
        let source = crate::tmp::dir("list-words"); let token = source.join("token"); std::fs::write(&token, "standin").unwrap();
        let mut local = hubs::Hub::local(); local.origin = "http://127.0.0.1:3891".into(); local.token_file = token.to_string_lossy().into_owned();
        let picker = crate::pairing::dir().unwrap(); hubs::save_list(&picker, &[local]).unwrap();
        let remote = "http://127.0.0.1:3892"; let key = hubs::Hub::remote(remote).key; hubs::add_in(&picker, remote, "standin", false).unwrap();
        let away = hubs::credential_saved(&key).unwrap();
        gpui::Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            // what a window before this one left on the list
            drafts::save(&beside_credential(&token, "gpui-drafts.json"), &[(drafts::LIST.to_string(), "from before".to_string())].into()); // i18n-ok: test
            let t = token.clone();
            let window = cx.open_window(Default::default(), move |w, cx| cx.new(|cx| { let mut a = crate::screens::text_bounds::test_app(w, cx, t); (a.pair, a.usable) = (None, true); a })).unwrap();
            window.update(cx, |a, _, cx| {
                let (tx, _commands) = tokio::sync::mpsc::channel(256); a.tx = tx;
                let (here, there) = (beside_credential(&token, "gpui-drafts.json"), beside_credential(&away, "gpui-drafts.json"));
                fn list(a: &mut Backplane, cx: Win) { a.receive(Event::Picture(serde_json::json!({"shown": {"projects": []}}), Default::default()), cx); }
                fn thread(a: &mut Backplane, id: &str, cx: Win) { a.receive(Event::Picture(serde_json::json!({"shown": {"thread": {"id": id, "entries": []}}}), Default::default()), cx); }
                fn field(a: &Backplane, cx: &App) -> String { a.input.read(cx).content.to_string() }
                // typed with the list on show and no thread selected
                fn typed(a: &mut Backplane, words: &str, cx: Win) {
                    a.selected.clear();
                    a.input.update(cx, |i, cx| i.set(words.into(), cx));
                    if a.draft_changed(words) { a.send_draft_at(words.into(), words.len(), cx); }
                    list(a, cx); assert_eq!(field(a, cx), words);
                }
                fn holds(a: &Backplane, file: &Path, words: &str) -> bool { a.screens.drafts.flush_and_wait(); drafts::load(file).values().any(|d| d.contains(words)) }
                // the picker, and what the worker says after it; the worker's own move to the home hub, and back
                let pick = |a: &mut Backplane, to: &str, cx: Win| { act(a, Act::Use(to.into()), cx); a.receive(Event::Using(None), cx); };
                let over = |a: &mut Backplane, cx: Win| a.receive(Event::Moved(Some(key.clone()), crate::pairing::ws_of(remote), away.clone(), true), cx);
                let back = |a: &mut Backplane, cx: Win| a.receive(Event::Moved(None, crate::pairing::ws_of("http://127.0.0.1:3891"), token.clone(), false), cx);
                // on the other hub's list: not in its box, map or file
                let crossed = |a: &mut Backplane, words: &str, other: &Path, cx: Win| { list(a, cx); !field(a, cx).is_empty() || a.drafts.values().any(|d| d.contains(words)) || holds(a, other, words) };
                // on the first hub's list again: in the box, and saved no more
                let returned = |a: &mut Backplane, words: &str, own: &Path, cx: Win| { list(a, cx); field(a, cx) == words && !a.drafts.values().any(|d| d.contains(words)) && !holds(a, own, words) };
                let mut wrong: Vec<&str> = vec![];

                assert_eq!(field(a, cx), "");
                if !returned(a, "from before", &here, cx) { wrong.push("start lost"); } // i18n-ok: test

                let words = "typed before the picker"; // i18n-ok: test
                typed(a, words, cx); pick(a, &key, cx);
                if crossed(a, words, &there, cx) { wrong.push("picker crossed"); } // i18n-ok: test
                pick(a, hubs::LOCAL, cx);
                if !returned(a, words, &here, cx) { wrong.push("picker lost"); } // i18n-ok: test

                let words = "typed before the failover"; // i18n-ok: test
                typed(a, words, cx); over(a, cx);
                if crossed(a, words, &there, cx) { wrong.push("failover crossed"); } // i18n-ok: test
                let on_home = "typed on the home hub"; // i18n-ok: test
                typed(a, on_home, cx); back(a, cx);
                if !returned(a, words, &here, cx) { wrong.push("failover lost"); } // i18n-ok: test
                a.input.update(cx, |i, cx| i.set(String::new(), cx));
                if crossed(a, on_home, &here, cx) { wrong.push("return crossed"); } // i18n-ok: test
                over(a, cx);
                if !returned(a, on_home, &there, cx) { wrong.push("return lost"); } // i18n-ok: test
                a.input.update(cx, |i, cx| i.set(String::new(), cx));
                back(a, cx);

                // The window restarts by itself (an update moved to another build): the words are in the next window's box.
                let words = "typed before the restart"; // i18n-ok: test
                typed(a, words, cx); a.texts_put_away(cx); a.screens.drafts.flush_and_wait();
                if !drafts::load(&here).values().any(|d| d == words) { wrong.push("restart lost"); } // i18n-ok: test
                // It could not restart: still in the box, once.
                a.list_words_stay(cx);
                if field(a, cx) != words || holds(a, &here, words) { wrong.push("no restart: twice"); } // i18n-ok: test
                a.texts_put_away(cx); a.screens.drafts.flush_and_wait();
                a.drafts = drafts::load(&here); a.input.update(cx, |i, cx| i.set(String::new(), cx));
                if !returned(a, words, &here, cx) { wrong.push("next window lost"); } // i18n-ok: test
                a.input.update(cx, |i, cx| i.set(String::new(), cx));

                // A second window on this hub put its list's words away meanwhile: both are there, and this one takes only its own out again.
                let (other, words) = ("typed in another window", "typed in this window"); // i18n-ok: test
                drafts::save(&here, &[(drafts::LIST.to_string(), other.to_string())].into()); typed(a, words, cx); a.texts_put_away(cx);
                if !(holds(a, &here, words) && holds(a, &here, other)) { wrong.push("another window's lost"); } // i18n-ok: test
                a.list_words_stay(cx); if holds(a, &here, words) || !holds(a, &here, other) { wrong.push("another window's taken out"); } // i18n-ok: test
                drafts::save(&here, &Default::default()); a.input.update(cx, |i, cx| i.set(String::new(), cx));

                // The person opens a thread from the list: its own draft is in the box, and the list's words are there on the way back.
                let words = "typed before a press on a thread"; // i18n-ok: test
                typed(a, words, cx); a.drafts.insert("t8".into(), "its own".into()); a.select_id("t8".into(), cx); assert_eq!(field(a, cx), "its own"); // i18n-ok: test
                if !holds(a, &here, words) { wrong.push("pressed thread lost"); } // i18n-ok: test
                a.selected.clear(); a.input.update(cx, |i, cx| i.set(String::new(), cx));
                if !returned(a, words, &here, cx) { wrong.push("back from a thread lost"); } // i18n-ok: test
                let words = "typed before a project's page"; // i18n-ok: test
                typed(a, words, cx); a.open_project("p1".into(), cx); assert_eq!(field(a, cx), "");
                if !holds(a, &here, words) { wrong.push("project page lost"); } // i18n-ok: test
                a.project_page = None; if !returned(a, words, &here, cx) { wrong.push("back from a page lost"); } // i18n-ok: test
                // sent, and the chat is not made yet: the words go to it, not to the list as well
                typed(a, words, cx); a.do_send(cx); assert!(a.screens.projects.first_send.is_some()); a.select_id("t8".into(), cx);
                if holds(a, &here, words) { wrong.push("sent words kept"); } // i18n-ok: test
                (a.screens.projects.first_send, a.arm_new) = (None, None); a.selected.clear();
                a.input.update(cx, |i, cx| i.set(String::new(), cx));

                // The hub opens a thread: its own draft, and the list's words wait for the list.
                let words = "typed before a thread"; // i18n-ok: test
                a.drafts.insert("t9".into(), "its own draft".into()); a.screens.drafts.set("t9", "its own draft"); // i18n-ok: test
                typed(a, words, cx); pick(a, &key, cx); pick(a, hubs::LOCAL, cx);
                thread(a, "t9", cx); assert_eq!(field(a, cx), "its own draft"); // i18n-ok: test
                if !holds(a, &here, words) { wrong.push("behind a thread lost"); } // i18n-ok: test

                // More is typed on the list before those are back in the box: both are kept, the later ones first.
                let later = "typed after it"; // i18n-ok: test
                typed(a, later, cx); pick(a, &key, cx);
                if crossed(a, later, &there, cx) { wrong.push("both crossed"); } // i18n-ok: test
                pick(a, hubs::LOCAL, cx); list(a, cx);
                if field(a, cx) != format!("{later}\n\n{words}") || holds(a, &here, words) { wrong.push("both lost"); } // i18n-ok: test

                // Send, and the hub goes before it made the chat: the words have not gone, and are given back on their own hub only.
                let words = "sent into nothing"; // i18n-ok: test
                typed(a, words, cx); a.do_send(cx);
                a.screens.projects.first_send.as_mut().expect("asked for a chat").2 -= std::time::Duration::from_secs(11);
                over(a, cx);
                if crossed(a, words, &there, cx) { wrong.push("Send crossed"); } // i18n-ok: test
                back(a, cx);
                if !returned(a, words, &here, cx) { wrong.push("Send lost"); } // i18n-ok: test
                assert!(wrong.is_empty(), "words typed on the list: {}", wrong.join(", "));
            }).unwrap();
            std::process::exit(0);
        });
    }
    /// A hub that never comes back: its messages, posts and the words in its boxes stand under it on the Hubs page, and nothing is sent or removed for it.
    #[test] fn what_waits_for_a_hub_that_is_away_can_be_seen_and_copied() {
        let d = crate::tmp::dir("hub-waits"); let gone = d.join("hubs").join("gone.token"); std::fs::create_dir_all(d.join("hubs")).unwrap();
        let at = |f: &str| super::super::place::beside_credential(&gone, f);
        let mut u = super::super::unsent::Unsent::open(at("gpui-unsent.json"));
        u.push("http://gone:3799|t1", "look at this\n\n[attachment: /a/k1-red.png]", 1); u.push("http://gone:3799|t1", "[attachment: /a/k2-blue.png]", 2);
        let mut rooms = super::super::unsent::Unsent::open(at("gpui-unsent-rooms.json")); rooms.push_room("r1", "to the room", vec![], 3);
        super::super::drafts::save(&at("gpui-drafts.json"), &[("t2".to_string(), format!("half a thought {}", "x".repeat(80))), (super::super::drafts::LIST.to_string(), "on the list".to_string())].into()); // i18n-ok: test
        let before = std::fs::read(at("gpui-unsent.json")).unwrap();
        let list = vec![hubs::Hub { key: "waits-gone:1".into(), ..hubs::Hub::remote("https://waits-gone:1") }, hubs::Hub { key: "waits-home:1".into(), home: true, ..hubs::Hub::remote("https://waits-home:1") }];
        WAITS.with(|w| w.borrow_mut().credentials.insert("waits-gone:1".into(), gone.clone()));
        on_hub(&list, "waits-home:1", &d.join("hubs").join("home.token"));
        let texts = waiting_for("waits-gone:1");
        assert_eq!(texts[..4], ["look at this", "blue.png", "to the room", "on the list"]); assert!(texts[4].starts_with("half a thought") && texts[4].len() > 80, "whole, to copy"); // i18n-ok: test
        let rows = rows_on(&list, Some("waits-home:1")); let i = rows.iter().position(|r| r.buttons.iter().any(|b| b.action == "hub:copy:waits-gone:1")).unwrap(); // i18n-ok: test
        assert!(rows[i - 1].buttons.iter().any(|b| b.action == "hub:use:waits-gone:1"), "under its hub"); assert!(rows[i].note.starts_with("look at this · blue.png · to the room") && rows[i].note.ends_with("+2"), "{}", rows[i].note); // i18n-ok: test
        assert_eq!(parse("hub:copy:waits-gone:1"), Some(Act::Copy("waits-gone:1".into())));
        assert_eq!(std::fs::read(at("gpui-unsent.json")).unwrap(), before);
        on_hub(&list, "waits-gone:1", &gone); assert!(waiting_for("waits-gone:1").is_empty(), "on that hub its own threads show them");
    }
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
