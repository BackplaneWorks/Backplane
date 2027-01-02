//! Settings and the other row lists the hub describes (`settings.rows`: label, note, buttons, fields, QR code).
//! Pure parsing and a generic renderer: every button is the view action the row names, every typed field goes out as
//! `bfield` ("<name>\u{1f}<text>") exactly as on the phones. Nothing here knows what a setting means.
pub mod keybinds;
use super::composer::{Composer, ComposerEvent};
use crate::{hub::Command, i18n::{tf, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Btn { pub label: String, pub action: String, pub value: String, pub on: bool }
/// A field to type in. A `vault` field (a key or a secret's value) is the app's own: what is typed is held here and handed over
/// once, at Save, in one request; it is never a `bfield`, never taken back from the hub, never in a format string (no Debug).
#[derive(Clone, PartialEq)]
pub struct Field { pub name: String, pub hint: String, pub secret: bool, pub value: String, pub vault: bool }
#[derive(Clone, Debug, PartialEq, Default)]
/// `tone`: "warn" or "bad" draws the note in that colour (a failed install, a code that names only this computer); empty is the usual.
/// `kind`: a row the hub draws as more than words and controls (a card, a group label, a notice...: cards.rs); `raw` is the row as the hub sent it.
pub struct Row { pub label: String, pub note: String, pub buttons: Vec<Btn>, pub fields: Vec<Field>, pub qr: Vec<String>, pub qrnote: String, pub local: bool, pub tone: String, pub kind: String, pub raw: Value }
/* i18n-ok: drawn through trs by row_el, nav_title or the title */ impl std::fmt::Debug for Field { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "Field({}{})", self.name, if self.vault { ", vault" } else { "" }) } }

/// A request to the hub that carries a secret: its Debug shows nothing.
#[derive(Clone)]
pub struct Secret(pub Value);
impl std::fmt::Debug for Secret { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Secret(..)") } }

/// At most this many rows are drawn at once; the rest are said ("N more"), never hidden.
pub const MAX_ROWS: usize = 300;

pub fn parse(settings: &Value) -> Vec<Row> {
    let mut rows: Vec<Row> = settings["rows"].as_array().into_iter().flatten().map(|r| Row {
        label: string(r, "label"), note: string(r, "note"),
        buttons: r["buttons"].as_array().into_iter().flatten().map(|b| Btn { label: string(b, "label"), action: string(b, "action"), value: string(b, "value"), on: b["on"].as_bool().unwrap_or(false) }).collect(),
        fields: r["fields"].as_array().into_iter().flatten().map(|f| { let vault = f["vault"].as_bool().unwrap_or(false); Field { name: string(f, "name"), hint: string(f, "hint"), secret: f["secret"].as_bool().unwrap_or(false), value: if vault { String::new() } else { string(f, "value") }, vault } }).collect(),
        qr: r["qr"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_string)).collect(),
        qrnote: string(r, "qrnote"), local: r["local"].as_bool().unwrap_or(false), tone: string(r, "tone"),
        kind: string(r, "kind"), raw: if r["kind"].is_string() || r["in"] == true || r["progress"].is_number() || r["sublink"].is_object() || r["adv"] == true || r["changed"] == true || r["intro"] == true || r["step"].is_string() || r["mark"].is_string() || r["head"] == true || r["sub"] == true || r["fold"] == true || r["meter"].is_number()
            || r["provider"].is_string() || r["vmId"].is_string() || r["readiness"].is_object() || r["select"].is_object()
            || r["fields"].as_array().map_or(false, |f| f.iter().any(|f| f["w"].is_u64())) { r.clone() } else { Value::Null },
    }).collect();
    // The hub places a machine's readiness below its sign-in step, after any provider subrows.
    for i in 0..rows.len() {
        if !rows[i].raw["step"].is_string() || !rows[i].buttons.iter().any(|b| matches!(b.action.as_str(), "machine-signin-open" | "machine-signin-close")) { continue }
        let Some(next) = rows[i + 1..].iter().find(|r| r.raw["step"].is_string()) else { continue };
        let readiness = &next.raw["readiness"];
        let Some(ready) = readiness["providerSignedIn"].as_bool() else { continue };
        let Some(provider) = readiness["provider"].as_str().filter(|s| !s.is_empty()) else { continue };
        /* i18n-ok: provider product names inserted into the localized readiness message */ let title = match provider { "claude" => "Claude", "codex" => "Codex", "agy" => "Antigravity", s => s };
        rows[i].note = tf(if ready { "gpui.machines.provider.ready" } else { "gpui.machines.provider.required" }, &[("provider", title.into())]);
        rows[i].raw["step"] = Value::String(if ready { "done" } else { "todo" }.into());
    }
    if rows.iter().any(|r| r.raw["provider"].is_string()) {
        let primary = rows.iter().enumerate().flat_map(|(i,r)| r.buttons.iter().enumerate()
            .filter(move |(_,b)| b.on && !(r.raw["scope"] == "machine" && r.raw["provider"] == "claude"))
            .map(move |(j,b)| (match b.action.as_str() { "open-url" => 0, "machine-signin-sync" => 1, _ => 2 },i,j))).min();
        for (i,row) in rows.iter_mut().enumerate() {
            for (j,b) in row.buttons.iter_mut().enumerate() {
                b.on = b.on && primary.is_some_and(|(_,ri,bi)| (ri,bi) == (i,j));
            }
        }
    }
    rows
}

/// What a typed change sends: a form field's text as `bfield`; a vault field's text never (None).
pub fn change(f: &Field, text: &str) -> Option<Command> { if f.vault { None } else { Some(Command::Action("bfield".into(), format!("{}\u{1f}{}", f.name, text))) } }
pub fn field_command(name: &str, text: &str) -> Command { Command::Action("bfield".into(), format!("{name}\u{1f}{text}")) }
/// What a button press sends: its action and value, except the vault Saves, which are `save_request`.
pub fn press(b: &Btn) -> Command { Command::Action(b.action.clone(), b.value.clone()) }
/// `open-url` is the client's own (it never goes to the hub): only web addresses open, in the system browser.
pub fn openable(url: &str) -> bool { (url.starts_with("https://") || url.starts_with("http://")) && url.len() <= 8000 && !url.chars().any(|c| c.is_whitespace() || c.is_control()) }
pub fn is_vault_save(b: &Btn) -> bool { b.action == "secret-save" }
/// The masked box a sign-in panel's Send reads (`@signin...`), None for the other vault Saves.
pub fn signin_field(packed: &str) -> Option<&'static str> {
    if packed == "@signin-sync" { Some("sicode") } else if packed.starts_with("@signin\u{1f}") || packed.starts_with("@signin-key\u{1f}") { Some("sikeys") } else { None }
}

/// The request a vault Save sends, straight to the hub (never a view action): an API key (`@apikey` + name) is `bots.voice`
/// `api-add`; a secret ("name\u001fpurpose\u001fthread") is `secret.set`. Nothing is sent without a name and a value.
pub fn save_request(packed: &str, typed_name: &str, value: &str) -> Result<(String, Value), &'static str> {
    // a line or a key typed into a sign-in on another machine, or the sync token's code (host present/signin_there.rs): Settings, Machines' own request
    if let Some(field) = signin_field(packed) {
        let value = value.trim();
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if value.is_empty() { return Err("Type it first."); }
        return Ok(("machines.page.act".into(), serde_json::json!({"action": "secret-save", "value": packed, "fields": {field: value}})));
    }
    let value = value.trim();
    if packed.starts_with("@apikey\u{1f}") {
        let rest = &packed["@apikey\u{1f}".len()..];
        let name = if typed_name.trim().is_empty() { rest.trim() } else { typed_name.trim() };
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if name.is_empty() { return Err("Name the key first."); }
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if value.is_empty() { return Err("Paste the key first."); }
        return Ok(("bots.voice".into(), serde_json::json!({"op": "api-add", "name": name, "value": value})));
    }
    let mut it = packed.split('\u{1f}');
    let (packed_name, purpose, thread) = (it.next().unwrap_or("").trim(), it.next().unwrap_or(""), it.next().unwrap_or(""));
    let name = if typed_name.trim().is_empty() { packed_name } else { typed_name.trim() };
    /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if name.is_empty() { return Err("Name the secret first."); }
    /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if value.is_empty() { return Err("Paste the secret first."); }
    Ok(("secret.set".into(), serde_json::json!({"name": name, "purpose": purpose, "thread": thread, "value": value})))
}

/// Recent texts sent for a field, so the hub's late echo of an older text is not mistaken for a change made elsewhere. Replies come in
/// order: once the hub echoes the newest text sent, everything earlier is settled and any other value is a real change.
const SENT_KEPT: usize = 32;
#[derive(Default, Debug)]
pub struct Echo { sent: String, log: std::collections::VecDeque<String> }
impl Echo {
    pub fn new(v: &str) -> Self { let mut e = Echo::default(); e.remember(v); e }
    pub fn remember(&mut self, t: &str) { self.sent = t.to_string(); self.log.push_back(t.to_string()); while self.log.len() > SENT_KEPT { self.log.pop_front(); } }
    pub fn sent(&self) -> &str { &self.sent }
    /// The hub shows `hub` while `typed` is in the field: Some(true) take it, Some(false) ignore it (an echo or the same text).
    pub fn on_hub(&mut self, hub: &str, typed: &str) -> bool {
        if hub == self.sent { self.log.clear(); self.log.push_back(self.sent.clone()); return false; }   // caught up
        hub != typed && !self.log.iter().any(|s| s == hub)
    }
}

/// Pending label for an async Settings action while its hub round-trip is in flight.
/// Returns `None` for instant/local actions that do not need an optimistic busy state.
pub fn pending_action_label(action: &str, value: &str) -> Option<&'static str> {
    match action {
        "machine-home" | "machine-home-replace" | "alwayson-move" | "alwayson-move-replace" => Some("Moving…"),
        "machine-home-reclaim" => Some("Reclaiming…"),
        "machine-home-preflight" => Some("Checking…"),
        "machine-enterprise-sync" => Some("Syncing…"),
        "secret-save" if value.starts_with("@signin") => Some("Sending…"),
        "machine-signin" | "machine-signin-sync" => Some("Starting…"),
        "machine-signin-install" => Some("Installing…"),
        "machine-signin-open" => Some("Checking…"),
        "enterprise-connect" | "enterprise-vm-connect" | "enterprise-autolink-reconnect" => Some("Connecting…"),
        "fleet-update-start" => Some("Updating…"),
        "fleet-update-retry" | "fleet-update-retry-failed" => Some("Retrying…"),
        "fleet-update-cancel" | "update-cancel" => Some("Cancelling…"),
        _ => None,
    }
}

/// Snapshot string of the hub's Settings payload used to detect when the hub has published a state change.
pub fn settings_snapshot(settings: &Value) -> String {
    if settings.is_object() { settings.to_string() } else { String::new() }
}

/// Whether `settings` currently contains a button matching `(action, value)`.
pub fn has_button(settings: &Value, action: &str, value: &str) -> bool {
    // read where it lies (a button with no `action` or `value` has "", as `parse` gives it): building every `Row`, each with a copy of its
    // JSON, to compare two strings was a whole parse for every action in flight at every update from the hub
    let is = |b: &Value| b["action"].as_str().unwrap_or("") == action && b["value"].as_str().unwrap_or("") == value;
    settings["rows"].as_array().into_iter().flatten().any(|r| {
        r["buttons"].as_array().into_iter().flatten().any(is)
            || r["readiness"]["checks"].as_array().into_iter().flatten().any(|c| {
                c["buttons"].as_array().into_iter().flatten().any(|b| {
                    b["action"].as_str() == Some(action) && b["value"].as_str() == Some(value)
                })
            })
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingEntry {
    pub label: &'static str,
    pub snapshot: String,
    pub rpc_tag: Option<&'static str>,
    pub epoch: u64,
}

/// Client-side optimistic in-flight state for slow Settings actions (0 ms feedback on click).
/// Prevents double-submits and clears automatically on RPC completion, hub refusal, or hub state change.
#[derive(Default, Debug)]
pub struct ActionPending {
    entries: HashMap<(String, String), PendingEntry>,
    seq: u64,
}

impl ActionPending {
    // (asked for every button drawn, every frame: with nothing in flight, the usual case, no key is built)
    pub fn label_for(&self, action: &str, value: &str) -> Option<&'static str> {
        if self.entries.is_empty() { return None; }
        self.entries.get(&(action.to_string(), value.to_string())).map(|e| e.label)
    }
    pub fn is_pending(&self, action: &str, value: &str) -> bool {
        if self.entries.is_empty() { return false; }
        self.entries.contains_key(&(action.to_string(), value.to_string()))
    }
    /// Marks `(action, value)` as in flight. Returns `Some(epoch)` if newly started, or `None` if already pending (double-submit guard).
    pub fn start(&mut self, action: &str, value: &str, snapshot: String, rpc_tag: Option<&'static str>) -> Option<u64> {
        let label = pending_action_label(action, value)?;
        let key = (action.to_string(), value.to_string());
        if self.entries.contains_key(&key) { return None; }
        self.seq = self.seq.wrapping_add(1);
        let epoch = self.seq;
        self.entries.insert(key, PendingEntry { label, snapshot, rpc_tag, epoch });
        Some(epoch)
    }
    /// Removes a specific pending action if its generation matches (used by safety fallback timer or failed send).
    pub fn remove_epoch(&mut self, action: &str, value: &str, epoch: u64) -> bool {
        let key = (action.to_string(), value.to_string());
        if self.entries.get(&key).is_some_and(|e| e.epoch == epoch) {
            self.entries.remove(&key);
            return true;
        }
        false
    }
    /// Clears entries associated with a completed direct RPC (`ok` or `err`).
    pub fn finish_rpc(&mut self, tag: &str) {
        self.entries.retain(|_, e| e.rpc_tag != Some(tag));
    }
    /// Clears non-RPC actions when the hub refuses a view action.
    pub fn on_refused(&mut self) {
        self.entries.retain(|_, e| e.rpc_tag.is_some());
    }
    /// Clears non-RPC actions once the hub's Settings payload changes from the snapshot captured on click
    /// (e.g., hub published `moving` / `done` / `error`, or removed the button).
    pub fn reconcile(&mut self, settings: &Value) {
        if self.entries.is_empty() { return; }
        let now = settings_snapshot(settings);
        self.entries.retain(|(action, value), e| {
            if e.rpc_tag.is_some() { return true; }
            if !settings.is_object() { return false; }
            if now != e.snapshot { return false; }
            has_button(settings, action, value)
        });
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// The settings dialog's own state (the hub keeps the page; this keeps the list the left nav shows and what is typed in its search).
#[derive(Default)]
pub struct SettingsUi {
    last_remove: Option<(String, String, std::time::Instant)>,
    pub binds:keybinds::Panel, pub accounts: bool, pub nav: Vec<(String, String)>, /** page -> its group's name (the hub's `group`) */ pub groups: HashMap<String, String>, /** page -> each of its rows' label, note and search words (the hub's `words`, `notes` and `also`): what the search finds besides titles */ pub finds: HashMap<String, Vec<Find>>,
    /** page -> its other names (the hub's `aka`, one a line): found by the search as its title is */ pub akas: HashMap<String, Vec<String>>, pub page: String, pub q: String, pub search: Option<Entity<Composer>>, pub auto: bool, pub open_local: bool,
    /** the Keyboard page of this device */ pub keys: bool, /** the Hubs page of this device */ pub hubs: bool, /** the Permissions grants page */ pub permissions: bool, /** the pages whose Advanced fold is open (while the app runs) */ pub adv: HashSet<String>,
    /** the rows' scroll: a page opens at its top */ pub scroll: ScrollHandle, /** the hub page last shown (its title), to tell when it changes */ pub shown: String,
    /** the search's results highlighted by Up and Down (Enter opens it) */ pub hit: usize, /** a result or a page was opened since the search last changed: the page shows, not the results */ pub landed: bool,
    /** a result pressed: its page, label and which row of that label it is, until the page draws it (`land`) */ pub pending: Option<(String, String, usize)>,
    row_anchor: Option<ScrollAnchor>,
    /** the row a result led to, lit for `LIT_MS` */ pub lit: Option<(String, String, usize)>, lit_gen: u64, /** where the page was scrolled when the results took its place */ page_at: Option<Point<Pixels>>,
    /** the shortcut whose button was pressed, waiting for the keys typed for it (`recorded`) */ pub rec: Option<String>, /** a chord refused for a shortcut: its id and why, its row's note until the next press */ pub rec_note: Option<(String, String)>,
    /** what the hub refused while Settings was open (a Pair, a Save): said beside the page's title until the next press, page or close */ pub refused: Option<String>,
    /** the page Settings was on when it shut (`current`): the gear opens it again while the app runs (`reopen`) */ pub left: String,
    /** Ctrl/Cmd+F or clear pressed: focus the search box on the next frame */ pub focus_search: bool,
    /** an open searchable dropdown row (`select`) on the current Settings page */ pub select: super::dropdown::SelectUi,
    /** optimistic in-flight state for slow async Settings buttons (0 ms feedback on click) */ pub in_flight: ActionPending }
/// A setting the search can find on a page: its label, its note and the hub's plain search words for it (`also`: what it does, what it was called).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Find { pub label: String, pub note: String, pub also: String }
/// What the search found on a page: a row (its label, which of the page's rows with that label it is, its note), or the page itself (`row` false:
/// its title or other name matched and none of its rows did; `label` is the page's title).
/// `rank`: 0 = label prefix, 1 = label contains, 2 = synonym (`also` / page `aka`), 3 = note, 4 = page title/aka only.
/// `why`: matched synonym phrase when the label itself didn't match (drawn as `matches “…”`).
#[derive(Clone, Debug, PartialEq)]
pub struct Found { pub label: String, pub nth: usize, pub note: String, pub row: bool, pub rank: u8, pub why: String }
/// How long the row a result led to stays lit.
pub const LIT_MS: u64 = 1500;
/// How the dialog fits a window of `w` x `h` px: the margin around it, the page list's width, and whether a row's controls go under its words
/// (a narrow page has no room beside them). The page list and the rows each scroll on their own, so nothing is out of reach on a short window.
/// `rows` is the width the rows are laid out in (the page less its side margins, `gutter` each); each row decides from it whether its controls
/// fit beside its words (`row_fit`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit { pub pad: f32, pub nav: f32, pub gutter: f32, pub rows: f32 }
pub fn fit(w: f32, h: f32) -> Fit {
    let pad = if w < 900. || h < 640. { 8. } else { 24. };
    let dialog = (w - 2. * pad).min(1040.);
    // the page list holds one word a line, so it grows with the text; the rows keep at least three fifths of the dialog
    let nav: f32 = if dialog < 640. { 168. } else if dialog < 860. { 180. } else { 220. };
    let nav = (nav * crate::scale::s().max(1.)).min((dialog * 0.4).max(nav));
    let gutter = if dialog < 640. { 12. } else { 24. };
    Fit { pad, nav, gutter, rows: (dialog - 2. - nav - 2. * gutter).max(120.) }
}
/// The least width a row's words keep beside its controls; narrower, the controls go under them.
pub const LABEL_MIN: f32 = 220.0;
/// The widest the controls beside the words get.
pub const CONTROLS_MAX: f32 = 430.0;
const GAP: f32 = 16.0;
/// A chip's width at the settings' 12 px (its 12 px padding each side): wide (CJK) characters count as a full em. An estimate on the generous side,
/// so a line of chips is never wider than the room it was packed for.
/// The words grow with the text size (scale.rs); the padding does not.
/// A short box's width (the hub's `w` on a field: about how many characters it holds) in the same maths: 8 px of padding each side.
pub fn short_w(chars: u64) -> f32 { 16. + crate::scale::s() * 7.6 * chars as f32 }
/// The short boxes that end a row (its last fields that each say `w`, the hub's `field_w`), their widths in order; empty when the last field
/// does not say it. They go on one line with the row's buttons (`short_line_w`), after any longer box above them.
pub fn short_tail(raw: &Value, n: usize) -> Vec<f32> {
    let ws: Vec<Option<u64>> = (0..n).map(|k| raw["fields"][k]["w"].as_u64().filter(|w| *w > 0)).collect();
    let k = ws.iter().rposition(|w| w.is_none()).map_or(0, |i| i + 1);
    ws[k..].iter().map(|w| short_w(w.unwrap_or(0))).collect()
}
/// The width of the line of short boxes and buttons: each as wide as it is drawn, 4 px between them.
pub fn short_line_w(boxes: &[f32], buttons: &[f32]) -> f32 { let all = boxes.iter().chain(buttons); all.clone().sum::<f32>() + 4. * all.count().saturating_sub(1) as f32 }
pub fn chip_w(label: &str) -> f32 { 24. + crate::scale::s() * label.chars().map(|c| if (c as u32) >= 0x1100 && !c.is_whitespace() { 12.5 } else { 7.6 }).sum::<f32>() }

/// A row's slider (`raw.slider`: either a `local:<name>` setting when `action` is absent, or a hub `setting` when `action == "setting"`):
/// dragged or pressed anywhere on its track, it sets the value at that point, snapped to a step.
#[derive(Clone, Debug, PartialEq)]
pub struct Slider { pub name: String, pub action: Option<String>, pub unit: Option<String>, pub min: u32, pub max: u32, pub step: u32, pub value: u32 }
pub const SLIDER_W: f32 = 220.;
const THUMB: f32 = 14.;
pub fn slider_of(raw: &Value) -> Option<Slider> {
    let o = raw["slider"].as_object()?; let n = |k: &str| o.get(k).and_then(Value::as_u64).map(|v| v as u32);
    let (min, max) = (n("min")?, n("max")?); if max <= min { return None }
    Some(Slider {
        name: o.get("name")?.as_str()?.to_string(),
        action: o.get("action").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
        unit: o.get("unit").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
        min,
        max,
        step: n("step").unwrap_or(1).max(1),
        value: n("value").unwrap_or(min).clamp(min, max),
    })
}
/// Where along the track (0 to 1) a value sits.
pub fn slider_frac(sl: &Slider) -> f32 { (sl.value.clamp(sl.min, sl.max) - sl.min) as f32 / (sl.max - sl.min) as f32 }
/// The value at `x` on a track that starts at `left` and is `w` wide: the thumb's centre runs from half a thumb in to half a thumb from the end.
pub fn slider_at(sl: &Slider, x: f32, left: f32, w: f32) -> u32 {
    let run = (w - THUMB).max(1.); let f = ((x - left - THUMB / 2.) / run).clamp(0., 1.);
    let v = sl.min as f32 + f * (sl.max - sl.min) as f32;
    crate::local::snap(v.round() as u32, (sl.min, sl.max, sl.step))
}
struct SliderDrag(Slider);
struct NoGhost;
impl Render for NoGhost { fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() } }
// each slider's track left edge and width as last drawn (keyed by name), and the value last set (a drag sets it only when it moves to another stop)
thread_local! {
    static SLIDER_BOX: std::cell::RefCell<HashMap<String, (f32, f32)>> = std::cell::RefCell::new(HashMap::new());
    static SLIDER_LAST: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
// the window's text registry while Settings or setup draws (`with_sel`): their words select and copy as a message's do (timeline.rs, "outside")
thread_local! { static SEL: std::cell::RefCell<Option<super::timeline::Reg>> = const { std::cell::RefCell::new(None) }; }
/// Draw Settings or setup (`f`) with their words selectable, as the blocks of `id` (each frame's replace the last; closed, there are none).
pub fn with_sel<R>(reg: &super::timeline::Reg, id: &str, f: impl FnOnce() -> R) -> R {
    SEL.with(|s| *s.borrow_mut() = Some(reg.clone()));
    let out = super::timeline::Registry::scoped(reg, 0, &format!("{}{id}", super::timeline::SET_ID), f);
    SEL.with(|s| *s.borrow_mut() = None); out
}
/// `t` in `d`: selectable text (drag, double/triple click, Copy) in the colour and size `d` gives it; outside `with_sel` plain text.
pub(crate) fn words(cx: &mut Context<Backplane>, light: bool, d: Div, t: String) -> Div {
    let Some(reg) = SEL.with(|s| s.borrow().clone()) else { return d.child(t) };
    d.on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx))).on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
        .on_mouse_move(cx.listener(|this, e, _, cx| this.doc_move(e, cx))).child(super::timeline::line_text(&reg, light, t, ""))
}
fn slider_set(this: &mut Backplane, sl: &Slider, x: f32, cx: &mut Context<Backplane>) {
    let Some((left, w)) = SLIDER_BOX.with(|b| b.borrow().get(&sl.name).copied()) else { return };
    if w <= 0. { return }
    let v = slider_at(sl, x, left, w);
    if SLIDER_LAST.with(|l| l.replace(v)) != v {
        if sl.action.as_deref() == Some("setting") {
            if sl.name == "notify.sound.volume" {
                super::sound::set_volume(v.min(100) as u8);
            }
            if let Some(rows) = this.data["settings"]["rows"].as_array_mut() {
                for r in rows {
                    if r["slider"]["name"].as_str() == Some(sl.name.as_str()) {
                        r["slider"]["value"] = Value::from(v);
                        if sl.name == "notify.sound.volume" {
                            r["note"] = Value::from(if v == 0 { "Muted." } else { "Adjust alert chime loudness." }); // i18n-ok: drawn through tr_lines/trs in row_el
                        }
                    }
                }
            }
            let _ = this.tx.try_send(Command::Action("setting".into(), format!("{}={v}", sl.name)));
            cx.notify();
        } else {
            this.local_press(&sl.name, &v.to_string(), cx);
        }
    }
}
fn slider_el(cx: &mut Context<Backplane>, light: bool, sl: &Slider) -> AnyElement {
    let f = slider_frac(sl);
    let down = sl.clone();
    let box_name = sl.name.clone();
    let n = format!("slider:{}", sl.name);
    // (the edge is where the pointer is: `slider_set` keeps THUMB / 2 clear at both ends)
    super::kit::slide(light, (THUMB / 2. + f * (SLIDER_W - THUMB)) / SLIDER_W).id(SharedString::from(n.clone())).w(px(SLIDER_W)).flex_none().cursor(CursorStyle::ResizeLeftRight)
        .child(canvas(move |b, w, _| { SLIDER_BOX.with(|x| { x.borrow_mut().insert(box_name.clone(), (f32::from(b.left()), f32::from(b.size.width))); }); crate::art::report(&n, b, w.scale_factor()); }, |_, _, _, _| {}).absolute().size_full())
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| { SLIDER_LAST.with(|l| l.set(down.value)); slider_set(this, &down, f32::from(e.position.x), cx) }))
        .on_drag(SliderDrag(sl.clone()), |_, _, _, cx| cx.new(|_| NoGhost))
        .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<SliderDrag>, _, cx| { let sl = e.drag(cx).0.clone(); slider_set(this, &sl, f32::from(e.event.position.x), cx) }))
        .into_any_element()
}
/// Chips as lines no wider than `room` (how many on each).
fn row_fit_lines(room: f32, chips: &[f32]) -> Vec<usize> {
    let mut lines = Vec::new(); let (mut n, mut w) = (0usize, 0.0f32);
    for &c in chips {
        let next = if n == 0 { c } else { w + 4. + c };
        if n > 0 && (next > room || n == CHIPS_PER_LINE && c > SWATCH) { lines.push(n); n = 1; w = c; } else { n += 1; w = next; }
    }
    if n > 0 { lines.push(n); }
    lines
}
/// How a row lays out in `avail` px: whether its controls go under its words (`stack`), and its chips as lines (how many on each), each line
/// no wider than the room it has (a single chip wider than that has a line of its own). `field`/`qr`: the widths of a text field, a QR code.
#[derive(Clone, Debug, PartialEq)]
pub struct RowFit { pub stack: bool, pub lines: Vec<usize> }
pub fn row_fit(avail: f32, chips: &[f32], field: f32, qr: f32) -> RowFit {
    let side = (avail - LABEL_MIN - GAP).min(CONTROLS_MAX);
    let widest = chips.iter().copied().fold(0.0f32, f32::max).max(field).max(qr);
    // beside the words when the widest single control fits there; the chips then wrap within that room
    let stack = widest > side;
    let room = if stack { avail } else { side };
    let lines = row_fit_lines(room, chips);
    // a narrow window: a choice of many lines beside its words goes under them, where it has the whole width
    if !stack && lines.len() > 2 && side < CONTROLS_MAX {
        let under = row_fit_lines(avail, chips);
        if under.len() < lines.len() { return RowFit { stack: true, lines: under } }
    }
    RowFit { stack, lines }
}
/// A row's button as wide as it is drawn: a copy press (`copyable::chip`) carries its icon and keeps the room of the wider of its label and
/// "Copied", so it neither grows under the pointer nor ends past the edge the other buttons share.
pub fn btn_w(b: &Btn) -> f32 {
    match b.action.as_str() {
        "local:theme" => return THEME_TILE * crate::scale::s(),
        "local:app-icon" => return ICON_TILE * crate::scale::s(),
        "local:viewer-bg-color" | "local:accent" => return SWATCH,
        _ => {}
    }
    if b.action != "copy" { return chip_w(&trs(&b.label)) }
    super::copyable::CHIP_ICON + chip_w(&trs(&b.label)).max(chip_w(&trs("Copied")))
}
/// A theme's tile, an app-icon tile, and a colour's square.
const THEME_TILE: f32 = 68.;
const ICON_TILE: f32 = 76.;
const SWATCH: f32 = 26.;
/// The least a text box keeps beside its row's buttons; narrower, the buttons go under it.
pub const FIELD_MIN: f32 = 140.;
/// The width of a row's last text box when its buttons share its line: the room the box would have alone (`field_w`) less the buttons (their
/// widths as `btn_w` estimates them, on the generous side) and a 4 px gap before each; None when that leaves under `FIELD_MIN` (the buttons
/// then go under the box). The line is drawn `field_w` wide, the box taking what the buttons leave, so it is never narrower than this.
pub fn field_beside(field_w: f32, buttons: &[f32]) -> Option<f32> {
    if buttons.is_empty() { return None }
    let w = field_w - buttons.iter().map(|b| b + 4.).sum::<f32>();
    (w >= FIELD_MIN).then_some(w)
}
/// What this device's settings differ in from a fresh install (`fresh`: `device_rows(&Local::default())`), as the hub marks its own rows
/// (host present/settings.rs `mark_changed`): a row whose lit choice is another than the fresh one's (matched by label, and which of the rows with
/// that label it is) gets `changed`, and `reset`, the fresh lit press, when its buttons press the same in both. A shortcut is changed when its key
/// is not its default one, and its Reset puts that one back (`local:shortcut-reset`; "Shortcuts to defaults" puts them all back). The text size
/// has its own Reset, and lights nothing to compare.
pub fn mark_device(rows: &mut [Row], fresh: &[Row]) {
    let nth = |all: &[Row], i: usize| all[..i].iter().filter(|r| r.label == all[i].label).count();
    let lit = |r: &Row| -> Vec<Btn> { r.buttons.iter().filter(|b| b.on).cloned().collect() };
    let presses = |r: &Row| -> Vec<(String, String)> { r.buttons.iter().map(|b| (b.action.clone(), b.value.clone())).collect() };
    let all: &[Row] = rows;
    let marks: Vec<Option<Option<Btn>>> = (0..all.len()).map(|i| {
        let r = &all[i];
        let d = fresh.iter().filter(|f| f.label == r.label).nth(nth(all, i))?;
        if r.buttons.len() == 1 && r.buttons[0].action == "local:shortcut" { return (d.buttons.first().map(|b| &b.label) != Some(&r.buttons[0].label)).then(|| Some(Btn { label: String::new(), action: "local:shortcut-reset".into(), value: r.buttons[0].value.clone(), on: false })) }
        let (now, was) = (lit(r), lit(d));
        let names = |v: &[Btn]| v.iter().map(|b| b.label.clone()).collect::<Vec<_>>();
        if now.is_empty() || was.is_empty() || names(&now) == names(&was) { return None }
        Some((was.len() == 1 && presses(r) == presses(d)).then(|| was[0].clone()))
    }).collect();
    for (r, m) in rows.iter_mut().zip(marks) {
        let Some(m) = m else { continue };
        r.raw["changed"] = Value::Bool(true);
        if let Some(b) = m { r.raw["reset"] = serde_json::json!({"action": b.action, "value": b.value}); }
    }
}
/// The shortcut waiting for its keys (`rec`): its button reads "Type the keys…", lit; a chord refused for one (`note`: its id and why) is that
/// row's note, in the warn tone. Applied after `mark_device`, which compares the keys the buttons name.
pub fn show_recording(rows: &mut [Row], rec: Option<&str>, note: Option<&(String, String)>) {
    for r in rows.iter_mut() {
        let Some(b) = r.buttons.first_mut().filter(|b| b.action == "local:shortcut") else { continue };
        if let Some((_, why)) = note.filter(|(id, _)| *id == b.value) { r.note = why.clone(); r.tone = "warn".into(); }
        /* i18n-ok: drawn through trs by chip_el */ if rec == Some(b.value.as_str()) { b.label = "Type the keys…".into(); b.on = true; }
    }
}
/// A key typed while a shortcut waits for its keys (`SettingsUi::rec`), taken here before any binding sees it (true; false when nothing waits):
/// it becomes the shortcut and the wait ends, or it is refused and the row says why until the next press, or Esc ends the wait (Settings stays
/// open); a modifier alone waits on (`keys::take`).
pub fn recorded(this: &mut Backplane, k: &Keystroke, cx: &mut Context<Backplane>) -> bool {
    let Some(id) = this.screens.settings_ui.rec.clone() else { return false };
    if !is_open(this) { this.screens.settings_ui.rec = None; return false }
    if this.screens.settings_ui.keys {keybinds::record(this,id,k,cx);return true}
    let took = crate::keys::take(&this.local, &id, k);
    let ui = &mut this.screens.settings_ui;
    match took {
        crate::keys::Take::Wait => return true,
        crate::keys::Take::Cancel => { ui.rec = None; ui.rec_note = None; }
        crate::keys::Take::Refuse(why) => ui.rec_note = Some((id, why)),
        crate::keys::Take::Set(key) => { ui.rec = None; ui.rec_note = None; this.local_press("shortcut", &format!("{id}\u{1f}{key}"), cx); }
    }
    cx.notify(); true
}
/// A press anywhere in the dialog ends a shortcut's wait for its keys (a press on a shortcut's button then starts its own). True when one waited.
pub fn end_recording(ui: &mut SettingsUi) -> bool { ui.rec_note = None; ui.rec.take().is_some() }
/// A group's name in the nav: the hub's English name, drawn through its own message (`gpui.settings.group.<name>`) where there is one, so a
/// group is not read as the verb or another screen's word that says the same in English ("Connect").
pub fn group_name(h: &str) -> String {
    let key = format!("gpui.settings.group.{}", h.to_lowercase());
    if crate::i18n::catalog().has_lang(&key, crate::i18n::Lang::En) { crate::i18n::t(&key) } else { trs(h) }
}
/// A page list entry's icon keeps its size and sits on its title's first line; a title too long for the list wraps onto a second line
/// (never cut, never under the icon).
fn nav_icon_el(icon: AnyElement) -> Div { div().flex_shrink_0().mt(px(((13. * NAV_LINE * crate::scale::s() - 16.) / 2.).max(0.))).child(icon) }
fn nav_title(t: &str) -> Div { crate::ui::icon_label().flex_1().child(trs(t)) }
/// A text line's height over its size (gpui's default line height, the golden ratio): the nav's 16 px icon is centred on its title's first
/// line by a margin above it, so the entry is no taller than its title.
const NAV_LINE: f32 = 1.618;
/// An icon (from the set the client carries) for each page.
pub fn nav_icon(page: &str) -> &'static str {
    match page {
        "general" | "appearance" => "sun",
        "accounts" | "@accounts" => "user",
        "enterprise" | "@hubs" => "globe",
        "notifications" => "bell",
        "agents" => "cpu",
        "voice" => "mic",
        "machines" | "devices" => "terminal",
        "editors" | "cad" => "circuit-board",
        "labs" => "flask-conical",
        "about" => "book",
        "threads" => "message-square", "git" => "git-branch", "mcp" => "plug", "skills" => "zap", "writing" => "square-pen", "ordering" => "shopping-cart",
        "network" => "globe", "browser" => "external-link", "keys" => "code", "timezone" => "clock", "rules" => "circle-check", "usage" => "gauge", "privacy" => "file-text",
        "mouse" => "zoom-in", "setup" => "wrench", "developer" => "flask-conical", "@device" => "settings", "@keys" => "settings", "@permissions" => "circle-check", _ => "settings"
    }
}
/// A page's title over its rows: the word the list on the left calls it, and nothing under it.
pub fn page_header(page: &str) -> Option<&'static str> {
    Some(match page {
        /* i18n-ok: drawn through trs by the page's title */ "general" => "General",
        /* i18n-ok: drawn through trs by the page's title */ "accounts" | "@accounts" => "Accounts",
        /* i18n-ok: drawn through trs by the page's title */ "enterprise" | "@hubs" => "Enterprise",
        /* i18n-ok: drawn through trs by the page's title */ "notifications" => "Notifications",
        /* i18n-ok: drawn through trs by the page's title */ "agents" | "@permissions" => "Agents",
        /* i18n-ok: drawn through trs by the page's title */ "voice" => "Voice",
        /* i18n-ok: drawn through trs by the page's title */ "machines" => "Machines",
        /* i18n-ok: drawn through trs by the page's title */ "editors" => "Editors",
        /* i18n-ok: drawn through trs by the page's title */ "labs" => "Labs",
        /* i18n-ok: drawn through trs by the page's title */ "about" => "About",
        _ => return None,
    })
}
/// The titles a hub from before December 2026 gives its pages (a client can be newer than its hub).
/* i18n-ok: page titles matched, not drawn */ const OLD_TITLES: &[(&str, &str)] = &[("Accounts & Providers", "accounts"), ("Enterprise & Cloud", "enterprise"), ("Agents & Permissions", "agents"), ("Voice & Audio", "voice"), ("Machines & Pairing", "machines"), ("Hardware & Editors", "editors"), ("About & System", "about"), ("About and updates", "about"), ("Network and updates", "network")];
/// The hub shows its page menu (rows that are each one `settings-page` button naming a page) or one page (its first row is the way back).
#[derive(Debug, PartialEq)]
pub enum Shown { Menu(Vec<(String, String)>), Page, Other }
pub fn shown(rows: &[Row]) -> Shown {
    let items: Vec<(String, String)> = rows.iter().filter_map(|r| r.buttons.iter().find(|b| b.action == "settings-page" && !b.value.is_empty()).map(|b| (b.value.clone(), r.label.clone()))).collect();
    if items.len() >= 3 && items.len() * 2 >= rows.len() { return Shown::Menu(items); }
    if rows.first().map_or(false, |r| r.buttons.iter().any(|b| b.action == "settings-page" && b.value.is_empty())) { return Shown::Page; }
    Shown::Other
}
fn menu_page(r: &Value) -> Option<String> { r["buttons"].as_array()?.iter().find(|b| b["action"] == "settings-page" && b["value"].as_str().map_or(false, |v| !v.is_empty()))?["value"].as_str().map(str::to_string) }
/// The hub's menu rows' `group` by page (older hubs send none: the nav is then one list).
pub fn menu_groups(rows: &Value) -> HashMap<String, String> {
    rows.as_array().into_iter().flatten().filter_map(|r| Some((menu_page(r)?, r["group"].as_str().filter(|g| !g.is_empty())?.to_string()))).collect()
}
/// What each page holds, by page: its rows' labels (the hub's `words`, one a line) each with its note and its search words (the same line of
/// `notes` and of `also`; older hubs send no notes or no also, and none at all: the search then matches titles only).
pub fn menu_finds(rows: &Value) -> HashMap<String, Vec<Find>> {
    rows.as_array().into_iter().flatten().filter_map(|r| { let words = r["words"].as_str()?; let (mut notes, mut also) = (r["notes"].as_str().unwrap_or("").split('\n'), r["also"].as_str().unwrap_or("").split('\n'));
        Some((menu_page(r)?, words.split('\n').map(|w| Find { label: w.to_string(), note: notes.next().unwrap_or("").to_string(), also: also.next().unwrap_or("").to_string() }).filter(|f| !f.label.is_empty()).collect())) }).collect()
}
/// Each page's other names (the hub's `aka`, one a line: what it was called before the pages were regrouped, or what it holds); older hubs send none.
pub fn menu_akas(rows: &Value) -> HashMap<String, Vec<String>> {
    rows.as_array().into_iter().flatten().filter_map(|r| Some((menu_page(r)?, r["aka"].as_str()?.split('\n').filter(|a| !a.trim().is_empty()).map(str::to_string).collect::<Vec<_>>()))).filter(|(_, a)| !a.is_empty()).collect()
}
/// Stable lowercase slug for a setting row id (`set-row-<slug>`).
pub fn row_slug(label: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in label.chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() { out.push('-'); }
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !out.is_empty() {
            dash = true;
        }
    }
    out
}

/// Split a search query into whitespace-separated lowercase terms.
fn query_terms(q: &str) -> Vec<String> {
    q.trim().to_lowercase().split_whitespace().map(str::to_string).collect()
}

/// The settings of a page the search finds: every whitespace term in `q` must match in the row's label, note, `also` synonyms, or page context,
/// with at least one term matching the row itself. Ranked: label prefix (0) > label contains (1) > synonym (2) > note (3).
pub fn hits(finds: &[Find], q: &str) -> Vec<Found> {
    hits_in(finds, "", &[], q)
}

/// Like `hits`, also considering the holding page's title and `aka` names so queries like `"theme dark"` or `"kicad path"` match rows on that page.
pub fn hits_in(finds: &[Find], page_title: &str, page_akas: &[String], q: &str) -> Vec<Found> {
    let terms = query_terms(q);
    if terms.is_empty() { return vec![]; }
    let q_low = terms.join(" ");
    let page_ctx = std::iter::once(page_title.to_lowercase())
        .chain(std::iter::once(trs(page_title).to_lowercase()))
        .chain(page_akas.iter().flat_map(|a| [a.to_lowercase(), trs(a).to_lowercase()]))
        .collect::<Vec<_>>().join(" ");
    finds.iter().enumerate().filter_map(|(i, f)| {
        let lbl_en = f.label.to_lowercase();
        let lbl_tr = trs(&f.label).to_lowercase();
        let also_low = f.also.to_lowercase();
        let note_en = f.note.to_lowercase();
        let note_tr = trs(&f.note).to_lowercase();
        let in_lbl = |t: &str| !lbl_en.is_empty() && (lbl_en.contains(t) || lbl_tr.contains(t));
        let in_also = |t: &str| !also_low.is_empty() && also_low.contains(t);
        let in_note = |t: &str| !note_en.is_empty() && (note_en.contains(t) || note_tr.contains(t));
        let in_page = |t: &str| !page_ctx.is_empty() && page_ctx.contains(t);
        if !terms.iter().all(|t| in_lbl(t) || in_also(t) || in_note(t) || in_page(t)) { return None; }
        if !terms.iter().any(|t| in_lbl(t) || in_also(t) || in_note(t)) { return None; }
        let all_lbl = terms.iter().all(|t| in_lbl(t));
        let all_syn = terms.iter().all(|t| in_lbl(t) || in_also(t) || in_page(t));
        let (rank, why) = if all_lbl {
            let prefix = lbl_en.starts_with(&q_low) || lbl_tr.starts_with(&q_low)
                || lbl_en.starts_with(&terms[0]) || lbl_tr.starts_with(&terms[0]);
            (if prefix { 0 } else { 1 }, String::new())
        } else if all_syn {
            let why = if also_low.contains(&q_low) {
                q.trim().to_string()
            } else {
                let extra: Vec<&str> = terms.iter().map(String::as_str).filter(|t| !in_lbl(t)).collect();
                if extra.is_empty() { q.trim().to_string() } else { extra.join(" ") }
            };
            (2, why)
        } else {
            (3, String::new())
        };
        let nth = finds[..i].iter().filter(|x| x.label == f.label).count();
        Some(Found { label: f.label.clone(), nth, note: f.note.clone(), row: true, rank, why })
    }).collect()
}
/// A line of the nav: a group's name, or a page (`id`: a hub page, or `@keys`, `@hubs`, `@accounts` for the three that are this app's) with
/// what the search found on it (nothing while nothing is typed).
#[derive(Clone, Debug, PartialEq)]
pub enum NavLine { Head(String), Item { id: String, title: String, hits: Vec<Found> } }
/// The nav with no hub: the canonical pages that hold this device's rows and Hubs/Enterprise.
/* i18n-ok: drawn through trs by row_el, nav_title or the title */ pub const LOCAL_PAGES: &[(&str, &str, &str)] = &[("App", "general", "General"), ("App", "enterprise", "Enterprise"), ("App", "notifications", "Notifications")];
/// Local page aliases for GPUI-owned pages (`@accounts`, `@hubs`, `@keys`) when the hub sends none.
fn local_akas(id: &str) -> Vec<String> {
    match id {
        "@accounts" => /* i18n-ok: search words, never drawn */ ["API key", "Token", "Secret", "Credentials", "Login", "Sign in", "Provider", "Claude", "Codex", "Antigravity", "Grok", "OpenAI"].iter().map(|s| (*s).to_string()).collect(),
        "@hubs" => /* i18n-ok: search words, never drawn */ ["Remote hub", "Connect", "Server URL", "Proxy", "Address"].iter().map(|s| (*s).to_string()).collect(),
        "@keys" => /* i18n-ok: search words, never drawn */ ["Shortcuts", "Keybindings", "Hotkeys"].iter().map(|s| (*s).to_string()).collect(),
        _ => vec![],
    }
}
/// The nav as drawn: the hub's pages in its order under its group names, this app's placed among them: Accounts before Agents, Keyboard before
/// Mouse and trackpad, Hubs after Machines (a hub without the page they follow, an older one, has them at the end under "This device", with
/// any page of `LOCAL_PAGES` it does not serve). No hub: `LOCAL_PAGES`. A search keeps every page where it is and says what it found on each: the
/// settings that match (the hub's `finds` or this device's rows on that page, `device`), else the page itself when its title or other name
/// (`akas`) does. A hub that names no groups (an older one) lists its pages under "All devices (hub)".
pub fn nav_lines(nav: &[(String, String)], groups: &HashMap<String, String>, finds: &HashMap<String, Vec<Find>>, akas: &HashMap<String, Vec<String>>, device: &HashMap<String, Vec<Find>>, q: &str) -> Vec<NavLine> {
    /* i18n-ok: drawn through trs by row_el, nav_title or the title */ const HUB: &str = "All devices (hub)";
    /* i18n-ok: drawn through trs by row_el, nav_title or the title */ const HERE: &str = "This device";
    let none: Vec<Find> = Vec::new();
    // this device's rows first, as the page draws them
    let pairs = |id: &str| -> Vec<Find> { device.get(id).unwrap_or(&none).iter().chain(finds.get(id).unwrap_or(&none)).cloned().collect() };
    let terms = query_terms(q);
    let q_low = terms.join(" ");
    let mut out: Vec<NavLine> = Vec::new(); let mut last = String::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut put = |head: &str, id: &str, title: &str, pairs: &[Find]| {
        if !seen.insert(id.to_string()) { return; }
        let mut page_akas = akas.get(id).cloned().unwrap_or_default();
        if page_akas.is_empty() { page_akas = local_akas(id); }
        let mut found = hits_in(pairs, title, &page_akas, q);
        if found.is_empty() && !terms.is_empty() {
            let t_en = title.to_lowercase();
            let t_tr = trs(title).to_lowercase();
            let in_title = |t: &str| t_en.contains(t) || t_tr.contains(t);
            let aka_ctx = page_akas.iter().flat_map(|a| [a.to_lowercase(), trs(a).to_lowercase()]).collect::<Vec<_>>().join(" ");
            if terms.iter().all(|t| in_title(t) || aka_ctx.contains(t)) {
                let why = if terms.iter().all(|t| in_title(t)) {
                    String::new()
                } else if aka_ctx.contains(&q_low) {
                    q.trim().to_string()
                } else {
                    terms.iter().map(String::as_str).filter(|t| !in_title(t)).collect::<Vec<_>>().join(" ")
                };
                found.push(Found { label: title.to_string(), nth: 0, note: String::new(), row: false, rank: 4, why });
            }
        }
        if last != head { last = head.to_string(); out.push(NavLine::Head(head.to_string())); }
        out.push(NavLine::Item { id: id.to_string(), title: title.to_string(), hits: found });
    };
    if nav.is_empty() { for (head, id, title) in LOCAL_PAGES { put(head, id, title, &pairs(id)); } return out }
    let has = |p: &str| nav.iter().any(|(id, _)| id == p);
    let unified = has("general") && has("accounts") && has("enterprise");
    for (page, title) in nav {
        let head = groups.get(page).map_or(HUB, String::as_str);
        if !unified {
            if page == "agents" {
                /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if !has("accounts") { put(head, "@accounts", "Accounts", &[]); }
                /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if !has("permissions") { put(head, "@permissions", "Permissions", &[]); }
            }
            /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if page == "mouse" { put(head, "@keys", "Keyboard", &pairs("@keys")); }
        }
        put(head, page, title, &pairs(page));
        if unified && page=="general" {put(head,"@keys","Keybinds",&pairs("@keys"));} // i18n-ok: title drawn through trs
        if !unified {
            /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if page == "machines" && !has("enterprise") && !has("hubs") { put(head, "@hubs", "Hubs", &[]); }
        }
    }
    if !unified {
        if !has("agents") {
            /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if !has("accounts") { put(HERE, "@accounts", "Accounts", &[]); }
            /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if !has("permissions") { put(HERE, "@permissions", "Permissions", &[]); }
        }
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if !has("mouse") { put(HERE, "@keys", "Keyboard", &pairs("@keys")); }
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if !has("machines") && !has("enterprise") && !has("hubs") { put(HERE, "@hubs", "Hubs", &[]); }
        /* i18n-ok: drawn through trs by nav_title */ for (_, id, title) in [("General", "appearance", "Appearance"), ("General", "notifications", "Notifications"), ("System", "privacy", "Privacy")] {
            if !has(id) { put(HERE, id, title, &pairs(id)); }
        }
    }
    out
}
/// What the search found, sorted by match quality (`rank`: label prefix > label contains > synonym > note > page) while keeping nav order within each tier.
pub fn found(lines: &[NavLine]) -> Vec<(String, String, Found)> {
    let mut out: Vec<(String, String, Found)> = lines.iter().flat_map(|l| match l {
        NavLine::Item { id, title, hits } => hits.iter().map(|h| (id.clone(), title.clone(), h.clone())).collect(),
        _ => vec![],
    }).collect();
    out.sort_by_key(|(_, _, f)| (f.rank, !f.row));
    out
}
/// Plain words the search also finds this device's rows by, keyed by label (the hub's rows have theirs in `also`).
/* i18n-ok: search words, never drawn */ const DEVICE_ALSO: &[(&str, &str)] = &[("Language", "locale japanese spanish english translate"), ("Text size", "font size scale zoom bigger smaller text"), ("Font", "typeface mono sans font family"), ("3D renderer", "gpu igpu dgpu vulkan dedicated integrated cpu graphics 3d viewer"), ("Sidebar width", "narrower wider layout panel"), ("Opens on", "start launch startup"), ("Desktop notifications", "alerts popup toast sound"), ("Streamer mode", "hide private recording obs stream redact"), ("Theme", "dark mode light mode colours colors appearance workbench matte"), ("Accent", "accent colour color orange blue green cyan purple red pink amber"), ("App icon", "dock icon badge logo ghostty studio classic blueprint enig gold black green silver monochrome")];
/// What the search looks through of this device's rows (`device_rows`), by the page that holds them (`device_section`).
pub fn device_finds(rows: &[Row]) -> HashMap<String, Vec<Find>> {
    let also = |l: &str| DEVICE_ALSO.iter().find(|(k, _)| *k == l).map_or("", |(_, a)| *a).to_string();
    ["general", "notifications", "appearance", "privacy", "@keys"].into_iter().map(|p| (p.to_string(), device_section(p, rows).iter().filter(|r| !r.label.is_empty()).map(|r| Find { label: r.label.clone(), note: r.note.clone(), also: also(&r.label) }).collect())).collect()
}
/// The page that holds each section of `device_rows`, by its heading.
/* i18n-ok: section headings matched, not drawn */ const DEVICE_PAGES: &[(&str, &str)] = &[("Appearance", "general"), ("Layout", "general"), ("Streaming", "general"), ("Notifications", "notifications"), ("Keyboard shortcuts", "@keys")];
/// This device's rows on General that are under its first fold (`DEVICE_FOLD`).
/* i18n-ok: drawn through trs by fold_el */ const DEVICE_FOLD: &str = "Display & 3D";
/* i18n-ok: row labels matched, not drawn */ const DEVICE_ADV_LABELS: &[&str] = &["3D viewer background", "Custom background colour", "3D renderer", "Sidebar width", "Opens on"];
/// This device's rows on `page` (a canonical page id, or legacy `@keys`/`appearance`/`privacy`), in their order.
pub fn device_section(page: &str, rows: &[Row]) -> Vec<Row> {
    let mut at = ""; let mut sec = ""; let mut out: Vec<Row> = Vec::new();
    for r in rows {
        if r.buttons.is_empty() && r.note.is_empty() {
            if let Some((h, p)) = DEVICE_PAGES.iter().find(|(h, _)| *h == r.label) {
                sec = *h;
                at = *p;
                continue;
            }
        }
        let matches = match page {
            "general" => at == "general",
            "notifications" => at == "notifications",
            /* i18n-ok: section heading matched, not drawn */ "appearance" => matches!(sec, "Appearance" | "Layout"),
            "privacy" => sec == "Streaming",
            "@keys" => sec == "Keyboard shortcuts",
            _ => false,
        };
        if matches {
            let mut row = r.clone();
            if page == "general" && DEVICE_ADV_LABELS.contains(&row.label.as_str()) {
                if !out.iter().any(is_fold) { out.push(Row { label: DEVICE_FOLD.into(), local: true, raw: serde_json::json!({"adv": true, "fold": true}), ..Default::default() }); }
                row.raw["adv"] = Value::Bool(true);
            }
            out.push(row);
        }
    }
    if page == "@keys" {
        let (mut v, fixed): (Vec<Row>, Vec<Row>) = out.into_iter().partition(|r| !r.buttons.is_empty());
        v.sort_by_key(|r| !r.buttons.iter().any(|b| b.action == "local:shortcuts-reset"));
        v.extend(fixed.into_iter().map(|mut r| { r.raw["adv"] = Value::Bool(true); r }));
        return v;
    }
    out
}
/// Whether a row is marked rarely needed (the hub's `adv`, or this device's fixed keys): drawn under the page's Advanced fold.
pub fn is_adv(r: &Row) -> bool { r.raw["adv"] == true }
/// A section heading (a label and nothing else, or a paragraph that opens a group: the hub's `intro`), not a setting: the Advanced fold counts the settings only.
/// Whether a row has the box before its label: a step of a set-up list (`step`) or one of a list of ready and not ready (`mark`).
pub fn marked(raw: &Value) -> bool { raw["step"].is_string() || raw["mark"].is_string() }
pub fn is_heading(r: &Row) -> bool { r.raw["intro"] == true || r.raw["head"] == true || r.raw["step"].is_null() && r.kind.is_empty() && r.note.is_empty() && r.buttons.is_empty() && r.fields.is_empty() && r.qr.is_empty() && r.raw["slider"].is_null() && !r.raw["select"].is_object() }
/// A heading that opens a fold of its own among a page's rarely needed rows (the hub's `fold`), its note the line at the fold's right.
pub fn is_fold(r: &Row) -> bool { r.raw["fold"] == true && is_adv(r) }
/// One fold line of a page: `key` is its place in `SettingsUi::adv`, `sum` what stands at its right (how it is set now; empty: how many settings it
/// holds), `rows` the rows it holds, by their place in the page's list.
#[derive(Debug, Clone, PartialEq)]
pub struct Fold { pub key: String, pub label: String, pub sum: String, pub rows: Vec<usize> }
/// The folds over a page's rarely needed rows `folded`: one for each `fold` heading, and "Advanced" over those before the first (all of them from a
/// hub that marks none). Folds of one name (a page's own and the hub's) are one.
pub fn folds(page: &str, list: &[Row], folded: &[usize]) -> Vec<Fold> {
    let mut out: Vec<Fold> = vec![];
    let (mut at, mut own): (Option<usize>, bool) = (None, false); // `own`: the fold being filled is this device's
    for &i in folded {
        let r = &list[i];
        let named = is_fold(r).then(|| r.label.as_str());
        /* i18n-ok: drawn through trs by fold_el */ let label = match (named, at) { (Some(l), _) => l, (None, Some(_)) if r.local || !own => "", _ => "Advanced" };
        if !label.is_empty() {
            // a named fold is its own even beside one of its name (two machines called alike); what has no name shares the one Advanced
            let same = out.iter().filter(|f| f.label == label).count();
            at = Some(if same > 0 && named.is_none() { out.iter().position(|f| f.label == label).unwrap_or(0) } else {
                out.push(Fold { key: if same == 0 { format!("{page}/{label}") } else { format!("{page}/{label}#{same}") }, label: label.into(), sum: String::new(), rows: vec![] }); out.len() - 1 });
            own = r.local;
        }
        let f = &mut out[at.unwrap_or(0)];
        if named.is_some() { if !r.note.is_empty() { f.sum = r.note.clone(); } } else { f.rows.push(i); }
    }
    out.retain(|f| !f.rows.is_empty());
    out
}
/// Whether a fold is opened: the page's key opens every fold of it (the e2e drivers' `set-adv:<page>`), a fold's own key turns that one over.
pub fn fold_opened(adv: &HashSet<String>, page: &str, key: &str) -> bool { adv.contains(page) != adv.contains(key) }
/// Open one fold, whatever its page's key says.
pub fn open_fold(adv: &mut HashSet<String>, page: &str, key: &str) { if !fold_opened(adv, page, key) && !adv.remove(key) { adv.insert(key.to_string()); } }
/// Whether a fold over `rows` is drawn open: it was opened, or a search is typed that one of its rows matches.
pub fn adv_open(rows: &[Row], q: &str, opened: bool) -> bool {
    opened || !hits(&rows.iter().filter(|r| is_adv(r) && !r.label.is_empty()).map(|r| Find { label: r.label.clone(), note: r.note.clone(), also: String::new() }).collect::<Vec<_>>(), q).is_empty()
}

pub struct FieldSlot { pub input: Entity<Composer>, pub vault: bool, pub hub: String, echo: Echo, pending: Option<String>, timer: bool, /** why this masked box's Save was not taken: said at its row until the next Save */ pub why: Option<String> }

impl FieldSlot { fn remember(&mut self, t: &str) { self.echo.remember(t); } }

/// The settings fields that hold a path or a short value: one line tall, beside their row's button (the rest, words to write, wrap).
/// An always-on machine's address and code too, and setup's boxes of that kind (`ob*`: the first project's folder, where KiCad and FreeCAD
/// are, the always-on address and code), so a box keeps its height while a path is typed and the button beside it stays where it was.
pub const ONE_LINE: &[&str] = &["local-editor", "kpath", "fpath", "scpath", "tzname", "whurl", "whsec", "bstart", "qfrom", "qto", "maddr", "mcode", "kname", "aonaddr", "aoncode",
    "obproject", "obkicad", "obfreecad", "obaonaddr", "obaoncode", "skname", "skdesc", "skpath", "skgit", "skref", "sksub", "sikeys", "sicode"];
/// One composer per field name. A form field's typing goes out as `bfield`, coalesced (the first change at once, the rest the newest after
/// 30 ms); the hub's value is taken only when it is a real change. A vault field holds its text here and sends nothing until Save.
pub fn sync(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let rows = parse(&this.data["settings"]);
    sync_nav(this, &rows, cx);
    let mut want: Vec<Field> = rows.into_iter().flat_map(|r| r.fields).collect();
    if is_open(this) { want.push(editor_field(&this.local)); }
    want.extend(super::bots::form_fields(&this.data)); want.extend(super::swarm::form_fields(&this.data)); want.extend(super::panels::form_fields(&this.data)); want.extend(super::tools::form_fields(&this.data)); want.extend(super::onboard::form_fields(&this.data)); want.extend(super::sidebox::form_fields(&this.data));
    let owner = (this.hubs.first().map(|h| h.key.clone()).unwrap_or_default(), string(&this.data["bot"], "id"));
    let same_bot = !owner.1.is_empty() && this.screens.bot_owner == owner;
    this.screens.bot_owner = owner;
    this.screens.fields.retain(|n, slot| {
        // These local fields send only on an explicit press. Generic names such as
        // hk.name must never carry over to another bot, even on the same tab.
        if slot.vault && ["bp.", "hk.", "tk.", "sp."].iter().any(|p| n.starts_with(p)) {
            same_bot && (want.iter().any(|f| f.name == *n) || slot.input.read(cx).content.as_ref() != slot.hub)
        } else { want.iter().any(|f| f.name == *n) }
    });
    for f in want {
        if let Some(slot) = this.screens.fields.get_mut(&f.name) {
            if slot.vault || slot.hub == f.value { continue; }
            slot.hub = f.value.clone();
            let typed = slot.input.read(cx).content.to_string();
            if slot.echo.on_hub(&f.value, &typed) { let (input, v) = (slot.input.clone(), f.value.clone()); slot.remember(&v); input.update(cx, |i, cx| i.set(v, cx)); }
            continue;
        }
        let input = cx.new(|cx| Composer::with_context(cx, "AskInput"));
        let (hint, secret, v) = (f.hint.clone(), f.secret, f.value.clone());
        // a row's rename box is one row tall: a long title wrapped to three, drawn over the rows above and below it; so is a box for a path or
        // a short value beside its row's button (`ONE_LINE`)
        let one_row = f.name == "title" || ONE_LINE.contains(&f.name.as_str()) || f.name == "safind" || f.name.starts_with("smfind.");
        input.update(cx, |i, cx| { i.set_placeholder(&trs(&hint)); i.masked = secret; if one_row { i.max_lines = 1.; } else if f.name == super::onboard_steps::PROMPT { i.max_lines = super::onboard_steps::PROMPT_LINES.1; } i.set(v, cx); });
        let field = f.clone();
        if !f.vault {
            cx.observe(&input, move |this, input, cx| {
                let text = input.read(cx).content.to_string();
                this.post_typed(&field.name, &text);
                let Some(slot) = this.screens.fields.get_mut(&field.name) else { return };
                if slot.echo.sent() == text { return; }
                if field.name == "local-editor" {
                    slot.remember(&text);
                    this.local.editor = text;
                    this.local.save();
                    cx.notify();
                    return;
                }
                slot.pending = Some(text);
                cx.notify(); // the cat beside a name box follows each letter (screens/catpick.rs)
                send_field(this, &field, cx);
            }).detach();
        } else if f.name == "safind" || f.name.starts_with("smfind.") {
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
        }
        let sname = f.name.clone();
        cx.subscribe(&input, move |this, _, ev: &ComposerEvent, cx| match ev {
            ComposerEvent::Submit => submit(this, &sname, cx),
            ComposerEvent::Image { .. } if sname == "rpost" => this.attach_event(ev, cx),
            _ => {}
        }).detach();
        this.screens.fields.insert(f.name.clone(), FieldSlot { input, vault: f.vault, hub: f.value.clone(), echo: Echo::new(&f.value), pending: None, timer: false, why: None });
    }
}

/// Keep the nav's pages from the hub's menu, open the first page when the dialog opens on the menu, and own the search box.
fn sync_nav(this: &mut Backplane, rows: &[Row], cx: &mut Context<Backplane>) {
    // (while this device's pages are open with no hub page, the page chosen stays: Notifications pressed before the hub answered, or no hub)
    if !this.data["settings"].is_object() { let ui = &mut this.screens.settings_ui; if !ui.open_local { ui.page.clear(); } ui.auto = false; ui.shown.clear(); return; }
    if this.screens.settings_ui.search.is_none() {
        keybinds::setup(this,cx);
        let input = cx.new(|cx| Composer::one_row(cx, "AskInput"));
        // (popup_open: Up and Down move the results' highlight instead of the caret)
        input.update(cx, |i, _| { i.set_placeholder(&trs("Search")); i.popup_open = true; });
        cx.observe(&input, |this, input, cx| { let q = input.read(cx).content.to_string(); if q != this.screens.settings_ui.q { searched(this, q); cx.notify(); } }).detach();
        // Enter opens the result highlighted (the first one found unless Up or Down moved it); Up and Down move the highlight
        cx.subscribe(&input, |this, _, ev: &ComposerEvent, cx| match ev {
            ComposerEvent::Submit => { let r = results(this); if let Some((page, _, f)) = r.get(this.screens.settings_ui.hit.min(r.len().saturating_sub(1))).cloned() { open_hit(this, &page, &f, cx); } }
            ComposerEvent::PopupMove(d) => {
                let n = results(this).len(); let ui = &mut this.screens.settings_ui;
                if n == 0 || !results_shown(ui) { return }
                ui.hit = (ui.hit as i32 + d).clamp(0, n as i32 - 1) as usize; ui.scroll.scroll_to_item(1 + ui.hit); cx.notify();
            }
            _ => {}
        }).detach();
        // a rig's shot of the search (`BACKPLANE_GPUI_SETTINGS_Q`): the box opens holding it
        if let Some(q) = std::env::var("BACKPLANE_GPUI_SETTINGS_Q").ok().filter(|q| !q.is_empty()) { input.update(cx, |i, cx| i.set(q, cx)); }
        this.screens.settings_ui.search = Some(input);
    }
    if let Shown::Menu(items) = shown(rows) {
        let (groups, finds, akas) = (menu_groups(&this.data["settings"]["rows"]), menu_finds(&this.data["settings"]["rows"]), menu_akas(&this.data["settings"]["rows"]));
        let ui = &mut this.screens.settings_ui;
        ui.nav = items; ui.groups = groups; ui.finds = finds; ui.akas = akas;
        // the hub's menu while the dialog opens: the page already shown (Appearance, or one pressed before the hub answered) is asked for, else the first
        if !ui.auto { ui.auto = true; let p = if ui.nav.iter().any(|(id, _)| *id == ui.page) { Some(ui.page.clone()) } else { ui.nav.first().map(|(p, _)| p.clone()) };
            if let Some(p) = p { ui.page = p.clone(); let _ = this.tx.try_send(Command::Action("settings-page".into(), p)); } }
    }
    if matches!(shown(rows), Shown::Page) {
        let ui = &mut this.screens.settings_ui; let t = rows.first().map(|r| r.label.clone()).unwrap_or_default(); let hp = hub_page(&ui.nav, &t);
        if !ui.auto {
            // the dialog opens on the page chosen here (Appearance from the gear), not on the one the hub kept from last time; a page the hub
            // opened itself (nothing chosen here) is taken. Not knowing the hub's pages yet, its menu is asked for first (and the Menu case above goes on)
            ui.auto = true;
            if ui.page.is_empty() { ui.page = hp.clone().unwrap_or_default(); }
            else if hp.as_deref() != Some(ui.page.as_str()) {
                let p = if ui.nav.iter().any(|(id, _)| *id == ui.page) { ui.page.clone() } else { ui.auto = false; String::new() };
                let _ = this.tx.try_send(Command::Action("settings-page".into(), p));
            }
        } else if ui.shown != t { if let Some(p) = hp { ui.page = p; } } // the hub moved to another page (an answer, a link, the hub's own move)
        // another page: it opens at its top
        let ui = &mut this.screens.settings_ui; if ui.shown != t { ui.shown = t; to_top(ui); }
    }
}

/// Send the newest pending text of a field if there is no window running; start the 30 ms window. `sent` moves only when the send worked.
fn send_field(this: &mut Backplane, f: &Field, cx: &mut Context<Backplane>) {
    let Some(slot) = this.screens.fields.get_mut(&f.name) else { return };
    if slot.timer { return; }
    let Some(text) = slot.pending.take() else { return };
    if text == slot.echo.sent() { return; }
    let Some(cmd) = change(f, &text) else { return };
    match this.tx.try_send(cmd) { Ok(_) => slot.remember(&text), Err(_) => slot.pending = Some(text) }
    slot.timer = true;
    let f = f.clone();
    cx.spawn(async move |weak, cx| {
        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
        let _ = weak.update(cx, |this, cx| {
            if let Some(s) = this.screens.fields.get_mut(&f.name) { s.timer = false; }
            send_field(this, &f, cx);
        });
    }).detach();
}

/// A nav entry's element id: one per entry (`keys` = API keys, `@keys` = Keyboard).
fn nav_el_id(id: &str) -> String { format!("set-nav-{id}") }
/// Send every field's pending (coalesced) text now: called before any button action, so a fast press never overtakes the last keystrokes.
/// A hub page of the nav, chosen (a click, or the e2e `click` on `set-nav:<page>`): what is typed goes first, then the hub is asked for the page.
pub fn go_page(this: &mut Backplane, p: &str) { flush_fields(this); this.screens.focus_settings = true; let ui = &mut this.screens.settings_ui; ui.refused = None; ui.keys = false; ui.hubs = false; ui.accounts = false; ui.permissions = false; ui.page = p.to_string(); ui.landed = true; ui.lit = None; super::dropdown::close(&mut ui.select); end_recording(ui); to_top(ui); let _ = this.tx.try_send(Command::Action("settings-page".into(), p.to_string()));
    if p == "usage" || p == "accounts" { super::accounts::list(this); super::accounts::refresh_usage(this); }
    if p == "agents" { let _ = this.tx.try_send(crate::approval_cards_view::fetch_grants_cmd()); }
    if p == "notifications" { super::notify_diag::request_status(&this.tx); } }
/// Where the gear opens Settings: the page it was on when it shut (`left`, this run of the app), else General.
pub fn reopen(left: &str) -> (String, bool, bool, bool) {
    match left { "" => ("general".into(), false, false, false), "@keys" => ("general".into(), true, false, false), "@hubs" => ("enterprise".into(), false, false, false),
        "@accounts" => ("accounts".into(), false, false, false), p => (p.to_string(), false, false, false) }
}
/// A page of the nav, chosen: maps legacy `@accounts`/`@hubs`/`@permissions`/`@device` onto the 9 canonical pages when unified.
pub fn open_nav(this: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    let unified = this.screens.settings_ui.nav.iter().any(|(p, _)| p == "general");
    let id = match id {
        "@device" => if unified { "general" } else { "appearance" },
        "@accounts" if unified => "accounts",
        "@hubs" if unified => "enterprise",
        "@permissions" if unified => "agents",

        o => o,
    };
    if !id.starts_with('@') {
        go_page(this, id);
        if id == "accounts" { super::accounts::open_page(this, cx); }
        if id == "enterprise" { super::enterprise::open_page(this, cx); }
        cx.notify();
        return;
    }
    flush_fields(this); this.screens.focus_settings = true;
    let ui = &mut this.screens.settings_ui; ui.refused = None; ui.keys = id == "@keys"; ui.hubs = id == "@hubs"; ui.accounts = id == "@accounts"; ui.permissions = id == "@permissions"; ui.landed = true; ui.lit = None; super::dropdown::close(&mut ui.select); end_recording(ui); to_top(ui);
    if id == "@keys" {keybinds::fetch(this);}
    if id == "@accounts" { super::accounts::open_page(this, cx); }
    if id == "@permissions" { let _ = this.tx.try_send(crate::approval_cards_view::fetch_grants_cmd()); }
    cx.notify();
}
/// Open Settings directly to the Permissions grants page (used by the approval grant strip's Change link).
pub fn open_permissions(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if !is_open(this) { this.open_settings(cx); }
    open_nav(this, "@permissions", cx);
}
/// The rows scrolled back to their top: a page opens there, never at the offset the page before had.
fn to_top(ui: &SettingsUi) { ui.scroll.set_offset(point(px(0.), px(0.))); }
/// Whether the page area lists the search's results: something is typed and no result or page was opened since.
pub fn results_shown(ui: &SettingsUi) -> bool { !ui.q.trim().is_empty() && !ui.landed }
/// The search changed to `q`: the results show (from their top, the page's place kept) while it holds something, the page again once it is empty.
fn searched(this: &mut Backplane, q: String) {
    let ui = &mut this.screens.settings_ui; let before = results_shown(ui);
    ui.q = q; ui.landed = false; ui.hit = 0;
    let now = results_shown(ui);
    if !before && now { ui.page_at = Some(ui.scroll.offset()); to_top(ui); }
    if before && !now { if let Some(at) = ui.page_at.take() { ui.scroll.set_offset(at); } }
}
/// Esc while the search holds something empties it (the page shows again, the row a result lit no longer lit); a second Esc shuts Settings.
pub fn escape_search(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    if !is_open(this) || this.screens.settings_ui.q.is_empty() { return false }
    let ui = &mut this.screens.settings_ui; ui.lit = None; ui.pending = None;
    match this.screens.settings_ui.search.clone() { Some(input) => input.update(cx, |i, cx| i.set(String::new(), cx)), None => searched(this, String::new()) }
    cx.notify(); true
}
/// What the search finds now, in the nav's order (`found`): the page area's results, and what Enter, Up and Down move through.
pub fn results(this: &Backplane) -> Vec<(String, String, Found)> {
    let ui = &this.screens.settings_ui;
    found(&nav_lines(if this.data["settings"].is_object() { &ui.nav } else { &[] }, &ui.groups, &ui.finds, &ui.akas, &device_finds(&device_rows(&this.local)), &ui.q))
}
/// A result pressed (or Enter): its page opens (the one already open keeps its place), the search text stays; a row is then scrolled into
/// view and lit once the page draws it (`land`), its Advanced fold opened if it is under it.
pub fn open_hit(this: &mut Backplane, page: &str, f: &Found, cx: &mut Context<Backplane>) {
    if current(this) == page { let ui = &mut this.screens.settings_ui; ui.landed = true; if let Some(at) = ui.page_at.take() { ui.scroll.set_offset(at); } } else { open_nav(this, page, cx); }
    let ui = &mut this.screens.settings_ui; ui.page_at = None;
    ui.pending = f.row.then(|| (page.to_string(), f.label.clone(), f.nth));
    cx.notify();
}
/// The page shown now: one of this app's (`@keys`, `@hubs`, `@accounts`) or the hub's (`page_shown`).
pub fn current(this: &Backplane) -> String {
    let ui = &this.screens.settings_ui;
    if ui.accounts { return "@accounts".into() } if ui.hubs { return "@hubs".into() }
    let rows = parse(&this.data["settings"]);
    let on_page = this.data["settings"].is_object() && !ui.keys && matches!(shown(&rows), Shown::Page) && !hub_behind(ui, &rows[0].label);
    page_shown(ui, if on_page { rows[0].label.as_str() } else { "" }, ui.keys)
}
/// Which row of `list` is the `nth` (from 0) with this label.
pub fn nth_row(list: &[Row], label: &str, nth: usize) -> Option<usize> { list.iter().enumerate().filter(|(_, r)| r.label == label).nth(nth).map(|(i, _)| i) }
/// The child of the rows' scroll that draws row `at` of a page's `list` (`page_rows`): the title comes first, then a page's own words (`sub`),
/// then what is drawn over the rows (`top`: Usage's limit bars, one child), the rows above the fold, the fold line and the folded rows.
pub fn row_child(list: &[Row], at: usize, sub: bool, top: usize) -> usize {
    let k = if is_adv(&list[at]) { list.iter().filter(|r| !is_adv(r)).count() + 1 + list[..at].iter().filter(|r| is_adv(r)).count() } else { list[..at].iter().filter(|r| !is_adv(r)).count() };
    1 + sub as usize + top + k
}
/// Focus Settings' search input on the next frame (Ctrl/Cmd+F while Settings is open, or after clearing via the × button).
pub fn focus_search(this: &mut Backplane, cx: &mut Context<Backplane>) {
    this.screens.settings_ui.focus_search = true;
    cx.notify();
}
/// A pressed result's row, once its page draws it: the fold it is under opened, the row lit for `LIT_MS` (one timer; nothing repaints
/// meanwhile) and, after this frame has laid the page out, scrolled to (only when it is not wholly in view: then with the row above it at the
/// top). Until then it waits: the hub's rows arrive after the page is pressed. A row the page does not have once its rows are there is let go.
pub fn land(this: &mut Backplane, window: &mut Window, cx: &mut Context<Backplane>) {
    if is_open(this) {
        let on_notify_page = this.screens.settings_ui.page == "notifications"
            || this.data["settings"]["page"].as_str() == Some("notifications");
        if on_notify_page && !this.screens.settings_ui.keys && !this.screens.settings_ui.hubs && !this.screens.settings_ui.accounts && !this.screens.settings_ui.permissions {
            super::notify_diag::ensure_loaded(&this.tx);
        }
    }
    if std::mem::take(&mut this.screens.settings_ui.focus_search) && is_open(this) {
        if let Some(input) = this.screens.settings_ui.search.clone() {
            window.focus(&input.focus_handle(cx));
            input.update(cx, |c, cx| c.select_everything(cx));
        }
    }
    let Some((page, label, nth)) = this.screens.settings_ui.pending.clone() else { return };
    if !is_open(this) || results_shown(&this.screens.settings_ui) { this.screens.settings_ui.pending = None; return }
    let pr = page_rows(&this.data["settings"], &this.screens.settings_ui, &this.local, &device_rows(&this.local));
    if pr.page != page { return }
    // Keybinds draws its own list: the action is searched for there
    if page == "@keys" { this.screens.settings_ui.pending = None; keybinds::find(this, &label, cx); return }
    let Some(at) = nth_row(&pr.list, &label, nth) else { if pr.on_page || !this.data["settings"].is_object() || page.starts_with('@') { this.screens.settings_ui.pending = None; } return };
    let ui = &mut this.screens.settings_ui; ui.pending = None;
    if is_adv(&pr.list[at]) {
        let folded: Vec<usize> = (0..pr.list.len()).filter(|&i| is_adv(&pr.list[i])).collect();
        if let Some(f) = folds(&page, &pr.list, &folded).iter().find(|f| f.rows.contains(&at)) { open_fold(&mut ui.adv, &page, &f.key); }
    }
    // Section cards nest several settings under one scroll child. Anchor the
    // actual row after opening Advanced, even when it is far down the page.
    // Custom pages can supply their own rows outside render_sectioned.
    ui.row_anchor = (!ui.accounts && !ui.hubs && !ui.permissions && page != "notifications")
        .then(|| ScrollAnchor::for_handle(ui.scroll.clone()));
    ui.lit_gen += 1; let mine = ui.lit_gen; ui.lit = Some((page.clone(), label, nth));
    if let Some(anchor) = &ui.row_anchor {
        anchor.scroll_to(window, cx);
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    } else {
        let ix = row_child(&pr.list, at, page == "@keys", matches!(page.as_str(), "usage" | "accounts" | "enterprise") as usize);
        cx.on_next_frame(window, move |this, _, cx| {
            let s = &this.screens.settings_ui.scroll;
            let Some(b) = s.bounds_for_item(ix) else { s.scroll_to_item(ix); cx.notify(); return };
            let (vp, y) = (s.bounds(), s.offset().y);
            if b.top() + y >= vp.top() && b.bottom() + y <= vp.bottom() { return }
            s.scroll_to_top_of_item(ix.saturating_sub(1)); cx.notify();
        });
    }
    cx.spawn(async move |weak, cx| {
        cx.background_executor().timer(std::time::Duration::from_millis(LIT_MS)).await;
        let _ = weak.update(cx, |this, cx| { let ui = &mut this.screens.settings_ui; if ui.lit_gen == mine { ui.lit = None; cx.notify(); } });
    }).detach();
}
/// A fold pressed (`<page>/<name>`), or every fold of a page (`<page>`: its own keys are let go, so all of them follow it): open or shut, kept while the app runs.
pub fn toggle_adv(this: &mut Backplane, key: &str, cx: &mut Context<Backplane>) {
    let a = &mut this.screens.settings_ui.adv;
    if !a.remove(key) { a.insert(key.to_string()); }
    if !key.contains('/') { let own = format!("{key}/"); a.retain(|k| !k.starts_with(&own)); }
    cx.notify();
}
pub fn flush_fields(this: &mut Backplane) {
    let names: Vec<String> = this.screens.fields.iter().filter(|(_, s)| !s.vault && s.pending.is_some()).map(|(n, _)| n.clone()).collect();
    for n in names {
        let Some(slot) = this.screens.fields.get_mut(&n) else { continue };
        let Some(text) = slot.pending.take() else { continue };
        if text == slot.echo.sent() { continue; }
        match this.tx.try_send(field_command(&n, &text)) { Ok(_) => slot.remember(&text), Err(_) => slot.pending = Some(text) }
    }
}

/// A new to-do on its way: its request, its thread, its words, and when.
pub struct TodoSent { id: u64, thread: String, text: String, at: std::time::Instant }
/// These requests' numbers: an answer is told from any other's by them.
const TODO_ASK: u64 = 1 << 53;
/// Pressed again before the answer: still one to-do. (An answer the line lost does not stop it for good.)
fn todo_waits(sent: Option<&TodoSent>, thread: &str, text: &str) -> bool {
    sent.is_some_and(|s| s.thread == thread && s.text == text && s.at.elapsed() < std::time::Duration::from_secs(10))
}
/// Add (or Enter) on the to-do list's new-step box. The words stay in it until the hub has them.
pub fn send_todo(this: &mut Backplane, cx: &mut Context<Backplane>) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(TODO_ASK);
    let Some(input) = this.screens.fields.get("todonew").map(|s| s.input.clone()) else { return };
    let (thread, text) = (super::attach::raw_id(&this.selected).to_string(), input.read(cx).content.trim().to_string());
    if thread.is_empty() || text.is_empty() || todo_waits(this.screens.todo_sent.as_ref(), &thread, &text) { return; }
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let p = serde_json::json!({"thread": thread, "op": "add", "id": "", "text": text});
    if this.tx.try_send(Command::Ask("todos.edit".into(), p, id)).is_err() { this.note = trs("The hub is not reachable. Try again."); return cx.notify() }
    this.screens.todo_sent = Some(TodoSent { id, thread, text, at: std::time::Instant::now() });
    cx.notify();
}
/// The hub's answer to `send_todo`: added, the box is empty again, unless it holds other words by now; refused, they stay and the hub's words are shown.
/// True when it was one of ours.
pub fn todo_answered(this: &mut Backplane, id: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    if id >> 48 != TODO_ASK >> 48 { return false }
    let Some(sent) = this.screens.todo_sent.take_if(|s| s.id == id) else { return true };
    if reply["ok"] != true { this.error = trs(&crate::hub::rpc_error(reply)); }
    // (whatever thread is on show: they share the box)
    else if let Some(input) = this.screens.fields.get("todonew").map(|s| s.input.clone()) {
        if input.read(cx).content.trim() == sent.text { input.update(cx, |i, cx| i.set(String::new(), cx)); }
    }
    cx.notify();
    true
}

/// Enter in a typed field: a room's or a remote bot's post box sends, as on the window.
/// What Enter in the masked box saves: the hub's packed Save of the open `thread.secretBox` (None when no box is open).
pub fn secret_enter(data: &Value) -> Option<String> { Some(string(&data["thread"]["secretBox"], "save")).filter(|s| !s.is_empty()) }

pub fn submit(this: &mut Backplane, name: &str, cx: &mut Context<Backplane>) {
    if (name.starts_with("ob") || (name == "sval" && this.data["tour"].is_object())) && super::onboard::submit(this, name, cx) { return }
    if super::bots::form_submit(this, name, cx) { return } // Enter in the New bot / New room form: its Create / Save
    match name { "rpost" => super::bots::send_post(this, "rpost", "room-post", cx), "rtext" => super::bots::send_post(this, "rtext", "remote-send", cx), "title" => { // Enter in the rename box saves, as its Rename button does (nothing for a blank title)
            let id = string(&this.data["renaming"], "id");
            let text = this.screens.fields.get("title").map(|s| s.input.read(cx).content.to_string()).unwrap_or_default();
            if let Some(c) = super::tools::rename_save(&id, &text) { flush_fields(this); let _ = this.tx.try_send(c); cx.notify(); }
        }
        // Enter in a settings field is its row's Save
        "whurl" | "whsec" | "tzname" | "qfrom" | "qto" | "bstart" => { flush_fields(this); let (a, v) = match name { "whurl" => ("hook-url", ""), "whsec" => ("hook-secret", ""), "tzname" => ("tz-set", ""), "bstart" => ("browser-start", "save"), _ => ("notify-quiet", "save") }; let _ = this.tx.try_send(Command::Action(a.into(), v.into())); cx.notify(); }
        // Enter in the masked box (the name or the value) is its Save
        /* i18n-ok: a button the row draws through trs */ "sname" | "sval" if secret_enter(&this.data).is_some() && enter_press(&masked_rows(&this.data), name).is_none() => if let Some(packed) = secret_enter(&this.data) { save_vault(this, &Btn { label: "Save".into(), action: "secret-save".into(), value: packed, on: true }, cx); },
        "todonew" => send_todo(this, cx),
        n if n.starts_with("todo.") => { flush_fields(this); let _ = this.tx.try_send(Command::Action("todo-text".into(), n[5..].to_string())); cx.notify(); }
        n => if let Some(a) = n.strip_prefix("sp.") { super::bots::send_space(this, a, cx) }
            else if let Some(b) = enter_press(&parse(&this.data["settings"]), n)
                .or_else(|| this.data["tour"].is_object().then(|| enter_press(&parse(&serde_json::json!({"rows": this.data["tour"]["rows"]})), n)).flatten())
            { on_press(this, &b, cx) } }
}
/// What Enter in a Settings box presses: its row's button when the row has just one (KiCad's path and Set, a machine's address and Connect),
/// or, in a row's masked box, the Save (or Send) beside it.
pub fn enter_press(rows: &[Row], field: &str) -> Option<Btn> {
    let r = rows.iter().find(|r| r.fields.iter().any(|f| f.name == field))?;
    if r.buttons.len() == 1 { return r.buttons.first().cloned() }
    let masked = r.fields.iter().any(|f| f.name == field && f.secret && f.vault);
    r.buttons.iter().find(|b| masked && is_vault_save(b)).cloned()
}

/// The rows that can have a masked box: Settings', then setup's.
pub fn masked_rows(data: &Value) -> Vec<Row> {
    let mut rows = parse(&data["settings"]);
    rows.extend(parse(&serde_json::json!({"rows": data["tour"]["rows"]})));
    rows
}
/// The masked box a vault Save stands beside: its own row's, whatever its name is. None: no row has this Save (the chat's own secret box).
pub fn own_box<'a>(rows: &'a [Row], save: &Btn) -> Option<&'a Field> {
    rows.iter().filter(|r| r.buttons.iter().any(|b| is_vault_save(b) && b.value == save.value)).find_map(|r| r.fields.iter().find(|f| f.secret && f.vault))
}
const BOX_TAG: &str = "vault:";
/// The tag of a request that carries a row's masked box: it names the box, so the answer finds it whatever else was sent meanwhile. Tags are
/// `'static`; one is kept for each box name (a handful in a window's life).
pub fn box_tag(field: &str) -> &'static str {
    static TAGS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut tags = TAGS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = tags.iter().copied().find(|t| t.strip_prefix(BOX_TAG) == Some(field)) { return t }
    let t: &'static str = Box::leak(format!("{BOX_TAG}{field}").into_boxed_str());
    tags.push(t); t
}
/// Says at a masked box's row why its Save was not taken (beside the page's title when the row is gone by then).
fn say_at(this: &mut Backplane, field: &str, why: &str) {
    match this.screens.fields.get_mut(field) { Some(slot) => slot.why = Some(trs(why)), None => this.screens.settings_ui.refused = Some(trs(why)) }
}

/// A vault Save: the text is the masked box's of the button's own row (`own_box`), or the chat's secret box's (`sval`); it leaves in one request
/// straight to the hub, and only that box is emptied (history too), only when the hub accepted it. Nothing sent says why: at the row, or for
/// an API key and the chat's box through the hub, as the phones do (`key-err`, `secret-err`).
pub fn save_vault(this: &mut Backplane, b: &Btn, cx: &mut Context<Backplane>) {
    let key = b.value.starts_with("@apikey\u{1f}");
    // a sign-in panel's box: trimmed and sent straight to machines.page.act, emptied once the hub took it; any refusal shows in the Settings header
    if let Some(field) = signin_field(&b.value) {
        if this.screens.settings_ui.in_flight.is_pending(&b.action, &b.value) { return; }
        let Some(input) = this.screens.fields.get(field).map(|s| s.input.clone()) else { return };
        let value = input.read(cx).content.to_string();
        match save_request(&b.value, "", &value) {
            Err(why) => this.screens.settings_ui.refused = Some(trs(why)),
            Ok((m, p)) => {
                let tag = if field == "sicode" { "signin-code" } else { "signin" };
                /* i18n-ok: drawn through trs */ if this.tx.try_send(Command::Rpc(m, Secret(p), tag)).is_err() {
                    this.screens.settings_ui.refused = Some(trs("The hub is not reachable. Try again."));
                } else {
                    this.screens.settings_ui.in_flight.start(&b.action, &b.value, String::new(), Some(tag));
                }
            }
        }
        cx.notify(); return;
    }
    let rows = masked_rows(&this.data);
    let row_box = own_box(&rows, b).map(|f| f.name.clone()).filter(|_| !key);
    if let Some(field) = row_box {
        let Some(slot) = this.screens.fields.get_mut(&field) else { return };
        slot.why = None;
        let value = slot.input.read(cx).content.to_string();
        match save_request(&b.value, "", &value) {
            Err(why) => say_at(this, &field, why),
            // the box is kept until the hub's answer (rpc_done)
            /* i18n-ok: drawn through trs by say_at */ Ok((m, p)) => if this.tx.try_send(Command::Rpc(m, Secret(p), box_tag(&field))).is_err() { say_at(this, &field, "The hub is not reachable. Try again."); }
        }
        cx.notify(); return;
    }
    let (field, name, err) = if key { ("kval", "kname", "key-err") } else { ("sval", "sname", "secret-err") };
    let say = |this: &mut Backplane, why: &str| { let _ = this.tx.try_send(Command::Action(err.into(), why.into())); };
    let Some(input) = this.screens.fields.get(field).map(|s| s.input.clone()) else { return };
    let typed_name = this.screens.fields.get(name).map(|s| s.input.read(cx).content.to_string()).unwrap_or_default();
    let value = input.read(cx).content.to_string();
    match save_request(&b.value, &typed_name, &value) {
        Err(why) => say(this, why),
        Ok((m, p)) => {
            let tag = if key { "key" } else { "secret" };
            // the field is kept until the hub's answer (rpc_done): accepted empties it and shuts the form, refused says why
            /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if this.tx.try_send(Command::Rpc(m, Secret(p), tag)).is_err() { say(this, "The hub is not reachable. Try again."); }
        }
    }
    cx.notify();
}

/// Why the hub refused a request: its `error` is a plain string (`{"ok":false,"error":"..."}`); an object with `message` or `code` is read too.
pub fn reply_error(x: &Value) -> String {
    let e = &x["error"];
    e.as_str().or_else(|| e["message"].as_str()).or_else(|| e["code"].as_str()).unwrap_or("").to_string()
}

/// Outcome of a `signin` / `signin-code` RPC: clears `refused` and returns the field name to empty on ok,
/// or sets `refused` to the hub's reason (or a fallback) on failure.
pub fn signin_rpc_outcome(tag: &str, ok: bool, why: &str, refused: &mut Option<String>) -> Option<&'static str> {
    let field = match tag { "signin" => "sikeys", "signin-code" => "sicode", _ => return None };
    if ok {
        *refused = None;
        Some(field)
    } else {
        /* i18n-ok: drawn through trs */
        *refused = Some(if why.is_empty() { trs("The hub refused that.") } else { trs(why) });
        None
    }
}

/// The hub answered a direct request: a secret's outcome is shown by the client (`secret-sent` shuts the box, `secret-err` says why).
pub fn rpc_done(this: &mut Backplane, tag: &str, ok: bool, why: &str, cx: &mut Context<Backplane>) {
    if tag == "browser" { if !ok { if let Some((_, page)) = &this.screens.browser { let page = page.clone(); page.update(cx, |p, cx| p.open_failed(why, cx)); } } return; }
    if tag == "cef" { if !ok { if let Some((_, page)) = &this.screens.browser { let page = page.clone(); page.update(cx, |p, cx| p.cef_attach_failed(why, cx)); } } return; }
    if tag == "botedit" { super::bots::persona_answered(ok, why, &string(&this.data["bot"], "id")); return cx.notify(); }
    if tag.starts_with("hook") { return super::bots::hook_done(this, tag, ok, why, cx); }
    if tag == "signin" || tag == "signin-code" {
        this.screens.settings_ui.in_flight.finish_rpc(tag);
        if let Some(field) = signin_rpc_outcome(tag, ok, why, &mut this.screens.settings_ui.refused) {
            if let Some(input) = this.screens.fields.get(field).map(|s| s.input.clone()) { input.update(cx, |i, cx| i.set(String::new(), cx)); }
        }
        cx.notify();
        return;
    }
    if let Some(field) = tag.strip_prefix(BOX_TAG) {
        // a row's own masked box: only it is emptied, and only now that the hub has the value; a refusal keeps it, to be corrected and sent again
        /* i18n-ok: drawn through trs by say_at */ if !ok { say_at(this, field, if why.is_empty() { "The hub refused that." } else { why }); }
        else if let Some(slot) = this.screens.fields.get_mut(field) { slot.why = None; slot.input.clone().update(cx, |i, cx| i.set(String::new(), cx)); }
        cx.notify();
        return;
    }
    let (name, sent, err) = match tag { "key" => ("kval", "key-sent", "key-err"), "secret" => ("sval", "secret-sent", "secret-err"), _ => return };
    /* i18n-ok: drawn through trs by row_el, nav_title or the title */ let (a, v) = if ok { (sent, String::new()) } else { (err, if why.is_empty() { format!("The hub refused the {}", if tag == "key" { "key" } else { "secret" }) } else { why.to_string() }) };
    // the typed value is kept until the hub accepted it, so a refusal can be corrected and sent again
    if ok { if let Some(input) = this.screens.fields.get(name).map(|s| s.input.clone()) { input.update(cx, |i, cx| i.set(String::new(), cx)); } }
    let _ = this.tx.try_send(Command::Action(a.into(), v));
}

/// A QR code's module size, and its drawn width: `n` modules and the four-module quiet zone on both sides (the row is laid out for this width;
/// counting the quiet zone once pushed the right column 16 px past the dialog's edge, the code and the chips under it cut off).
const QR_CELL: f32 = 4.0;
pub fn qr_w(n: usize) -> f32 { (n as f32 + 8.) * QR_CELL }
/// A QR code as scanners read it in either theme: dark modules on white with the four-module quiet zone the standard asks for (a light
/// code on the dark theme's background, as it was drawn, is one many phone scanners do not read at all).
fn qr(_light: bool, lines: &[String]) -> AnyElement {
    let n = lines.len(); let cell = QR_CELL;
    let (dark, bg) = (gpui::rgb(0x000000), gpui::rgb(0xffffff));
    let rows: Vec<Vec<bool>> = lines.iter().map(|l| l.chars().map(|c| c == '1').collect()).collect();
    div().p(px(4.0 * cell)).bg(bg).child(canvas(|_, _, _| (), move |bounds, _, window, _| {
        for (y, row) in rows.iter().enumerate() { for (x, on) in row.iter().enumerate() {
            if *on { window.paint_quad(fill(Bounds::new(point(bounds.left() + px(x as f32 * cell), bounds.top() + px(y as f32 * cell)), size(px(cell), px(cell))), dark)); }
        } }
    }).size(px(n as f32 * cell))).into_any_element()
}

/// The overlay's structure as one JSON text: each row's label, whether it has a note, its buttons (label, action, value, on) and field names. No field values.
pub fn structure(settings: &Value) -> String {
    let rows: Vec<Value> = parse(settings).iter().map(|r| serde_json::json!({"label": r.label, "note": !r.note.is_empty(), "buttons": r.buttons.iter().map(|b| serde_json::json!([b.label, b.action, b.value, b.on])).collect::<Vec<_>>(), "fields": r.fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>(), "qr": !r.qr.is_empty()})).collect();
    serde_json::json!({"keys": settings.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(), "rows": rows}).to_string()
}

/// Provider and VM phases are host state. An unfamiliar phase has no badge.
fn setup_status(row: &Value) -> Option<(&'static str, &'static str)> {
    let phase = row["phase"].as_str()?;
    if row["vmId"].is_string() {
        return Some(match phase {
            "available" => ("machines.setup.ui.available","dim"), "connecting" => ("machines.setup.ui.connecting","warn"),
            "failed" => ("machines.setup.ui.failed","bad"), "paired" => ("machines.setup.ui.paired","ok"), _ => return None,
        })
    }
    if !row["provider"].is_string() {
        return match phase {
            "retrying" => Some(("machines.setup.ui.reconnecting", "warn")),
            _ => None,
        };
    }
    Some(match phase {
        "absent" => ("machines.setup.ui.absent","dim"), "installing" => ("machines.setup.ui.installing","warn"),
        "installed" => ("machines.setup.ui.installed","dim"), "signing-in" => ("machines.setup.ui.signing","warn"),
        "oauth" | "device-code" => ("machines.setup.ui.waiting","warn"), "verifying" => ("machines.setup.ui.verifying","warn"),
        "signed-in" => ("machines.setup.ui.signed","ok"), "failed" => ("machines.setup.ui.failed","bad"), _ => return None,
    })
}

/// How far a `sub` row is set in from its rule.
const SUB_IN: f32 = 15.;
/// The most chips on one line of a row's controls.
const CHIPS_PER_LINE: usize = 6;
/// A hub row as a dialog row: label and muted note on the left, the controls on the right, a hairline under it. A row that is only a label is a
/// section heading, and so is a paragraph that opens a group (the hub's `intro`), its words under it; a label and a note with nothing to press or
/// type is a paragraph. The last text box and the row's buttons share a line (`field_beside`). A row the hub (or `mark_device`) says is
/// `changed` has a mark after its label, and Reset when it says how (`reset`).
/// `avail`: the width the row is laid out in (`Fit::rows`); `row_fit` decides from it whether the controls go beside the words or under them.
pub(crate) fn row_el(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, select_ui: Option<&super::dropdown::SelectUi>, in_flight: Option<&ActionPending>, term: &super::term::Term, r: &Row, i: usize, avail: f32) -> AnyElement {
    row_el_styled(cx, light, fields, select_ui, in_flight, term, r, i, avail, false, false)
}

/// Renders a Settings row either standalone (`in_card == false`, e.g. setup/onboard) or cleanly inside a `#13161b` section card (`in_card == true`).
fn row_el_styled(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, select_ui: Option<&super::dropdown::SelectUi>, in_flight: Option<&ActionPending>, term: &super::term::Term, r: &Row, i: usize, avail: f32, in_card: bool, is_last: bool) -> AnyElement {
    // a row that is the body of the one above it (the hub's `sub`: a machine's sign-in panel under its step): the row as usual, set in by the
    // step's mark with a rule down its left
    if r.raw["sub"] == true { let mut inner = r.clone(); inner.raw["sub"] = Value::Bool(false); let e = row_el_styled(cx, light, fields, select_ui, in_flight, term, &inner, i, avail - SUB_IN - 13., false, false);
        return div().ml(px(6.)).pl(px(SUB_IN)).border_l_1().border_color(theme::color(light, "rule")).child(e).into_any_element() }
    // a row drawn inside the card above it (a server's details): the row as usual, framed as the card's continuation
    if r.raw["in"] == true { let mut inner = r.clone(); inner.raw["in"] = Value::Bool(false); let e = row_el_styled(cx, light, fields, select_ui, in_flight, term, &inner, i, avail - 26., false, false); return super::cards::inside(light, e, r.kind == "actions") }
    if !r.kind.is_empty() { if let Some(e) = super::cards::el(cx, light, fields, in_flight, r, i, avail) { return e } }
    let mut display = std::borrow::Cow::Borrowed(r);
    if crate::streamer::is_on() && r.label == "Code for this computer" {
        display.to_mut().note = crate::i18n::t("gpui.streamer.qr");
    }
    if let Some(code) = r.raw["deviceCode"].as_str().filter(|s| !s.is_empty()) {
        display.to_mut().buttons.retain(|b| !(b.action == "copy" && b.value == code));
    }
    if r.raw["signinTerm"].is_object() {
        display.to_mut().buttons.retain(|b| b.action != "machine-signin-term");
    }
    if r.raw["scope"] == "synced" && r.raw["provider"] == "claude" && display.note.is_empty() {
        display.to_mut().note = crate::i18n::t("machines.setup.ui.sync");
    }
    if display.buttons.iter().any(|b| b.action == "machine-home" && b.value == "back") && !display.note.contains("Move back") {
        display.to_mut().note.push('\n');
        display.to_mut().note.push_str(&crate::i18n::t("machines.setup.ui.moveback"));
    }
    let r = &display;
    let c = |n: &str| theme::color(light, n);
    // a share of something (the hub's `meter`, 0 to 1): its name, a bar and its words on one line; every bar as wide as the next, so a list of them compares
    if let Some(m) = r.raw["meter"].as_f64().filter(|_| r.buttons.is_empty() && r.fields.is_empty()) {
        let tone = match r.tone.as_str() { "warn" => "warn", "bad" => "bad", _ => "accent" };
        return div().py(px(5.)).when(in_card, |d| d.px_4()).when(!is_last, |d| d.border_b_1().border_color(c("line"))).flex().items_center().gap_3().text_size(crate::scale::tpx(12.))
            .child(words(cx, light, div().w(relative(0.34)).flex_none().text_color(c("text")), trs(&r.label)))
            .child(div().w(relative(0.15)).flex_none().h(px(4.)).bg(c("bg")).child(div().h_full().bg(c(tone)).w(relative(m.clamp(0., 1.) as f32))))
            .child(words(cx, light, div().flex_1().min_w_0().text_right().text_color(c(if tone == "accent" { "dim" } else { tone })), tr_lines(&r.note))).into_any_element()
    }
    let has_field = r.fields.iter().any(|f| fields.contains_key(&f.name));
    let select = select_ui.and_then(|_| super::dropdown::parse(&r.raw));
    let has_ctrl_box = has_field || select.is_some();
    let slider = slider_of(&r.raw);
    let controls = !r.buttons.is_empty() || has_ctrl_box || !r.qr.is_empty() || slider.is_some();
    if !controls && r.note.is_empty() && r.raw["step"].is_null() && setup_status(&r.raw).is_none() && !r.raw["readiness"].is_object() {
        return section_micro_head(light, &trs(&r.label), None);
    }
    // a paragraph that opens a group: uppercase section micro-header with crisp 1-line dim subtitle
    if r.raw["intro"] == true && !controls {
        return section_micro_head(light, &trs(&r.label), Some(trs(&r.note)));
    }
    // when a row provides a searchable `select` dropdown (e.g. Time zone, Microphone), suppress the fallback chip wall
    let show_buttons = select.is_none() && !r.buttons.is_empty();
    // a text field takes the room the controls have beside the words (a folder path or an address is longer than 260 px, and wrapped in the field)
    let field_w = (avail - LABEL_MIN - GAP).clamp(240., CONTROLS_MAX).min(avail);
    let btn_ws: Vec<f32> = if show_buttons { r.buttons.iter().map(btn_w).collect() } else { vec![] };
    // short boxes (the hub's `w`: quiet hours' From and Until, a pairing code) at their own width on one line with the buttons, at the right
    // edge the row's chips share; a longer box before them keeps its own line above (`short_tail`)
    let short = if slider.is_none() { short_tail(&r.raw, r.fields.len()) } else { vec![] };
    let tail_at = r.fields.len() - short.len();
    let short = if r.fields[tail_at..].iter().all(|f| fields.contains_key(&f.name)) { short } else { vec![] };
    let line_w = if short.is_empty() { 0. } else { short_line_w(&short, &btn_ws) };
    // the last box and the buttons on one line, the box less the buttons' width (KiCad's path and Set); too narrow, the buttons go under it
    let beside = if !r.fields.iter().any(|f| f.name == "local-editor") && slider.is_none() && short.is_empty() && show_buttons && r.fields.last().map_or(false, |f| fields.contains_key(&f.name)) { field_beside(field_w, &btn_ws) } else { None };
    let toggle = if slider.is_none() && beside.is_none() && short.is_empty() && show_buttons { on_off_switch(&r.buttons) } else { None };
    // a slider and its buttons are one line: the slider then the chips; a toggle switch is compact + any trailing button
    let widths: Vec<f32> = if slider.is_some() || beside.is_some() || !short.is_empty() || !show_buttons { vec![] }
        else if let Some((_, _, extra)) = &toggle { extra.iter().map(btn_w).chain(std::iter::once(super::kit::switch_w())).collect() }
        else { btn_ws };
    // the room the boxes take: a long box's, or the short line's alone
    let field_room = if short.is_empty() { field_w } else if tail_at == 0 { line_w } else { field_w.max(line_w) };
    let slider_unit_w = slider.as_ref().and_then(|s| s.unit.as_deref()).map_or(0., |_| 8. + 38. * crate::scale::s());
    let slider_w = slider.as_ref().map_or(0., |_| SLIDER_W + slider_unit_w + r.buttons.iter().map(|b| 8. + chip_w(&trs(&b.label))).sum::<f32>());
    let RowFit { stack, lines } = row_fit(avail, &widths, if has_ctrl_box { field_room } else { slider_w }, if r.qr.is_empty() { 0. } else { qr_w(r.qr.len()) });
    // the words keep their least width beside the controls (never squeezed to a letter a line), or the whole row's under a stack
    let mut left = div().flex().flex_col().gap(px(3.)).min_w_0();
    // beside the controls, the words get the row's width less the controls' (their widest line, field or QR code), as a fixed width: a flex
    // share alone let a long note be measured wider than its column in setup's page, and run on under the button
    let right_w = { let mut at = 0; let mut w = 0f32; for &n in &lines { w = w.max(widths[at..at + n].iter().sum::<f32>() + 4. * (n.max(1) - 1) as f32); at += n; }
        w.max(if has_ctrl_box { field_room } else { slider_w }).max(if r.qr.is_empty() { 0. } else { qr_w(r.qr.len()) }) };
    left = if stack { left.w_full() } else { left.flex_none().w(px((avail - GAP - right_w).max(LABEL_MIN))) };
    if !r.label.is_empty() {
        let label = words(cx, light, div().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::MEDIUM).text_color(c("text")), trs(&r.label));
        // a step of a set-up list (the hub's `step`): a tick in a filled box when done, an empty box when still to do, before its label
        // the same box for a row that is one of a list where some are ready and some are not (the hub's `mark`: setup's agents): a tick for
        // one that is ready, an empty box for one that is not. Its label keeps its colour: a ready one is what the person came to see.
        let label = match r.raw["step"].as_str().map(|st| (st, true)).or_else(|| r.raw["mark"].as_str().map(|st| (st, false))) {
            Some((st, quiet)) => { let done = st == "done";
                let failed = matches!(r.raw["phase"].as_str(), Some("failed" | "refused"));
                let mark = div().flex_none().size(crate::scale::tpx(14.)).mt(px(2.)).flex().items_center().justify_center().border_1().border_color(c(if done { "ok" } else if failed { "bad" } else { "rule" })).when(done, |d| d.child(crate::art::icon("check", 10., c("ok"))));
                div().flex().items_start().gap_2().child(mark).child(label.min_w_0().when(done && quiet, |d| d.text_color(c("dim")))) }
            None => label,
        };
        let label = if r.raw["beta"] == true {
            div().flex().items_center().gap_2().child(label.min_w_0())
                .child(div().flex_none().px_1().border_1().border_color(c("accent"))
                    .text_size(crate::scale::tpx(10.5)).text_color(c("accent")).child(trs("Beta")))
        } else { label };
        // changed from what a fresh install has: a mark after the label on its line, and Reset when the row says what puts it back (the label stays where it is)
        left = if r.raw["changed"] != true || r.buttons.iter().any(|b| b.action == "local:streamer") { left.child(label) } else {
            let mut line = div().flex().items_center().gap_2().text_size(crate::scale::tpx(13.)).child(label.min_w_0()).child(div().flex_none().size(px(6.)).bg(c("accent")));
            if let Some(rs) = r.raw["reset"].as_object() {
                /* i18n-ok: drawn through trs below */ let b = Btn { label: "Reset".into(), action: rs.get("action").and_then(Value::as_str).unwrap_or("").into(), value: rs.get("value").and_then(Value::as_str).unwrap_or("").into(), on: false };
                let d = div().id(SharedString::from(format!("set-reset-{i}"))).flex_none().text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(|s| s.underline().text_color(c("text")));
                let d = if crate::art::rects_on() { let n = format!("btn:reset:{}", b.value); d.relative().child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&n, r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { d };
                line = line.child(d.child(trs(&b.label)).on_click(cx.listener(move |this, _, _, cx| on_press(this, &b, cx))));
            }
            left.child(line)
        };
    }
    if let Some((status,tone)) = setup_status(&r.raw) {
        let badge = div().flex().items_center().gap_1().px_2().py(px(2.)).bg(c("bg")).border_1().border_color(c(tone)).text_color(c(tone)).text_size(crate::scale::tpx(10.5)).child(crate::i18n::t(status));
        left = left.child(div().flex().child(badge));
    }
    if let Some(code) = r.raw["deviceCode"].as_str().filter(|s| !s.is_empty() && r.raw["phase"] == "device-code") {
        let id = SharedString::from(format!("device-code-{i}"));
        let copy = super::copyable::chip(div().id(id.clone()).px_2().py_1().cursor_pointer(), light, trs("Copy"), id, code.to_owned(), cx);
        left = left.child(div().flex().items_center().gap_2().child(div().flex_none().whitespace_nowrap().px_2().py_1()
            .border_1().border_color(c("line")).bg(c("bg")).font(crate::art::mono_font()).text_size(crate::scale::tpx(20.)).child(if crate::streamer::is_on() { crate::streamer::HIDDEN.to_owned() } else { code.to_owned() })).child(copy));
    }
    let readiness = &r.raw["readiness"];
    for (n,check) in readiness["checks"].as_array().into_iter().flatten().enumerate() {
        let (mark,tone) = match check["done"].as_bool() { Some(true) => ("machines.setup.ui.ready","ok"), Some(false) => ("machines.setup.ui.attention","bad"), None => ("machines.setup.ui.unknown","dim") };
        let mut line = div().flex().items_center().gap_2().text_size(crate::scale::tpx(12.)).when(check["done"] == true, |d| d.child(crate::art::icon("check", 12., c("ok")))).child(trs(check["label"].as_str().unwrap_or(""))).when(check["done"] != true, |d| d.child(div().text_color(c(tone)).child(crate::i18n::t(mark))));
        for (j,b) in check["buttons"].as_array().into_iter().flatten().enumerate() {
            if b["action"] == "machine-signin-open" && b["destination"].as_str().is_some_and(|d| Some(d) != b["value"].as_str()) { continue }
            let btn = Btn {label:string(b,"label"), action:string(b,"action"), value:string(b,"value"), on:false};
            line = line.child(chip_el(cx,light,i,1000+n*32+j,&btn,false,in_flight));
        }
        left = left.child(line);
    }
    for (key,label) in [("moves","machines.setup.ui.moves"),("stays","machines.setup.ui.stays")] {
        if let Some(items) = readiness[key].as_array().filter(|v| !v.is_empty()) {
            left = left.child(div().mt_1().text_size(crate::scale::tpx(12.)).font_weight(FontWeight::BOLD).child(crate::i18n::t(label)))
                .child(words(cx,light,div().text_size(crate::scale::tpx(12.)).text_color(c("dim")),items.iter().filter_map(Value::as_str).map(trs).collect::<Vec<_>>().join(" · ")));
        }
    }
    let note_text = r.note.lines().filter(|line| !(readiness.is_object() && (line.starts_with("Moves to ") || line.starts_with("Stays on "))) && !r.raw["deviceCode"].as_str().is_some_and(|code| !code.is_empty() && line.contains(code))).collect::<Vec<_>>().join("\n");
    if !note_text.is_empty() {
        let note = words(cx, light, div().text_size(crate::scale::tpx(12.)).text_color(c(match r.tone.as_str() { "warn" => "warn", "bad" => "bad", "ok" => "ok", _ => "dim" })).when(marked(&r.raw), |d| d.pl(crate::scale::tpx(22.))), tr_lines(&note_text));
        // a value to copy (the hub's `copy`: a path, an id, a link): its copy button shows while the pointer is on the row
        left = match r.raw["copy"].as_str().filter(|v| !v.is_empty()) { Some(v) => left.child(super::copyable::value(light, format!("set-note-{i}"), note, v.to_string(), false, cx)), None => left.child(note) };
    }
    // why the Save of this row's masked box was not taken
    for why in r.fields.iter().filter_map(|f| fields.get(&f.name).and_then(|s| s.why.clone())) {
        left = left.child(words(cx, light, div().text_size(crate::scale::tpx(12.)).text_color(c("bad")), why));
    }
    // a download's share done (setup's and Settings' KiCad install): a thin bar under the words
    if let Some(p) = r.raw["progress"].as_f64() {
        let p = p.clamp(0., 1.) as f32;
        let fill = if r.raw["phase"] == "retrying" { c("warn") } else { c("accent") };
        left = left.child(div().id(SharedString::from(format!("row-progress-{i}"))).mt_1().h(px(4.)).w_full().max_w(px(360.)).bg(c("bg")).border_1().border_color(c("line"))
            .child(div().h_full().bg(fill).w(relative(p))));
    }
    // a quiet way out under the words (not a button: the row's own action, or none, stays the thing to press)
    if let Some(l) = r.raw["sublink"].as_object() {
        let b = Btn { label: l.get("label").and_then(|v| v.as_str()).unwrap_or("").into(), action: l.get("action").and_then(|v| v.as_str()).unwrap_or("").into(), value: l.get("value").and_then(|v| v.as_str()).unwrap_or("").into(), on: false };
        let id = SharedString::from(format!("btn:{}:{}", b.action, b.value)); let label = trs(&b.label); let b2 = b.clone();
        let d = div().id(id).mt_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).underline().cursor_pointer().hover(|x| x.text_color(c("text")));
        let d = if crate::art::rects_on() { let n = format!("btn:{}:{}", b.action, b.value); d.relative().child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&n, r, w.scale_factor())).absolute().size_full()) } else { d };
        left = left.child(div().flex().child(d.child(label).on_click(cx.listener(move |this, _, _, cx| on_press(this, &b2, cx)))));
    }
    let mut right = if stack { div().flex().flex_col().items_start().gap_2().max_w_full() } else { div().flex().flex_col().items_end().gap_2().flex_shrink_0().max_w(px(CONTROLS_MAX)) };
    if let (Some(sel), Some(su)) = (&select, select_ui) {
        right = right.child(super::dropdown::control(cx, light, sel, su, field_w));
    }
    let last = r.fields.len().saturating_sub(1);
    for (k, f) in r.fields.iter().enumerate() {
        if !short.is_empty() && k >= tail_at { break }
        let Some(slot) = fields.get(&f.name) else { continue };
        match beside.filter(|_| k == last) {
            Some(w) => right = right.child(div().w(px(field_w)).max_w_full().flex().items_center().gap_1()
                .child(div().flex_1().min_w(px(w.min(FIELD_MIN))).px_2().py(px(5.)).map(|d| super::kit::well(light, d)).child(slot.input.clone()))
                .children(r.buttons.iter().enumerate().map(|(j, b)| chip_el(cx, light, i, j, b, is_choice(&r.buttons, b), in_flight)).collect::<Vec<_>>())),
            None => right = right.child(div().w(px(field_w)).max_w_full().px_2().py(px(5.)).map(|d| super::kit::well(light, d)).child(slot.input.clone())),
        }
    }
    if !short.is_empty() {
        let boxes = r.fields[tail_at..].iter().zip(&short).filter_map(|(f, &w)| fields.get(&f.name).map(|slot| div().flex_none().w(px(w)).px_2().py(px(5.)).map(|d| super::kit::well(light, d)).child(slot.input.clone()).into_any_element())).collect::<Vec<_>>();
        right = right.child(div().flex().items_center().gap_1().children(boxes).children(r.buttons.iter().enumerate().map(|(j, b)| chip_el(cx, light, i, j, b, is_choice(&r.buttons, b), in_flight)).collect::<Vec<_>>()));
    }
    // the note under the code (code, address, until when) wraps in the room planned for the controls: one line of it widened the column past the dialog
    if !r.qr.is_empty() && crate::streamer::is_on() { right = right.child(div().w(px(qr_w(r.qr.len()))).h(px(qr_w(r.qr.len()))).flex().items_center().justify_center().p_3().border_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs("The code is hidden in streamer mode."))); }
    else if !r.qr.is_empty() { right = right.child(qr(light, &r.qr)); if !r.qrnote.is_empty() { right = right.child(words(cx, light, div().max_w(px(right_w)).text_size(crate::scale::tpx(11.)).text_color(c("dim")), trs(&r.qrnote))); } }
    if let Some(sl) = &slider {
        let readout = sl.unit.as_deref().map(|u| {
            div()
                .w(px(38. * crate::scale::s()))
                .flex_none()
                .text_right()
                .font(crate::art::mono_font())
                .text_size(crate::scale::tpx(12.))
                .text_color(c("dim"))
                .child(format!("{}{}", sl.value, u))
        });
        right = right.child(div().flex().items_center().gap_2().child(slider_el(cx, light, sl)).children(readout).children(r.buttons.iter().enumerate().map(|(j, b)| {
            let b2 = b.clone();
            let d = div().id(SharedString::from(format!("set-{i}-{j}"))).px_3().py(px(4.)).text_size(crate::scale::tpx(12.)).border_1().cursor_pointer();
            let d = super::kit::choice(light, d, b.on);
            d.child(super::confirm::label(cx, &b.action, trs(&b.label))).on_click(cx.listener(move |this, _, _, cx| on_press(this, &b2, cx))).into_any_element()
        })));
    } else if let Some((is_on, target, extra)) = toggle {
        right = right.child(div().flex().items_center().when(!stack, |d| d.justify_end()).gap_2()
            .children(extra.iter().enumerate().map(|(k, b)| chip_el(cx, light, i, k + 2, b, false, in_flight)).collect::<Vec<_>>())
            .child(toggle_switch_el(cx, light, i, is_on, target)));
    } else if show_buttons {
        let seg = !has_ctrl_box && lines.len() == 1 && is_segmented_choices(&r.buttons);
        if seg {
            right = right.child(segmented_el(cx, light, i, &r.buttons, in_flight));
        } else {
            // (not a wrapping flex row: it does not grow its parent's height in gpui, and the next row would be drawn over it)
            // chips in lines packed to the room they have (row_fit), at most CHIPS_PER_LINE each (none when they are on the box's line)
            let mut start = 0;
            for n in lines {
                let (first, chunk) = (start, &r.buttons[start..start + n]); start += n;
                right = right.child(div().max_w_full().flex().when(!stack, |d| d.justify_end()).gap_1().children(chunk.iter().enumerate().map(|(k, b)| chip_el(cx, light, i, first + k, b, is_choice(&r.buttons, b), in_flight)).collect::<Vec<_>>()));
            }
        }
    }
    let line = if stack { div().flex().flex_col().gap_2() } else { div().flex().items_center().justify_between().gap(px(GAP)) };
    let head = line.child(left).child(right);
    let pad_border = |d: Div| -> Div {
        // (a row with nothing under its name is one line: less air than a row of words)
        let d = if in_card { d.px_4() } else { d };
        let d = if note_text.is_empty() && !stack && r.qr.is_empty() { d.py(px(7.)) } else { d.py(px(10.)) };
        if is_last { d } else { d.border_b_1().border_color(c("line")) }
    };
    if let Some(st) = r.raw["signinTerm"].as_object() {
        let (key, title, machine) = (
            st.get("key").and_then(Value::as_str).unwrap_or(""),
            st.get("title").and_then(Value::as_str).unwrap_or(""),
            st.get("machineName").and_then(Value::as_str).unwrap_or(""),
        );
        if !key.is_empty() {
            return pad_border(div().flex().flex_col())
                .child(head)
                .child(super::term::signin_term_el(cx, term, light, key, title, machine))
                .into_any_element();
        }
    }
    pad_border(head).into_any_element()
}

/// Crisp uppercase tracked section micro-header rendered outside/above a `#13161b` card.
pub(crate) fn section_micro_head(light: bool, label: &str, note: Option<String>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut col = div().pt_4().pb(px(6.)).flex().flex_col().gap(px(3.))
        .child(div().text_size(crate::scale::tpx(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(c("dim")).child(label.to_uppercase()));
    if let Some(n) = note.filter(|s| !s.is_empty()) {
        col = col.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(n));
    }
    col.into_any_element()
}

/// Whether a single-line list of buttons is a mutually exclusive option group (e.g. Theme, Language, Font, Sidebar, Update channel)
/// that should render as one joined square segmented control.
pub fn is_segmented_choices(buttons: &[Btn]) -> bool {
    if !(2..=6).contains(&buttons.len()) { return false }
    if buttons.iter().any(|b| b.action == "copy" || b.action.is_empty()) { return false }
    let same_kind = buttons.iter().all(|b| b.action == buttons[0].action)
        && (buttons[0].action == "setting" || buttons[0].action.starts_with("local:"));
    if !same_kind { return false }
    // Every button sets the same setting key (for `setting k=v`) or same local action
    if buttons[0].action == "setting" {
        let Some(k0) = buttons[0].value.split('=').next() else { return false };
        if !buttons.iter().all(|b| b.value.split('=').next() == Some(k0)) { return false }
    }
    if matches!(buttons[0].action.as_str(), "local:theme" | "local:accent" | "local:app-icon" | "local:viewer-bg-color") { return false } // drawn as what they give (`swatch_el`)
    let lit = buttons.iter().filter(|b| b.on).count();
    lit <= 1
}

/// Joined square segmented control matching Backplane's CAD/industrial visual system.
fn segmented_el(cx: &mut Context<Backplane>, light: bool, i: usize, buttons: &[Btn], in_flight: Option<&ActionPending>) -> AnyElement {
    super::kit::track(light)
        .children(buttons.iter().enumerate().map(|(j, b)| {
            let b2 = b.clone();
            let pending = in_flight.and_then(|p| p.label_for(&b.action, &b.value));
            let label = pending.map(trs).unwrap_or_else(|| trs(&b.label));
            let mut seg = div().id(SharedString::from(format!("set-{i}-{j}"))).px_3().py(px(3.)).text_size(crate::scale::tpx(12.)); seg = super::kit::segment(light, seg, b.on);
            if crate::art::rects_on() {
                let n = format!("btn:{}:{}", b.action, b.value);
                seg = seg.relative().child(crate::art::probe_rect(n.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&n, r, w.scale_factor())).absolute().top_0().left_0().size_full());
            }
            seg.child(label).on_click(cx.listener(move |this, _, _, cx| on_press(this, &b2, cx))).into_any_element()
        }).collect::<Vec<_>>())
        .into_any_element()
}
/// A note through the catalog line by line when its lines are messages of their own (the hub puts a sentence on a line under a status: CAD's
/// "Empty looks for it."; whole, a status template would take the sentence for part of its path), else whole.
/// A line of facts the hub joins with " · " (under a machine: "Computer · Connected") is a message for each fact when the line whole is none:
/// in Japanese the machine's kind and state stayed English.
pub fn tr_lines(note: &str) -> String {
    let line = |l: &str| { let whole = trs(l); if whole != l || !l.contains(" · ") { whole } else { l.split(" · ").map(trs).collect::<Vec<_>>().join(" · ") } };
    if !note.contains('\n') { return line(note) }
    let lines = note.split('\n').map(line).collect::<Vec<_>>().join("\n");
    if lines != note { lines } else { trs(note) }
}
/// Detects a pure On/Off (or Off/On) button pair (optionally followed by an action chip like "Test sound") so it renders as a crisp toggle switch.
pub fn on_off_switch(buttons: &[Btn]) -> Option<(bool, Btn, &[Btn])> {
    if buttons.len() >= 2 && buttons[0].label.eq_ignore_ascii_case("on") && buttons[1].label.eq_ignore_ascii_case("off") {
        let is_on = buttons[0].on;
        let target = if is_on { buttons[1].clone() } else { buttons[0].clone() };
        return Some((is_on, target, &buttons[2..]));
    }
    if buttons.len() >= 2 && buttons[0].label.eq_ignore_ascii_case("off") && buttons[1].label.eq_ignore_ascii_case("on") {
        let is_on = buttons[1].on;
        let target = if is_on { buttons[0].clone() } else { buttons[1].clone() };
        return Some((is_on, target, &buttons[2..]));
    }
    None
}
fn toggle_switch_el(cx: &mut Context<Backplane>, light: bool, i: usize, is_on: bool, target: Btn) -> AnyElement {
    let track = super::kit::switch(light, is_on).id(SharedString::from(format!("set-sw-{i}")));
    let track = if crate::art::rects_on() {
        let n = format!("btn:{}:{}", target.action, target.value);
        track.relative().child(crate::art::probe_rect(n.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&n, r, w.scale_factor())).absolute().top_0().left_0().size_full())
    } else { track };
    track.on_click(cx.listener(move |this, _, _, cx| on_press(this, &target, cx))).into_any_element()
}
/// A choice of colours drawn as what it gives: a theme is a tile of its page, card and accent over its one-word name; a background is its colour.
/// The one chosen has the accent's border and a check.
fn swatch_el(cx: &mut Context<Backplane>, light: bool, i: usize, j: usize, b: &Btn) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let d = div().id(SharedString::from(format!("set-{i}-{j}"))).flex_none().cursor_pointer().border_1().border_color(c(if b.on { "accent" } else { "line" })).hover(|s| s.border_color(c(if b.on { "accent" } else { "dim" })));
    let d = match b.action.as_str() {
        "local:theme" => {
            let [page, card, accent] = theme::preview(&b.value, light);
            d.w(px(btn_w(b))).flex().flex_col().bg(c("bg"))
                .child(div().h(px(18.)).p(px(3.)).bg(page).flex().items_center().justify_between()
                    .child(div().w(px(26.)).h_full().bg(card)).child(div().size(px(8.)).bg(accent)))
                .child(div().py(px(2.)).flex().items_center().justify_center().gap(px(3.)).text_size(crate::scale::tpx(11.)).text_color(c(if b.on { "text" } else { "dim" }))
                    .when(b.on, |d| d.child(crate::art::icon("check", 10., c("accent")))).child(div().min_w_0().truncate().child(trs(&b.label))))
        }
        "local:accent" => {
            let rgb = theme::accent_rgb(&b.value)?;
            let on_it = if (rgb >> 16 & 255) * 3 + (rgb >> 8 & 255) * 6 + (rgb & 255) > 1500 { gpui::rgb(0x101010) } else { gpui::rgb(0xffffff) };
            d.size(px(SWATCH)).p(px(2.)).child(div().size_full().bg(gpui::rgb(rgb)).flex().items_center().justify_center().when(b.on, |d| d.child(crate::art::icon("check", 12., on_it))))
        }
        "local:app-icon" => {
            let studio = crate::screens::viewer::SHELL.load(std::sync::atomic::Ordering::Relaxed);
            let spec = crate::appicon::resolve(&b.value, studio, theme::active_accent_rgb(light));
            d.w(px(btn_w(b))).flex().flex_col().bg(c("bg"))
                .child(div().h(px(38.)).flex().items_center().justify_center().child(crate::appicon::preview(spec, 30.)))
                .child(div().py(px(2.)).px(px(2.)).flex().items_center().justify_center().gap(px(3.)).text_size(crate::scale::tpx(11.)).text_color(c(if b.on { "text" } else { "dim" }))
                    .when(b.on, |d| d.child(crate::art::icon("check", 10., c("accent")))).child(div().min_w_0().truncate().child(trs(&b.label))))
        }
        "local:viewer-bg-color" => {
            let rgb = u32::from_str_radix(&b.value, 16).ok()?;
            let on_it = if (rgb >> 16 & 255) * 3 + (rgb >> 8 & 255) * 6 + (rgb & 255) > 1500 { gpui::rgb(0x101010) } else { gpui::rgb(0xffffff) };
            d.size(px(SWATCH)).p(px(2.)).child(div().size_full().bg(gpui::rgb(rgb)).flex().items_center().justify_center().when(b.on, |d| d.child(crate::art::icon("check", 12., on_it))))
        }
        _ => return None,
    };
    let d = if crate::art::rects_on() { let n = format!("btn:{}:{}", b.action, b.value); d.relative().child(crate::art::probe_rect(n.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&n, r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { d };
    let b2 = b.clone();
    Some(d.tooltip(crate::keys::tip(&b.label, "", light)).on_click(cx.listener(move |this, _, _, cx| on_press(this, &b2, cx))).into_any_element())
}
/// Whether the lit one of a row's buttons is a choice among them (the others do the same with another value) and not what to press.
pub(super) fn is_choice(of: &[Btn], b: &Btn) -> bool { of.iter().filter(|x| x.action == b.action).count() > 1 }
fn face_of<E: Styled + ParentElement + InteractiveElement>(light: bool, d: E, b: &Btn, chosen: bool) -> E { if chosen { super::kit::choice(light, d, b.on) } else { super::kit::button(light, d, b.on) } }
/// A row's button `j` of row `i`: lit or not, its press the row's action (a copy press is the copy button).
fn chip_el(cx: &mut Context<Backplane>, light: bool, i: usize, j: usize, b: &Btn, chosen: bool, in_flight: Option<&ActionPending>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    // Read-only active status badge (e.g. "In use" on Hubs): render as a subtle status pill, not a primary CTA button.
    if b.action.is_empty() && b.on {
        return crate::ui::flex_label().id(SharedString::from(format!("set-{i}-{j}"))).px_2().py(px(3.)).flex().items_center().gap(px(5.))
            .bg(c("bg")).border_1().border_color(c("ok")).text_size(crate::scale::tpx(11.)).text_color(c("ok"))
            .child(div().flex_none().size(px(6.)).bg(c("ok"))).child(crate::ui::icon_label().child(trs(&b.label))).into_any_element();
    }
    if let Some(pending) = in_flight.and_then(|p| p.label_for(&b.action, &b.value)) {
        let d = crate::ui::flex_label().id(SharedString::from(format!("set-{i}-{j}"))).px_3().py(px(5.)).text_size(crate::scale::tpx(12.))
            .flex().items_center().gap(px(6.)).cursor_default().opacity(0.68).border_1();
        let d = face_of(light, d, b, chosen);
        let d = if crate::art::rects_on() { let n = format!("btn:{}:{}", b.action, b.value); d.relative().child(crate::art::probe_rect(n.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&n, r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { d };
        let spin = super::kit::squinner_colored(&format!("set-pend-{i}-{j}"), 12., if b.on { c("on-accent").into() } else { c("accent").into() }, if b.on { c("on-accent").into() } else { c("dim").into() });
        return d.child(spin).child(crate::ui::icon_label().child(trs(pending))).into_any_element();
    }
    if let Some(e) = swatch_el(cx, light, i, j, b) { return e }
    let b2 = b.clone();
    let d = crate::ui::flex_label().id(SharedString::from(format!("set-{i}-{j}"))).px_3().py(px(5.)).text_size(crate::scale::tpx(12.)).border_1().cursor_pointer();
    let d = face_of(light, d, b, chosen);
    // its rectangle for the e2e drivers (BACKPLANE_GPUI_RECTS=1 only), named by what it does: `btn:<action>:<value>`; kept too as a place a
    // scripted pointer press can aim at (`{"pointer":"btn:<action>:<value>"}`: a real press on the drawn button, not the action sent past it)
    let d = if crate::art::rects_on() { let n = format!("btn:{}:{}", b.action, b.value); d.relative().child(crate::art::probe_rect(n.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&n, r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { d };
    // a copy press is the copy button (screens/copyable.rs): its check, its keyboard, the exact text
    if b.action == "copy" { return super::copyable::chip(d, light, trs(&b.label), format!("set-copy-{i}-{j}"), b.value.clone(), cx).into_any_element() }
    d.child(super::confirm::label(cx, &b.action, trs(&b.label))).on_click(cx.listener(move |this, _, _, cx| on_press(this, &b2, cx))).into_any_element()
}

/// Track MCP OAuth sign-in clicks on this desktop window so 1 click on Sign in / Re-authenticate opens the browser automatically once.
static MCP_OAUTH_WANT: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
static MCP_OAUTH_OPENED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

pub fn mcp_oauth_mark_want(server_id: &str) {
    if !server_id.is_empty() {
        MCP_OAUTH_WANT.lock().unwrap().get_or_insert_with(Default::default).insert(server_id.to_string());
    }
}

pub fn mcp_oauth_take_open(server_id: &str, attempt_id: &str, auth_url: &str) -> Option<String> {
    if server_id.is_empty() || attempt_id.is_empty() || !openable(auth_url) { return None; }
    let mut want = MCP_OAUTH_WANT.lock().unwrap();
    let w = want.get_or_insert_with(Default::default);
    if !w.contains(server_id) { return None; }
    let mut opened = MCP_OAUTH_OPENED.lock().unwrap();
    let o = opened.get_or_insert_with(Default::default);
    if !o.insert(attempt_id.to_string()) { return None; }
    w.remove(server_id);
    Some(auth_url.to_string())
}

/// A row's button pressed: the client's own actions here, a vault Save straight to the hub, anything else the view action it names.
pub fn on_press(this: &mut Backplane, b2: &Btn, cx: &mut Context<Backplane>) {
    // The hub arms these rows. A second press may arrive even before
    // the hub has sent the new label back to the window.
    if matches!(b2.action.as_str(), "key-del" | "mcp-remove") {
        let last = &mut this.screens.settings_ui.last_remove;
        if last.as_ref().is_some_and(|(op, id, at)| op == &b2.action && id == &b2.value && super::confirm::early(*at)) { return }
        *last = Some((b2.action.clone(), b2.value.clone(), std::time::Instant::now()));
    }
    if b2.action == "mcp-oauth-start" || b2.action == "mcp-oauth-reauth" {
        mcp_oauth_mark_want(&b2.value);
    }
    this.screens.settings_ui.refused = None; // what the hub refused answered the press before: this one may be answered anew
    // a shortcut's button waits for the keys typed for it (`recorded`); any other press ends that wait
    if b2.action == "editor-test" {
        let id = this.data["thread"]["id"].as_str().unwrap_or_default();
        let thread = super::attach::raw_id(id);
        if thread.is_empty() {
            this.screens.settings_ui.refused = Some(trs("Open a thread to test the editor."));
        } else {
            let params = serde_json::json!({"thread":thread,"path":"","how":"editor"});
            if this.tx.try_send(Command::Rpc("files.reveal".into(), Secret(params), "files-editor")).is_err() {
                this.screens.settings_ui.refused = Some(trs("The hub is not reachable. Try again."));
            }
        }
        cx.notify();
        return;
    }
    if b2.action == "local:shortcut" { let ui = &mut this.screens.settings_ui; ui.rec_note = None; ui.rec = Some(b2.value.clone()); cx.notify(); return }
    end_recording(&mut this.screens.settings_ui);
    if matches!(b2.action.as_str(), "machine-terminal-open" | "machine-signin-shell") {
        this.machine_terminal(&b2.value,cx); return
    }
    if super::onboard::press(this, b2, cx) { return; } if let Some(a) = super::hubpick::parse(&b2.action) { super::hubpick::act(this, a, cx); return; } if let Some(name) = b2.action.strip_prefix("local:") { this.local_press(name, &b2.value, cx); return; } if b2.action == "notify-sound-test" { super::sound::play_test(); return; } if b2.action == "setting" { if let Some(v) = b2.value.strip_prefix("notify.sound=") { super::sound::set_enabled(v != "off"); } else if let Some(v) = b2.value.strip_prefix("notify.sound.volume=") { if let Ok(n) = v.parse::<u8>() { super::sound::set_volume(n); } } } if b2.action == "update-check" { this.app_check(cx); } if b2.action == "open-url" { if openable(&b2.value) { cx.open_url(&b2.value); } return; } if b2.action == "open-licenses" { if let Some(d) = crate::hub::licenses_dir() { cx.open_with_system(&d); } return; } flush_fields(this);
    if is_vault_save(b2) {
        save_vault(this, b2, cx);
    } else if pending_action_label(&b2.action, &b2.value).is_some() {
        let snap = settings_snapshot(&this.data["settings"]);
        let Some(epoch) = this.screens.settings_ui.in_flight.start(&b2.action, &b2.value, snap, None) else { return; };
        /* i18n-ok: drawn through trs */ if this.tx.try_send(press(b2)).is_err() {
            this.screens.settings_ui.in_flight.remove_epoch(&b2.action, &b2.value, epoch);
            this.screens.settings_ui.refused = Some(trs("The hub is not reachable. Try again."));
        } else {
            let (act, val) = (b2.action.clone(), b2.value.clone());
            let timeout = if act == "machine-signin-open" { 12 } else { 30 };
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(timeout)).await;
                let _ = weak.update(cx, |this, cx| {
                    if this.screens.settings_ui.in_flight.remove_epoch(&act, &val, epoch) { cx.notify(); }
                });
            }).detach();
        }
    } else {
        let _ = this.tx.try_send(press(b2));
    }
    cx.notify();
}

/// The dialog while the hub has settings open; None when it has not: a title bar with a close ×, the pages on the left (search above, an icon and a
/// label each, the open one on a rounded fill, a thin divider between groups) and the page's rows on the right with their own scroll.
/// Settings shut (the ×, Esc, a click outside): this device's page and the accounts page at once, and the hub's pages when it has them open.
pub fn close(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let hub = this.data["settings"].is_object(); let left = current(this);
    let ui = &mut this.screens.settings_ui; ui.left = left; ui.refused = None; ui.open_local = false; ui.keys = false; ui.accounts = false; ui.hubs = false; ui.permissions = false; ui.pending = None; ui.lit = None; ui.in_flight.clear(); super::dropdown::close(&mut ui.select); end_recording(ui);
    this.screens.acct.menu = false;
    this.want_focus = true; // (also when the hub never answered: then no picture tells that it is shut)
    if hub { let _ = this.tx.try_send(Command::Action("flag".into(), "settings".into())); }
    cx.notify();
}
/// Whether any settings page is up (the hub's, or this device's and the accounts page, which the hub need not serve).
pub fn is_open(this: &Backplane) -> bool { this.data["settings"].is_object() || this.screens.settings_ui.open_local }

/// What a page of the dialog draws in its rows (but Hubs' and Accounts'), in order: the page shown (`page_shown`), whether the hub's rows for it
/// are there (`on_page`) and its title then, the rows (this device's under "This device", the hub's, an About page's app row among them) and how
/// many of the hub's are left out (over `MAX_ROWS`). `view` draws it; `land` finds a result's row in it.
pub struct PageRows { pub page: String, pub on_page: bool, pub title_now: String, pub list: Vec<Row>, pub more: usize }
pub fn page_rows(settings: &Value, ui: &SettingsUi, local: &crate::local::Local, dev_rows: &[Row]) -> PageRows {
    let hub_on = settings.is_object();
    let on_acct = ui.accounts;
    let on_perms = ui.permissions && !on_acct;
    let on_hubs = ui.hubs && !on_acct && !on_perms;
    let on_keys = ui.keys && !on_acct && !on_hubs && !on_perms;
    let mut rows = parse(settings);
    let on_page = hub_on && !on_keys && !on_acct && !on_hubs && !on_perms && matches!(shown(&rows), Shown::Page) && !hub_behind(ui, &rows[0].label);
    let title_now = if on_page { rows[0].label.clone() } else { String::new() };
    let page = page_shown(ui, &title_now, on_keys);
    // About and updates (an older hub's Network and updates, and About): this computer's app beside the hub's version; with the hub's update rows
    // on the page (not an older hub's About), the app's own update controls too
    if on_page && (page == "network" || page == "about") {
        let form = if page == "network" || rows.iter().any(|r| r.label == "Update channel") { "network" } else { "about" };
        if let Some(r) = crate::selfupdate::row(local, form) {
            let at = crate::selfupdate::row_at(&rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>());
            let merged = at > 0
                && rows[at - 1].buttons.is_empty()
                && r.buttons.is_empty()
                && rows[at - 1].note == "Updated by its package."
                && r.note == "Updated by its package.";
            if merged {
                let hv = rows[at - 1].label.strip_prefix("Hub: Backplane ").or_else(|| rows[at - 1].label.strip_prefix("Backplane ")).unwrap_or(&rows[at - 1].label).to_string();
                let av = r.label.strip_prefix("This computer's app: ").unwrap_or(&r.label).to_string();
                /* i18n-ok: version numbers with catalog note */ rows[at - 1].label = format!("Version · Hub {hv} · App {av}");
                /* i18n-ok: drawn through trs by row_el */ rows[at - 1].note = "Updates install with your system package.".into();
            } else {
                rows.insert(at, r);
            }
        }
    }
    let dev = if on_acct || on_hubs || on_perms { vec![] } else { device_section(&page, dev_rows) };
    let more = if on_page { rows.len().saturating_sub(1 + MAX_ROWS) } else { 0 };
    // a hub page that holds this device's rows too: "This device" over them (drawn while the hub's rows are on their way too, so nothing moves
    // when they come), "Every device" over the hub's, unless the hub's part starts with a heading of its own (Notifications' "Notify me for").
    // A page with one kind has no such heading
    let heads = hub_on && !on_keys && !dev.is_empty() && (on_page || ui.nav.iter().any(|(p, _)| *p == page));
    let mut list: Vec<Row> = Vec::new();
    /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if heads { list.push(Row { label: "This device".into(), local: true, ..Default::default() }); }
    list.extend(dev);
    /* i18n-ok: drawn through trs by row_el, nav_title or the title */ if heads && on_page && rows.len() > 1 && !is_heading(&rows[1]) { list.push(Row { label: "Every device".into(), ..Default::default() }); }
    if on_page { list.extend(rows.into_iter().skip(1).take(MAX_ROWS)); } // moved, not copied: each row carries its JSON
    PageRows { page, on_page, title_now, list, more }
}

/// Whether a row is a standalone custom card/block (MCP/Skills cards, Fleet Update card, notices, sub-rows) that manages its own framing.
fn is_standalone_row(r: &Row) -> bool {
    !r.kind.is_empty() || r.raw["in"] == true || r.raw["sub"] == true
}

/// Legacy Notifications rows already rendered with richer diagnostics by `notify_diag::render_page`.
fn is_notify_diag_dup(r: &Row) -> bool {
    matches!(
        r.label.as_str(),
        "This device" | "Notify me for" | "Needs me" | "Settled" | "Reminders" | "Everything" | "Phones" | "iPhones that hear a push" // i18n-ok: hub row label match
    )
}

/// The width from which two switches share a line.
pub(super) const PAIR_MIN: f32 = 560.;
/// Whether a row is a name and a switch and nothing else, so that two of them share a line.
pub fn tile(r: &Row) -> bool {
    r.note.is_empty() && r.tone.is_empty() && r.fields.is_empty() && r.qr.is_empty() && r.kind.is_empty() && on_off_switch(&r.buttons).is_some_and(|(_, _, extra)| extra.is_empty())
        && ["select", "step", "mark", "progress", "sublink", "beta", "slider"].iter().all(|k| r.raw[*k].is_null() || r.raw[*k] == false)
}
/// A card's lines over its rows, given which are tiles: two tiles that follow each other share one, every other row has its own.
pub fn pairs(tiles: &[bool]) -> Vec<std::ops::Range<usize>> {
    let (mut out, mut i) = (vec![], 0);
    while i < tiles.len() { let n = if tiles[i] && tiles.get(i + 1) == Some(&true) { 2 } else { 1 }; out.push(i..i + n); i += n; }
    out
}
/// Groups consecutive settings rows into crisp `#13161b` square-corner cards (`1px solid --line`), with uppercase tracked micro-headers outside each card.
fn render_sectioned(
    cx: &mut Context<Backplane>,
    light: bool,
    fields: &HashMap<String, FieldSlot>,
    select_ui: Option<&super::dropdown::SelectUi>,
    in_flight: Option<&ActionPending>,
    term: &super::term::Term,
    list: &[Row],
    indices: &[usize],
    id_base: usize,
    lit: Option<usize>,
    row_element: &impl Fn(usize) -> Stateful<Div>,
    avail: f32,
) -> Vec<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let card_avail = (avail - 34.).max(160.);
    let mut out: Vec<AnyElement> = Vec::new();
    let mut buf: Vec<(usize, usize)> = Vec::new();
    let flush = |buf: &mut Vec<(usize, usize)>, out: &mut Vec<AnyElement>, cx: &mut Context<Backplane>| {
        if buf.is_empty() { return }
        let len = buf.len();
        let rows: Vec<(usize, usize)> = buf.drain(..).collect();
        let draw = |cx: &mut Context<Backplane>, (k, idx): (usize, usize), w: f32, last: bool| {
            let e = row_el_styled(cx, light, fields, select_ui, in_flight, term, &list[idx], id_base + k, w, true, last);
            let d = row_element(idx);
            if lit == Some(idx) { d.border_l_2().border_color(c("accent")).bg(c("raise")).child(e) } else { d.child(e) }
        };
        let mut children: Vec<AnyElement> = vec![];
        for line in pairs(&rows.iter().map(|&(_, i)| avail >= PAIR_MIN * crate::scale::s() && tile(&list[i])).collect::<Vec<_>>()) {
            let last = line.end == len;
            if line.len() == 1 { children.push(draw(cx, rows[line.start], card_avail, last).into_any_element()); continue }
            let half = (avail - 2.) / 2. - 33.;
            let (l, r) = (draw(cx, rows[line.start], half, true), draw(cx, rows[line.start + 1], half, true));
            children.push(div().flex().when(!last, |d| d.border_b_1().border_color(c("line")))
                .child(l.w(relative(0.5)).border_r_1().border_color(c("line"))).child(r.w(relative(0.5))).into_any_element());
        }
        out.push(div().bg(c("panel")).border_1().border_color(c("line")).flex().flex_col().children(children).into_any_element());
    };
    for (k, &idx) in indices.iter().enumerate() {
        let r = &list[idx];
        if is_heading(r) {
            flush(&mut buf, &mut out, cx);
            let first = out.is_empty();
            let note = (r.raw["intro"] == true && !r.note.is_empty()).then(|| trs(&r.note));
            let mut hdr = div().pt(px(if first { 2. } else { 18. })).pb(px(6.)).flex().flex_col().gap(px(3.))
                .child(div().text_size(crate::scale::tpx(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(c("dim")).child(trs(&r.label).to_uppercase()));
            if let Some(n) = note {
                hdr = hdr.child(words(cx, light, div().text_size(crate::scale::tpx(12.)).text_color(c("dim")), n));
            }
            out.push(row_element(idx).child(hdr).into_any_element());
        } else if is_standalone_row(r) {
            flush(&mut buf, &mut out, cx);
            let e = row_el_styled(cx, light, fields, select_ui, in_flight, term, r, id_base + k, avail, false, false);
            let d = row_element(idx);
            out.push(if lit == Some(idx) {
                d.border_l_2().border_color(c("accent")).bg(c("raise")).child(e).into_any_element()
            } else {
                d.child(e).into_any_element()
            });
        } else {
            buf.push((k, idx));
        }
    }
    flush(&mut buf, &mut out, cx);
    out
}

pub fn view(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, settings: &Value, focus: &FocusHandle, ui: &SettingsUi, local: &crate::local::Local, acct: &super::accounts::Accounts, term: &super::term::Term, fit: Fit, hub_list: &[crate::hubs::Hub], on_home: Option<&str>, fleet: &Value) -> Option<AnyElement> {
    prof!("ui.settings");
    let hub_on = settings.is_object();
    if !hub_on && !ui.open_local { return None; }
    let on_acct = ui.accounts;
    let on_perms = ui.permissions && !on_acct;
    let on_hubs = ui.hubs && !on_acct && !on_perms;
    let on_keys = ui.keys && !on_acct && !on_hubs && !on_perms;
    let c = |n: &str| theme::color(light, n);
    let mut dev_rows = device_rows(local);
    mark_device(&mut dev_rows, &fresh_device_rows());
    show_recording(&mut dev_rows, ui.rec.as_deref(), ui.rec_note.as_ref());
    let PageRows { page, on_page, title_now, list, more } = page_rows(settings, ui, local, &dev_rows);
    // the row a result led to, lit for a moment (2px accent rail + raise bg), with stable `set-row-<slug>` element ids
    let lit = ui.lit.as_ref().filter(|(p, _, _)| *p == page && !on_acct && !on_hubs).and_then(|(_, l, n)| nth_row(&list, l, *n));
    let row_id = |i: usize| -> SharedString {
        let slug = row_slug(&list[i].label);
        let nth = list[..i].iter().filter(|r| r.label == list[i].label).count();
        if slug.is_empty() { SharedString::from(format!("set-row-{i}")) }
        else if nth == 0 { SharedString::from(format!("set-row-{slug}")) }
        else { SharedString::from(format!("set-row-{slug}-{nth}")) }
    };
    let row_element = |i| {
        let row = div().id(row_id(i));
        if lit == Some(i) { row.anchor_scroll(ui.row_anchor.clone()) } else { row }
    };
    // the rarely needed rows (`adv`) after a fold line, in their order; ids by index over both, so no two rows share one
    let (main, folded): (Vec<usize>, Vec<usize>) = (0..list.len()).partition(|&i| !is_adv(&list[i]));
    let hubs_rows = super::hubpick::rows_on(hub_list, on_home);
    let on_notify = !on_hubs && !on_acct && !on_perms && !on_keys && page == "notifications";
    let card_avail = (fit.rows - 34.).max(160.);
    let mut els: Vec<AnyElement> = if on_hubs || page == "enterprise" {
        let mut out: Vec<AnyElement> = vec![];
        out.extend(super::enterprise::section(cx, light, &acct.enterprise));
        if !hubs_rows.is_empty() {
            out.push(section_micro_head(light, &trs("Hubs"), None));
            let hlen = hubs_rows.len();
            let hrows: Vec<AnyElement> = hubs_rows.iter().enumerate().map(|(i, r)| {
                row_el_styled(cx, light, fields, Some(&ui.select), Some(&ui.in_flight), term, r, i, card_avail, true, i + 1 == hlen)
            }).collect();
            out.push(div().bg(c("panel")).border_1().border_color(c("line")).flex().flex_col().children(hrows).into_any_element());
        }
        out.extend(render_sectioned(cx, light, fields, Some(&ui.select), Some(&ui.in_flight), term, &list, &main, hubs_rows.len(), lit, &row_element, fit.rows));
        out
    } else if on_acct || page == "accounts" {
        let head_items = super::accounts::page(cx, light, acct, fit.rows, fold_opened(&ui.adv, "accounts", super::accounts::QUIET_FOLD), fold_opened(&ui.adv, "accounts", super::accounts::ADD_FOLD));
        let mut out: Vec<AnyElement> = vec![div().flex().flex_col().children(head_items).into_any_element()];
        out.extend(render_sectioned(cx, light, fields, Some(&ui.select), Some(&ui.in_flight), term, &list, &main, 0, lit, &row_element, fit.rows));
        out
    } else if on_perms {
        crate::approval_cards_view::render_permissions_page(cx, light)
    } else if on_notify {
        let mut v = super::notify_diag::render_page(cx, light, fit.rows);
        let local_notify = device_section("notifications", &dev_rows);
        if !local_notify.is_empty() {
            v.push(section_micro_head(light, &trs("This device"), None));
            let llen = local_notify.len();
            let lrows: Vec<AnyElement> = local_notify.iter().enumerate().map(|(k, r)| {
                row_el_styled(cx, light, fields, Some(&ui.select), Some(&ui.in_flight), term, r, 100 + k, card_avail, true, k + 1 == llen)
            }).collect();
            v.push(div().bg(c("panel")).border_1().border_color(c("line")).flex().flex_col().children(lrows).into_any_element());
        }
        // Preserve hub's Sounds, Quiet hours, Time zone, and Urgent asks (deduping only rows already shown by notify_diag above)
        let extra_main: Vec<usize> = main.iter().copied().filter(|&i| !list[i].local && !is_notify_diag_dup(&list[i])).collect();
        if !extra_main.is_empty() {
            v.push(section_micro_head(light, &trs("Quiet hours"), None));
            v.extend(render_sectioned(cx, light, fields, Some(&ui.select), Some(&ui.in_flight), term, &list, &extra_main, 200, lit, &row_element, fit.rows));
        }
        v
    } else {
        let mut out = render_sectioned(cx, light, fields, Some(&ui.select), Some(&ui.in_flight), term, &list, &main, 0, lit, &row_element, fit.rows);
        // the machines' versions in a line, over each one's own row (the sidebar does not say them)
        if page == "machines" { if let Some((line, attention)) = crate::ui::fleet_line(fleet) {
            out.insert(0, div().pb(px(10.)).flex().flex_col().gap(px(2.)).text_size(crate::scale::tpx(12.)).children(crate::ui::fleet_machines(fleet).into_iter().map(|(line, behind)| words(cx, light, div().text_color(c(if behind { "warn" } else { "text" })), line))).into_any_element());
            out.insert(0, words(cx, light, div().pb(px(4.)).text_size(crate::scale::tpx(12.)).text_color(c(if attention { "warn" } else { "dim" })), line).into_any_element());
        } }
        if page == "agents" {
            out.push(section_micro_head(light, &trs("Permissions"), None));
            let perm_els = crate::approval_cards_view::render_permissions_page(cx, light);
            out.push(div().bg(c("panel")).border_1().border_color(c("line")).p_3().flex().flex_col().gap_2().children(perm_els).into_any_element());
        }
        out
    };
    let folded_visible: Vec<usize> = if on_notify {
        folded.iter().copied().filter(|&i| !is_notify_diag_dup(&list[i])).collect()
    } else {
        folded.clone()
    };
    if !on_hubs && !on_acct && !on_perms {
        let mut base = main.len() + 300;
        for f in folds(&page, &list, &folded_visible) {
            let held: Vec<Row> = f.rows.iter().map(|&i| list[i].clone()).collect();
            let open = adv_open(&held, &ui.q, fold_opened(&ui.adv, &page, &f.key));
            els.push(fold_el(cx, light, &f.key, &trs(&f.label), &fold_says(&f, &list), open));
            if open { els.extend(render_sectioned(cx, light, fields, Some(&ui.select), Some(&ui.in_flight), term, &list, &f.rows, base, lit, &row_element, fit.rows)); }
            base += f.rows.len();
        }
    }
    if !on_keys && !on_acct && !on_hubs && page == "usage" { els.insert(0, div().flex().flex_col().children(super::accounts::usage_summary(cx, light, acct)).into_any_element()); }
    if more > 0 { els.push(words(cx, light, div().py_2().text_color(c("dim")), tf("gpui.settings.more", &[("n", more.into())])).into_any_element()); }
    // Left navigation rail on elevated `#13161b` panel surface
    let mut nav = div().id("settings-nav").flex().flex_col().gap(px(2.)).px_3().py_3().w(px(fit.nav)).flex_shrink_0().min_h_0().overflow_y_scroll().overflow_x_hidden().bg(c("panel")).border_r_1().border_color(c("line"));
    if let Some(input) = &ui.search {
        let bx = super::kit::well(light, div().h(crate::scale::tpx(32.)).flex().items_center().gap_2().px_2().mb_2()).when(!ui.q.is_empty(), |d| d.border_color(c("accent")))
            .hover(|s| s.border_color(c(if ui.q.is_empty() { "dim" } else { "accent" })));
        let bx = if crate::art::rects_on() { bx.relative().child(crate::art::probe_rect("set-search".into())).child(canvas(|_, _, _| (), |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report("set-search", r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { bx };
        let kbd_hint = ui.q.is_empty().then(|| div().flex_none().px(px(4.)).py(px(1.)).bg(c("panel")).border_1().border_color(c("line")).text_size(crate::scale::tpx(10.)).text_color(c("faint")).child(if crate::keys::mac() { "⌘F" } else { "Ctrl+F" })); // i18n-ok: keyboard shortcut
        let clear = (!ui.q.is_empty()).then(|| div().id("set-search-clear").px_1().cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("text"))).child(crate::art::icon("x", 12., c("dim"))).on_click(cx.listener(|this, _, _, cx| { escape_search(this, cx); focus_search(this, cx); })));
        nav = nav.child(bx.child(crate::art::icon("search", 13., c("dim"))).child(div().flex_1().min_w_0().child(input.clone())).children(kbd_hint).children(clear));
    }
    let lines = nav_lines(if hub_on { &ui.nav } else { &[] }, &ui.groups, &ui.finds, &ui.akas, &device_finds(&dev_rows), &ui.q);
    let searching = !ui.q.trim().is_empty();
    let results_active = results_shown(ui);
    for (n, line) in lines.iter().enumerate() {
        match line {
            NavLine::Head(h) => nav = nav.child(div().px_2().pt(px(if n == 0 { 4. } else { 12. })).pb(px(3.)).text_size(crate::scale::tpx(10.)).font_weight(FontWeight::SEMIBOLD).text_color(c("faint")).child(group_name(h).to_uppercase())),
            NavLine::Item { id, title, hits } => {
                let on = !results_active && match id.as_str() { "@keys" => on_keys, "@hubs" => on_hubs, "@accounts" => on_acct, "@permissions" => on_perms, p => !on_keys && !on_acct && !on_hubs && !on_perms && p == page };
                let none = searching && hits.is_empty();
                let el_id = nav_el_id(id);
                let item = div().id(SharedString::from(el_id)).relative().flex().items_start().gap(px(10.)).px_2().py(px(5.)).cursor_pointer().text_size(crate::scale::tpx(13.)).border_l_2().border_color(if on { c("accent") } else { gpui::Rgba { a: 0., ..c("accent") } });
                let item = if on {
                    item.bg(c("raise")).text_color(c("text")).font_weight(FontWeight::MEDIUM)
                } else {
                    item.text_color(c(if none { "faint" } else { "dim" })).hover(|s| s.bg(c("raise")).text_color(c("text")))
                };
                let item = if crate::art::rects_on() { let rn = format!("set-nav:{id}"); item.child(crate::art::probe_rect(rn.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&rn, r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { item };
                let count = (searching && !hits.is_empty()).then(|| div().absolute().right(px(6.)).top(px(6.)).px(px(5.)).py(px(1.)).bg(c("bg")).border_1().border_color(c("line")).text_size(crate::scale::tpx(10.)).text_color(c("accent")).child(hits.len().to_string()));
                let to = id.clone();
                nav = nav.child(item.child(nav_icon_el(crate::art::icon(nav_icon(id), 15., c(if on { "accent" } else if none { "faint" } else { "dim" })))).child(nav_title(title)).children(count)
                    .on_click(cx.listener(move |this, _, _, cx| open_nav(this, &to, cx))));
            }
        }
    }
    if !hub_on && ui.q.trim().is_empty() { nav = nav.child(div().px_2().pt_3().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("The hub's other settings open here when it serves them."))); }
    let active_key = if on_hubs { "@hubs" } else if on_acct { "@accounts" } else if on_perms { "@permissions" } else if on_keys { "@keys" } else { page.as_str() };
    let hdr_title = page_header(active_key).map(str::to_string).unwrap_or_else(|| {
        /* i18n-ok: drawn through trs */ if on_keys { "Keybinds".to_string() } else if on_page { title_now.clone() }
            else { ui.nav.iter().find(|(p, _)| *p == page).map(|(_, t)| t.clone()).or_else(|| LOCAL_PAGES.iter().find(|(_, p, _)| *p == page).map(|(_, _, t)| t.to_string())).unwrap_or_default() }
    });
    let (shows, res) = (results_shown(ui), found(&lines));
    let title = if !shows { trs(&hdr_title) } else if res.is_empty() { tf("gpui.settings.empty.title", &[("q", ui.q.trim().into())]) } else { tf("gpui.settings.found", &[("n", res.len().into())]) };
    if shows {
        if res.is_empty() {
            els = vec![div().py_6().px_4().bg(c("panel")).border_1().border_color(c("line")).flex().items_center().gap_3()
                .child(crate::art::icon("search", 20., c("faint")))
                .child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(crate::i18n::t("gpui.settings.empty.hint")))
                .into_any_element()];
        } else {
            let mut at: HashMap<&str, usize> = HashMap::new();
            let hit_rows: Vec<AnyElement> = res.iter().enumerate().map(|(k, (p, t, f))| { let n = at.entry(p.as_str()).or_default(); *n += 1; hit_el(cx, light, k, k == ui.hit.min(res.len().saturating_sub(1)), p, *n - 1, t, f, card_avail) }).collect();
            els = vec![div().bg(c("panel")).border_1().border_color(c("line")).flex().flex_col().children(hit_rows).into_any_element()];
        }
    }
    if on_keys && !shows {els=keybinds::view(cx,light,ui,fit.rows);}
    let dialog = div().id("settings-dialog").occlude().flex().flex_col().w(px(1040.)).max_w_full().h(px(840.)).max_h_full().border_1().border_color(c("rule")).bg(c("bg")).overflow_hidden().on_mouse_down_out(cx.listener(|this, _, _, cx| close(this, cx)))
        .capture_any_mouse_down(cx.listener(|this, _, _, cx| if end_recording(&mut this.screens.settings_ui) { cx.notify() }))
        .child(div().h(crate::scale::tpx(44.)).flex_shrink_0().px_4().flex().items_center().bg(c("panel")).border_b_1().border_color(c("line"))
            .child(div().flex_1().flex().items_center().gap_2()
                .child(div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(14.)).text_color(c("text")).child(trs("Settings")))
                .child(div().px(px(6.)).py(px(1.)).bg(c("raise")).border_1().border_color(c("line")).text_size(crate::scale::tpx(10.)).text_color(c("dim")).child("DESKTOP"))) // i18n-ok: compact platform tag
            .child(div().id("settings-close").p_1().cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("text")).bg(c("raise"))).child(crate::art::icon("x", 16., c("dim")))
                .on_click(cx.listener(|this, _, _, cx| close(this, cx)))))
        .child(div().flex().flex_1().min_h_0().child(nav)
            .child(div().id("settings-rows").flex_1().min_w_0().min_h_0().overflow_y_scroll().track_scroll(&ui.scroll).px(px(fit.gutter)).py_5().flex().flex_col()
                .child(div().pb_3().flex().flex_col().gap(px(4.))
                    .child(div().flex().items_baseline().gap_3().child(div().flex_shrink_0().text_size(crate::scale::tpx(18.)).font_weight(FontWeight::BOLD).text_color(c("text")).child(title))
                        .children(ui.refused.clone().map(|t| div().min_w_0().truncate().text_size(crate::scale::tpx(12.)).text_color(c("bad")).child(t)))))
                .children(els)
                .child(div().h(px(16.)).flex_shrink_0())));
    // (the dim backdrop lets a press through: a thread clicked while Settings is open shuts Settings and shows that thread, as 0.14 did;
    // the dialog itself takes its own presses)
    Some(div().id("settings").absolute().inset_0().occlude().track_focus(focus).bg(gpui::hsla(0., 0., 0., 0.58)).flex().items_center().justify_center().p(px(fit.pad)).child(dialog).into_any_element())
}

/// A result of the search in the page area: the row's label with the page that holds it at the right (a page found by its name: its title alone),
/// under it its note on one line, a hairline under it as under a setting (the words where a setting's are; `avail`: the rows' width, `Fit::rows`).
/// `on`: the one Enter opens. A press opens it (`open_hit`). Its rectangle for the e2e drivers: `set-hit:<page>:<n>`, the page's `n`th result.
fn hit_el(cx: &mut Context<Backplane>, light: bool, k: usize, on: bool, page: &str, n: usize, title: &str, f: &Found, avail: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let why_el = (!f.why.is_empty()).then(|| div().flex_none().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("gpui.settings.matches", &[("q", f.why.clone().into())])));
    let words = div().flex().flex_col().gap(px(3.))
        .child(div().flex().items_center().gap_2()
            .child(div().min_w_0().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::MEDIUM).text_color(c("text")).child(trs(&f.label)))
            .children(why_el)
            .child(div().flex_1())
            .children(f.row.then(|| div().flex_none().px(px(6.)).py(px(1.)).bg(c("bg")).border_1().border_color(c("line")).text_size(crate::scale::tpx(10.5)).text_color(c("dim")).child(trs(title)))))
        .children((!f.note.is_empty()).then(|| div().w(px(avail)).text_size(crate::scale::tpx(12.)).text_color(c("dim")).truncate().child(trs(&f.note).replace('\n', " "))));
    let d = div().id(SharedString::from(format!("set-hit-{k}"))).px_4().cursor_pointer().border_l_2().border_color(if on { c("accent") } else { gpui::Rgba { a: 0., ..c("accent") } });
    let d = if on { d.bg(c("raise")) } else { d.hover(|s| s.bg(c("raise"))) };
    let d = if crate::art::rects_on() { let rn = format!("set-hit:{page}:{n}"); d.relative().child(crate::art::probe_rect(rn.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&rn, r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { d };
    let (p, f2) = (page.to_string(), f.clone());
    d.child(div().py_3().border_b_1().border_color(c("line")).child(words))
        .on_click(cx.listener(move |this, _, _, cx| open_hit(this, &p, &f2, cx))).into_any_element()
}

/// The page the dialog shows (but for Hubs and Accounts): `@keys`, the hub's page (known from its title `hub_title`, as well as from ui.page: a
/// page the hub opened itself), else the one chosen, else Appearance.
pub fn page_shown(ui: &SettingsUi, hub_title: &str, keys: bool) -> String {
    let chosen = if ui.page.is_empty() { "general".to_string() } else { ui.page.clone() };
    if keys { return "@keys".into() }
    if hub_title.is_empty() { return chosen }
    hub_page(&ui.nav, hub_title).unwrap_or(chosen)
}
/// The page id of a hub page's title (the menu's, else an older hub's titles of About and Network and updates); None while the menu is unknown.
pub fn hub_page(nav: &[(String, String)], title: &str) -> Option<String> {
    /* i18n-ok: page titles from hub */
    nav.iter().find(|(p, t)| t == title || page_header(p) == Some(title)).map(|(p, _)| p.clone())
        .or_else(|| OLD_TITLES.iter().find(|(t, _)| *t == title).map(|(_, p)| p.to_string()))
        .or_else(|| (title == "About").then(|| "about".to_string()))
}
/// Whether the hub still shows another page than the one chosen here (a press on the nav, or the gear, not answered yet): the dialog then draws
/// the chosen page's title and this device's rows on it at once, and the hub's rows when they come.
pub fn hub_behind(ui: &SettingsUi, hub_title: &str) -> bool { !ui.page.is_empty() && hub_page(&ui.nav, hub_title).as_deref() != Some(ui.page.as_str()) }
/// The page whose Advanced fold is drawn now, if one is (the e2e drivers' `set-adv:<page>`).
pub fn adv_shown(this: &Backplane) -> Option<String> {
    let ui = &this.screens.settings_ui;
    if !is_open(this) || ui.accounts || ui.hubs { return None }
    let rows = parse(&this.data["settings"]);
    let on_page = this.data["settings"].is_object() && !ui.keys && matches!(shown(&rows), Shown::Page) && !hub_behind(ui, &rows[0].label);
    let page = page_shown(ui, if on_page { rows[0].label.as_str() } else { "" }, ui.keys);
    let adv = device_section(&page, &device_rows(&this.local)).iter().any(is_adv) || (on_page && rows.iter().any(is_adv));
    adv.then_some(page)
}
/// Individual named fold keys drawn on the current Settings page (e.g. `accounts/add`, `mouse/Board and schematic: each input`),
/// registered alongside `adv_shown` so scripted clicks can target any named fold.
pub fn adv_folds(this: &Backplane) -> Vec<String> {
    let ui = &this.screens.settings_ui;
    if !is_open(this) || ui.hubs || ui.permissions { return vec![] }
    let rows = parse(&this.data["settings"]);
    let on_page = this.data["settings"].is_object() && !ui.keys && matches!(shown(&rows), Shown::Page) && !hub_behind(ui, &rows[0].label);
    let page = page_shown(ui, if on_page { rows[0].label.as_str() } else { "" }, ui.keys);
    if ui.accounts || page == "accounts" {
        let mut out = vec![super::accounts::ADD_FOLD.to_string()];
        if super::accounts::has_quiet_fold(&this.screens.acct) {
            out.push(super::accounts::QUIET_FOLD.to_string());
        }
        return out;
    }
    let mut list = device_section(&page, &device_rows(&this.local));
    if on_page { list.extend(rows); }
    let folded: Vec<usize> = (0..list.len()).filter(|&i| is_adv(&list[i])).collect();
    folds(&page, &list, &folded).into_iter().map(|f| f.key).collect()
}
/// What a shut fold says at its right: how it is set (the hub's words), else how many settings are under it.
fn fold_says(f: &Fold, list: &[Row]) -> String { if f.sum.is_empty() { f.rows.iter().filter(|&&i| !is_heading(&list[i])).count().to_string() } else { tr_lines(&f.sum) } }
/// A fold line: the chevron the sidebar's folds use, its name, and at its right `says`. A press opens or shuts it (`toggle_adv` on `key`); it stays
/// where it is (the rows appear under it).
pub(super) fn fold_el(cx: &mut Context<Backplane>, light: bool, key: &str, label: &str, says: &str, open: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (page, to) = (key, key.to_string());
    let d = div().id(SharedString::from(format!("set-adv-{key}"))).mt_2().px_4().py(px(7.)).flex().items_center().justify_between().gap_3().cursor_pointer().map(|d| super::kit::plain(light, d))
        .child(div().flex().flex_1().min_w_0().items_center().gap_2()
            .child(div().flex_shrink_0().child(crate::art::icon(if open { "chevron-down" } else { "chevron-right" }, 14., c("dim"))))
            .child(div().flex_1().min_w_0().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::MEDIUM).text_color(c("text")).child(label.to_string())))
        .when(!says.is_empty(), |d| d.child(div().flex_shrink_0().max_w(relative(0.45)).min_w_0().truncate().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(says.to_string())));
    // its rectangle for the e2e drivers (BACKPLANE_GPUI_RECTS=1 only): `set-adv:<page>`
    let d = if crate::art::rects_on() { let rn = format!("set-adv:{page}"); d.relative().child(crate::art::probe_rect(rn.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&rn, r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { d };
    d.on_click(cx.listener(move |this, _, _, cx| toggle_adv(this, &to, cx))).into_any_element()
}

thread_local! { static FRESH: std::cell::RefCell<Option<(crate::i18n::Lang, std::rc::Rc<Vec<Row>>)>> = const { std::cell::RefCell::new(None) }; }
/// A fresh install's `device_rows` (what `mark_device` compares with), built once for the language on show: they were built again at every
/// frame the dialog drew. Their words follow the language alone (the labels, the keys' names), so a change of it builds them anew.
pub fn fresh_device_rows() -> std::rc::Rc<Vec<Row>> {
    let lang = crate::i18n::active_lang();
    FRESH.with(|f| {
        let mut f = f.borrow_mut();
        match &*f { Some((l, rows)) if *l == lang => rows.clone(), _ => { let rows = std::rc::Rc::new(device_rows(&crate::local::Local::default())); *f = Some((lang, rows.clone())); rows } }
    })
}
/// This device's rows, under the headings `device_section` sorts them by onto the pages of their topic: what only this computer decides.
/// Every button is `local:<name>` with a value; none reaches the hub.
#[path="../../../host/src/files/editor_choices.rs"]
mod editor_choices;
fn editor_field(l:&crate::local::Local) -> Field {
    Field {name:"local-editor".into(), hint:"zed {path}:{line}:{col}".into(), value:l.editor.clone(), secret:false, vault:false} // i18n-ok: literal argv template
}

/// Open in Editor's note: the chosen editor when it is not on this device any more, and with none found the names that are looked for. Else nothing.
fn editor_note(installed: &[(&str, &str)], chosen: &str) -> String {
    let gone = editor_choices::EDITORS.iter().find(|(id, _)| *id == chosen && !installed.iter().any(|(i, _)| i == id));
    let mut v: Vec<String> = gone.map(|(_, name)| tf("gpui.editor.gone", &[("name", (*name).into())])).into_iter().collect();
    if installed.is_empty() { v.push(tf("gpui.editor.empty", &[("names", editor_choices::EDITORS.iter().map(|(_, n)| *n).collect::<Vec<_>>().join(", ").into())])); }
    v.join("\n")
}
pub fn device_rows(l: &crate::local::Local) -> Vec<Row> {
    use crate::local as lo;
    let b = |label: &str, name: &str, value: &str, on: bool| Btn { label: label.into(), action: format!("local:{name}"), value: value.into(), on };
    let r = |label: &str, note: &str, buttons: Vec<Btn>| Row { label: label.into(), note: note.into(), buttons, fields: vec![], qr: vec![], qrnote: String::new(), local: true, tone: String::new(), ..Default::default() };
    static INSTALLED: std::sync::OnceLock<Vec<(&str,&str)>> = std::sync::OnceLock::new();
    let installed = INSTALLED.get_or_init(||editor_choices::EDITORS.iter().copied().filter(|(id,_)|editor_choices::find(id).is_some()).collect());
    let auto = installed.first().map_or_else(|| crate::i18n::t("gpui.viewerbg.auto"), |(_,name)| tf("gpui.editor.auto", &[("name", (*name).into())]));
    let mut editors = vec![b(&auto,"editor","",l.editor.is_empty())];
    editors.extend(installed.iter().map(|(id,lab)|b(lab,"editor",id,l.editor==*id)));
    editors.push(b(&crate::i18n::t("gpui.editor.default"),"editor","system",l.editor=="system"));
    editors.push(Btn {label: crate::i18n::t("gpui.editor.test"), action:"editor-test".into(), value:String::new(), on:false});
    let editor_note = editor_note(installed, &l.editor);
    let mut rows = vec![
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Appearance", "", vec![]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Language", "", crate::i18n::CHOICES.iter().map(|(k, key)| b(&crate::i18n::t(key), "lang", k, l.lang == *k)).collect()),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Theme", "", theme::list().iter().map(|(k, lab)| b(lab, "theme", k, l.theme == *k)).collect()),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Accent", "", theme::ACCENTS.iter().map(|(id, lab, _)| b(lab, "accent", id, if l.accent.is_empty() { *id == "orange" } else { l.accent == *id })).collect()),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("App icon", "Dock and title-bar icon. Auto uses the accented Studio icon in Studio mode.", crate::appicon::ICONS.iter().map(|(id, lab)| b(lab, "app-icon", id, l.app_icon == *id)).collect()),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Editor interface", "Studio puts KiCad's canvas inside Backplane's own menus, tools and panels. Classic keeps KiCad's own window parts.", vec![b("Classic", "editor-shell", "off", !l.editor_shell), b("Studio", "editor-shell", "on", l.editor_shell)]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Splash screen", "When Backplane starts in Studio", vec![b("On", "splash", "on", l.splash), b("Off", "splash", "off", !l.splash)]),
        Row {fields:vec![editor_field(l)], ..r("Open in Editor", &editor_note, editors)}, // i18n-ok: stable row name translated by row_el
        // the text size: a slider (its stops are the setting's steps) and Reset beside it
        Row { raw: serde_json::json!({"slider": {"name": "text", "min": lo::TEXT_PCT.0, "max": lo::TEXT_PCT.1, "step": lo::TEXT_PCT.2, "value": l.text_pct}}),
            /* i18n-ok: drawn through trs by row_el, nav_title or the title */ ..r("Text size", &tf("gpui.settings.textpct", &[("pct", l.text_pct.into())]), vec![b("Reset", "text-reset", "", l.text_pct != 100)]) }, // lit when there is something to reset
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Font", "", lo::FONTS.iter().map(|(k, lab)| b(lab, "font", k, l.face().as_ref() == *k)).collect()),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("3D viewer background", "", lo::VIEWER_BGS.iter().map(|(k, lab)| b(lab, "viewer-bg", k, l.viewer_bg == *k)).collect()),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Custom background colour", lo::VIEWER_BG_SWATCHES.iter().find(|(_, c)| l.viewer_bg == "custom" && l.viewer_bg_rgb == *c).map_or("", |(lab, _)| *lab), lo::VIEWER_BG_SWATCHES.iter().map(|(lab, c)| b(lab, "viewer-bg-color", &format!("{c:06x}"), l.viewer_bg == "custom" && l.viewer_bg_rgb == *c))
            /* i18n-ok: drawn through trs by row_el */ .chain([b("Lighter", "viewer-bg-shade", "+", false), b("Darker", "viewer-bg-shade", "-", false)]).collect()),
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("3D renderer", "Auto uses the dedicated GPU for heavy models.", lo::SOLID_RENDERERS.iter().map(|(k, lab)| b(lab, "solid-renderer", k, l.solid_renderer == *k)).collect()),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Layout", "", vec![]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Sidebar width", &tf("gpui.settings.px", &[("px", l.sidebar_px.into())]), vec![b("Narrower", "sidebar-width", "-", false), b("Wider", "sidebar-width", "+", false)]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Sidebar", "At launch", vec![b("Open", "sidebar-open", "on", l.sidebar_open), b("Folded", "sidebar-open", "off", !l.sidebar_open)]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Opens on", "", lo::VIEWS.iter().map(|(k, lab)| b(lab, "default-view", k, l.default_view == *k)).collect()),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Notifications", "", vec![]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Desktop notifications", "", vec![b("On", "notifications", "on", l.notifications), b("Off", "notifications", "off", !l.notifications)]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Streaming", "", vec![]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Streamer mode", &format!("{} · {}{}", trs("Hides accounts, projects, paths and keys. Drawings stay visible."), crate::keys::hint(l, "streamer"), crate::streamer::active().map(|m| {
            let (p, a, g) = m.counts;
            /* i18n-ok: translated label and three numeric counts */ format!("\n{} · {p} / {a} / {g}", trs("Projects / accounts / groups"))
        /* i18n-ok: switch labels translated in row_el */ }).unwrap_or_default()), vec![b("On", "streamer", "on", l.streamer), b("Off", "streamer", "off", !l.streamer)]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Turn on while the screen is shared", crate::streamer::detect::what_auto_sees(), vec![b("On", "streamer-share", "on", l.streamer_share), b("Off", "streamer-share", "off", !l.streamer_share)]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Turn on while a recording app runs", "", vec![b("On", "streamer-apps", "on", l.streamer_apps), b("Off", "streamer-apps", "off", !l.streamer_apps)]),
        /* i18n-ok: drawn through trs by row_el, nav_title or the title */ r("Keyboard shortcuts", "", vec![]),
    ];
    for x in crate::keys::TABLE {
        if x.kind == crate::keys::Kind::Fixed { rows.push(r(&format!("{} · {}", trs(x.label), trs(x.scope)), &tf("gpui.keys.fixed", &[("key", crate::keys::hint(l, x.id).into())]), vec![])); }
        else { let k = crate::keys::hint(l, x.id); rows.push(r(&format!("{} · {}", trs(x.label), trs(x.scope)), &tf("gpui.keys.now", &[("key", k.clone().into())]), vec![b(&k, "shortcut", x.id, false)])); }
    }
    /* i18n-ok: drawn through trs by row_el, nav_title or the title */ rows.push(r("Shortcuts to defaults", "", vec![b("Reset", "shortcuts-reset", "", false)]));
    rows
}

#[cfg(test)]
mod tests {    use super::*;
    #[test] fn a_to_do_pressed_twice_is_one_and_an_answer_that_never_comes_holds_none_up() {
        let sent = |ago: u64| TodoSent { id: 1, thread: "t1".into(), text: "order parts".into(), at: std::time::Instant::now().checked_sub(std::time::Duration::from_secs(ago)).unwrap() };
        assert!(!todo_waits(None, "t1", "order parts")); assert!(todo_waits(Some(&sent(0)), "t1", "order parts"));
        assert!(!todo_waits(Some(&sent(0)), "t1", "order more parts")); assert!(!todo_waits(Some(&sent(0)), "t2", "order parts")); assert!(!todo_waits(Some(&sent(11)), "t1", "order parts"));
    }
    #[test] fn enter_in_the_masked_box_is_its_save() {
        assert_eq!(secret_enter(&serde_json::json!({"thread":{"secretBox":{"save":"@secret\u{1f}gh"}}})).as_deref(), Some("@secret\u{1f}gh"));
        assert_eq!(secret_enter(&serde_json::json!({"thread":{}})), None, "no box, nothing to save");
    }
    #[test] fn a_save_finds_the_masked_box_of_its_own_row() {
        let b = |action: &str, value: &str| serde_json::json!({"label": action, "action": action, "value": value, "on": false});
        let masked = |n: &str| serde_json::json!({"name": n, "secret": true, "vault": true, "value": ""});
        let data = serde_json::json!({"settings": {"rows": [
            {"label": "Jev", "fields": [masked("tskey"), {"name": "vjevmodel", "value": ""}], "buttons": [b("secret-save", "typesafe-api-key\u{1f}p"), b("setting", "x=1"), b("voice-jev-model", "")]},
            {"label": "OpenAI", "fields": [masked("kval")], "buttons": [b("secret-save", "@apikey\u{1f}@voice"), b("voice-op", "unkey")]},
            {"label": "Sign in", "fields": [masked("sikeys")], "buttons": [b("open-url", "https://x"), b("secret-save", "@signin\u{1f}p1\u{1f}claude")]},
        ]}, "tour": {"rows": [{"label": "Hosting", "fields": [masked("sval")], "buttons": [b("secret-save", "boat-key\u{1f}p\u{1f}"), b("copy", "c")]}]}});
        let rows = masked_rows(&data);
        for (field, value) in [("tskey", "typesafe-api-key\u{1f}p"), ("kval", "@apikey\u{1f}@voice"), ("sikeys", "@signin\u{1f}p1\u{1f}claude"), ("sval", "boat-key\u{1f}p\u{1f}")] {
            let save = enter_press(&rows, field).unwrap_or_else(|| panic!("Enter in {field} does nothing"));
            assert_eq!((save.action.as_str(), save.value.as_str()), ("secret-save", value));
            assert_eq!(own_box(&rows, &save).map(|f| f.name.as_str()), Some(field));
        }
        assert!(enter_press(&rows, "vjevmodel").is_none(), "Enter in the model's box does not save the key");
        let chat = Btn { label: "Save".into(), action: "secret-save".into(), value: "gh\u{1f}\u{1f}t1".into(), on: true };
        assert!(own_box(&rows, &chat).is_none(), "the chat's secret box is no row's");
        assert_eq!((box_tag("tskey"), box_tag("msec.a"), box_tag("tskey")), ("vault:tskey", "vault:msec.a", "vault:tskey"));
    }
    #[test] fn a_row_keeps_its_words_readable_and_its_chips_inside_the_room_they_have() {
        let fonts: Vec<f32> = ["Noto Sans Mono", "JetBrains Mono", "Fira Code", "IBM Plex Mono", "Source Code Pro"].iter().map(|l| chip_w(l)).collect();
        // wide: beside the words, the chips in lines no wider than the controls' room
        let wide = row_fit(fit(1400., 900.).rows, &fonts, 0., 0.); assert!(!wide.stack);
        let fits = |avail: f32, f: &RowFit| { let room = if f.stack { avail } else { (avail - LABEL_MIN - GAP).min(CONTROLS_MAX) }; let mut i = 0; for &n in &f.lines { let w: f32 = fonts[i..i + n].iter().sum::<f32>() + 4. * (n as f32 - 1.); assert!(n == 1 || w <= room, "{w} > {room}"); i += n; } assert_eq!(i, fonts.len()); };
        fits(fit(1400., 900.).rows, &wide);
        // every window from phone-thin to wide: the words keep LABEL_MIN beside the controls, or have the whole row with the controls under them
        for w in [420., 500., 600., 700., 800., 900., 1000., 1200.] {
            let avail = fit(w, 700.).rows; let f = row_fit(avail, &fonts, 0., 0.); fits(avail, &f);
            if !f.stack { assert!(avail - LABEL_MIN - GAP >= fonts.iter().copied().fold(0., f32::max), "{w}"); }
        }
        assert!(row_fit(fit(420., 700.).rows, &fonts, 0., 0.).stack, "a thin window stacks");
        assert!(row_fit(fit(420., 700.).rows, &[], 260., 0.).stack, "and a text field goes under its words");
        assert!(!row_fit(fit(1400., 900.).rows, &[], 260., 0.).stack);
        assert_eq!(row_fit(100., &[300.], 0., 0.).lines, vec![1], "a chip wider than the room still has a line");
        assert_eq!(row_fit(2000., &[50.; 9], 0., 0.).lines, vec![6, 3], "at most CHIPS_PER_LINE a line");
        assert_eq!(row_fit(400., &[90.; 4], 0., 0.), RowFit { stack: true, lines: vec![4] }, "a choice one chip a line beside its words goes under them");
        assert_eq!(row_fit(400., &[70.; 2], 0., 0.), RowFit { stack: false, lines: vec![2] }, "a short one stays beside them");
        assert!(chip_w("日本語") > chip_w("abc"));
    }
    use core::prelude::v1::test;
    fn j(s: &str) -> Value { serde_json::from_str(s).unwrap() }
    #[test] fn rows_parse_with_buttons_fields_and_qr_and_a_vault_field_keeps_no_hub_value() {
        let r = parse(&j(r#"{"rows":[{"label":"Theme","note":"light or dark","buttons":[{"label":"Dark","action":"theme","value":"dark","on":true},{"label":"Light","action":"theme","value":"light","on":false}]},
            {"label":"Key","note":"","buttons":[],"fields":[{"name":"kname","hint":"name","secret":false,"value":"OPENAI"},{"name":"kval","hint":"value","secret":true,"vault":true,"value":"leaked-from-hub"}]},
            {"label":"Pair","note":"","buttons":[],"qr":["101","010","101"],"qrnote":"scan"}]}"#));
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].buttons[0], Btn { label: "Dark".into(), action: "theme".into(), value: "dark".into(), on: true });
        assert!(!r[1].fields[0].vault && r[1].fields[0].value == "OPENAI"); assert!(r[1].fields[1].vault && r[1].fields[1].value.is_empty(), "a vault value is never taken from the hub");
        assert_eq!(r[2].qr.len(), 3); assert_eq!(r[2].qrnote, "scan"); assert!(parse(&Value::Null).is_empty());
    }
    #[test] fn a_button_press_is_its_action_and_a_form_field_change_is_bfield_name_unit_text() {
        match press(&Btn { label: "x".into(), action: "theme".into(), value: "dark".into(), on: false }) { Command::Action(a, v) => assert_eq!((a.as_str(), v.as_str()), ("theme", "dark")), c => panic!("{c:?}") }
        match field_command("kname", "OPENAI_API_KEY") { Command::Action(a, v) => { assert_eq!(a, "bfield"); assert_eq!(v, "kname\u{1f}OPENAI_API_KEY"); } c => panic!("{c:?}") }
    }
    #[test] fn a_sign_in_box_goes_as_its_own_request_and_names_its_field() {
        let (m, p) = save_request("@signin-key\u{1f}p1\u{1f}grok", "", "xai-SECRET").unwrap();
        assert_eq!((m.as_str(), p["action"].as_str(), p["value"].as_str(), p["fields"]["sikeys"].as_str()), ("machines.page.act", Some("secret-save"), Some("@signin-key\u{1f}p1\u{1f}grok"), Some("xai-SECRET")));
        assert_eq!(save_request("@signin-sync", "", "CODE#S").unwrap().1["fields"]["sicode"], "CODE#S");
        assert_eq!(save_request("@signin\u{1f}p1\u{1f}claude", "", "  CODE#STATE\r\n").unwrap().1["fields"]["sikeys"], "CODE#STATE", "trailing newlines/spaces from pasting are trimmed");
        assert_eq!(save_request("@signin-sync", "", "\nCODE#STATE \n").unwrap().1["fields"]["sicode"], "CODE#STATE");
        assert_eq!(signin_field("@apikey\u{1f}X"), None); assert!(save_request("@signin\u{1f}p1\u{1f}codex", "", " \r\n ").is_err());
        assert!(ONE_LINE.contains(&"sikeys") && ONE_LINE.contains(&"sicode"), "sign-in code boxes stay single-line");
    }
    /// The secret never rides a view action: typing in a vault field sends nothing, and the Save is a direct request.
    #[test] fn only_web_addresses_open() { assert!(openable("https://backplane.works/privacy") && openable("http://127.0.0.1:1/x")); for u in ["file:///etc/passwd", "javascript:alert(1)", "https://a b", "", "ftp://x"] { assert!(!openable(u), "{u}"); } }
    #[test] fn a_vault_value_never_travels_as_a_command_action() {
        let vault = Field { name: "kval".into(), hint: "".into(), secret: true, value: String::new(), vault: true };
        let plain = Field { name: "kname".into(), hint: "".into(), secret: false, value: String::new(), vault: false };
        assert!(change(&vault, "sk-SECRET").is_none()); assert!(change(&plain, "OPENAI").is_some());
        let (m, p) = save_request("@apikey\u{1f}OPENAI", "", "sk-SECRET").unwrap();
        assert_eq!((m.as_str(), p["op"].as_str(), p["name"].as_str(), p["value"].as_str()), ("bots.voice", Some("api-add"), Some("OPENAI"), Some("sk-SECRET")));
        let cmd = Command::Rpc(m, Secret(p), "key");
        assert!(!format!("{cmd:?}").contains("SECRET"), "Debug of a request shows no secret"); assert!(!format!("{vault:?}").contains("SECRET"));
        let (m, p) = save_request("db\u{1f}for the db\u{1f}t1", "", "pw").unwrap();
        assert_eq!((m.as_str(), p["name"].as_str(), p["purpose"].as_str(), p["thread"].as_str()), ("secret.set", Some("db"), Some("for the db"), Some("t1")));
        assert!(save_request("@apikey\u{1f}X", "", "   ").is_err(), "no value, no request"); assert!(save_request("@apikey\u{1f}", "", "v").unwrap_err().contains("Name"), "no name says why");
        assert_eq!(save_request("@apikey\u{1f}old", "typed", "v").unwrap().1["name"], "typed", "the name typed last wins");
    }
    #[test] fn echoes_are_ignored_and_a_real_clear_after_catching_up_is_taken() {
        let mut e = Echo::new("");
        for t in ["a", "ab", "abc"] { e.remember(t); }
        assert!(!e.on_hub("a", "abc"), "a late echo of an older text"); assert!(!e.on_hub("ab", "abc"));
        assert!(!e.on_hub("abc", "abc"), "caught up: the log is settled");
        assert!(e.on_hub("", "abc"), "the hub cleared the field (a Save or a Set): that is a real change");
        let mut f = Echo::new(""); f.remember("x");
        assert!(f.on_hub("changed on another device", "x"), "a real change from elsewhere");
    }
    #[test] fn device_inventory_is_all_still_reachable() {
        let rows = device_rows(&crate::local::Local::default());
        let pages = ["appearance", "notifications", "privacy", "@keys"];
        let on: Vec<Row> = pages.iter().flat_map(|p| device_section(p, &rows)).collect();
        let names: Vec<String> = on.iter().flat_map(|r| r.buttons.iter().filter_map(|b| b.action.strip_prefix("local:").map(str::to_string)).chain(slider_of(&r.raw).map(|s| s.name))).collect();
        let mut expected_names = vec!["lang", "theme", "accent", "app-icon", "editor-shell", "splash", "editor", "viewer-bg", "viewer-bg-color", "viewer-bg-shade", "text-reset", "font", "sidebar-width", "sidebar-open", "default-view", "notifications", "streamer", "streamer-share", "streamer-apps", "shortcut", "shortcuts-reset", "text"];
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        expected_names.push("solid-renderer");
        for n in expected_names {
            assert!(names.iter().any(|x| x == n), "local:{n} is on no page");
        }
        let controls = |r: &&Row| !r.buttons.is_empty() || slider_of(&r.raw).is_some();
        assert_eq!(on.iter().filter(controls).count(), rows.iter().filter(controls).count(), "every row with a control is on a page, once");
        let mut expected_appearance = vec!["Language", "Theme", "Accent", "App icon", "Editor interface", "Splash screen", "Open in Editor", "Text size", "Font", "3D viewer background", "Custom background colour"];
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        expected_appearance.push("3D renderer");
        expected_appearance.extend(["Sidebar width", "Sidebar", "Opens on"]);
        assert_eq!(device_section("appearance", &rows).iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), expected_appearance,
            "Appearance and Layout, without their headings, in their order");
        assert_eq!(device_section("notifications", &rows).iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["Desktop notifications"]);
        assert_eq!(device_section("privacy", &rows).iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["Streamer mode", "Turn on while the screen is shared", "Turn on while a recording app runs"]);
        assert!(device_section("cad", &rows).is_empty() && device_section("@device", &rows).is_empty());
        // Keyboard: Shortcuts to defaults first, then what can be changed, the fixed keys last and folded
        let k = device_section("@keys", &rows);
        let first_fixed = k.iter().position(is_adv).expect("fixed keys");
        assert!(k[..first_fixed].iter().all(|r| !r.buttons.is_empty()) && k[first_fixed..].iter().all(|r| is_adv(r) && r.buttons.is_empty()), "the changeable keys, then the fixed ones");
        assert_eq!(k[0].label, "Shortcuts to defaults"); assert!(k[1..first_fixed].iter().all(|r| r.buttons[0].action == "local:shortcut"), "then each key in its order");
        // Text size: its Reset lit only when there is a size to reset
        let reset = |pct: u32| { let l = crate::local::Local { text_pct: pct, ..Default::default() }; device_section("appearance", &device_rows(&l)).into_iter().find(|r| r.label == "Text size").unwrap().buttons[0].on };
        assert!(!reset(100) && reset(110));
        assert_eq!(k.len(), crate::keys::TABLE.len() + 1);
    }
    #[test] fn general_holds_no_shortcut_rows_even_with_every_fold_open() {
        let rows = device_section("general", &device_rows(&crate::local::Local::default()));
        assert!(rows.len() > 4, "General still has this device's rows");
        for r in &rows {
            assert!(!r.buttons.iter().any(|b| b.action.starts_with("local:shortcut")), "{} belongs on Keyboard shortcuts", r.label);
            assert!(!r.buttons.is_empty() || !crate::keys::TABLE.iter().any(|k| k.label == r.label), "{} is a fixed key", r.label);
        }
        let folded: Vec<usize> = (0..rows.len()).filter(|&i| is_adv(&rows[i])).collect();
        let f = folds("general", &rows, &folded);
        assert_eq!(f.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(), [DEVICE_FOLD]);
        assert!(f[0].rows.len() < 10, "the fold is a handful of rows: {}", f[0].rows.len());
    }
    #[test] fn named_folds_keep_their_rows_their_state_and_the_rest_under_advanced() {
        let list = parse(&serde_json::json!({"rows": [
            {"label": "Plain", "note": "", "buttons": [{"label": "On", "action": "a", "value": "", "on": true}]},
            {"label": "Loose", "adv": true, "buttons": [{"label": "On", "action": "b", "value": "", "on": true}]},
            {"label": "Webhook", "note": "Off", "adv": true, "fold": true},
            {"label": "Address", "adv": true, "buttons": [{"label": "Save", "action": "c", "value": "", "on": true}]},
            {"label": "Empty one", "note": "0", "adv": true, "fold": true}]}));
        let folded: Vec<usize> = (0..list.len()).filter(|&i| is_adv(&list[i])).collect();
        let f = folds("p", &list, &folded);
        assert_eq!(f.iter().map(|f| (f.label.as_str(), f.sum.as_str(), f.rows.clone())).collect::<Vec<_>>(), [("Advanced", "", vec![1]), ("Webhook", "Off", vec![3])], "a fold with nothing in it is not drawn, and no row is in two");
    }
    #[test] fn a_row_with_only_a_drop_down_is_a_setting_not_a_heading() {
        let r = parse(&serde_json::json!({"rows": [{"label": "Time zone", "note": "", "buttons": [], "select": {"id": "tzname", "current": "UTC", "options": []}}, {"label": "Time zone", "note": "", "buttons": []}]}));
        assert!(!is_heading(&r[0]) && is_heading(&r[1]));
    }
    #[test] fn the_editor_row_speaks_only_when_an_editor_is_missing() {
        let all = editor_choices::EDITORS; let (one, other) = (all[0], all[1]);
        assert_eq!(editor_note(&[one], ""), ""); assert_eq!(editor_note(&[one], one.0), ""); assert_eq!(editor_note(&[one], "system"), ""); assert_eq!(editor_note(&[one], "my-ed {path}"), "", "a template is the person's own");
        assert_eq!(editor_note(&[one], other.0), format!("{} not found on this device.", other.1));
        let none = editor_note(&[], ""); assert!(all.iter().all(|(_, n)| none.contains(n)), "{none}");
        assert_eq!(editor_note(&[], one.0).lines().count(), 2);
    }
    #[test] fn two_folds_of_one_name_open_apart() {
        let fold = |n: &str| serde_json::json!({"label": "Set up hub", "note": n, "adv": true, "fold": true}); let step = serde_json::json!({"label": "Move", "note": "x", "adv": true});
        let list = parse(&serde_json::json!({"rows": [fold("a"), step.clone(), fold("b"), step]}));
        let f = folds("m", &list, &[0, 1, 2, 3]);
        assert_eq!(f.iter().map(|f| (f.sum.as_str(), f.rows.clone())).collect::<Vec<_>>(), [("a", vec![1]), ("b", vec![3])]); assert_ne!(f[0].key, f[1].key);
    }
    #[test] fn a_page_key_opens_every_fold_and_a_folds_own_key_turns_that_one_over() {
        let mut adv = HashSet::new();
        assert!(!fold_opened(&adv, "p", "p/A"));
        open_fold(&mut adv, "p", "p/A"); assert!(fold_opened(&adv, "p", "p/A") && !fold_opened(&adv, "p", "p/B"));
        let mut adv: HashSet<String> = ["p".to_string()].into(); assert!(fold_opened(&adv, "p", "p/A"));
        adv.insert("p/A".into()); assert!(!fold_opened(&adv, "p", "p/A") && fold_opened(&adv, "p", "p/B"));
        open_fold(&mut adv, "p", "p/A"); assert!(fold_opened(&adv, "p", "p/A"), "a search lands in it whatever was pressed before");
    }
    #[test] fn two_switches_share_a_line_and_anything_with_words_keeps_its_own() {
        assert_eq!(pairs(&[true, true, true, false, true, true]), [0..2, 2..3, 3..4, 4..6]);
        assert_eq!(pairs(&[]), Vec::<std::ops::Range<usize>>::new());
        let sw = |note: &str| parse(&serde_json::json!({"rows": [{"label": "X", "note": note, "buttons": [{"label": "On", "action": "setting", "value": "x=on", "on": true}, {"label": "Off", "action": "setting", "value": "x=off", "on": false}]}]})).remove(0);
        assert!(tile(&sw("")) && !tile(&sw("Says what it does.")));
    }
    #[test] fn an_older_hubs_page_titles_still_name_their_page() {
        for (t, p) in OLD_TITLES { assert_eq!(hub_page(&[], t).as_deref(), Some(*p), "{t}"); }
        let nav = vec![("agents".to_string(), "Agents".to_string())];
        assert_eq!(hub_page(&nav, "Agents").as_deref(), Some("agents")); assert_eq!(hub_page(&nav, "Agents & Permissions").as_deref(), Some("agents"));
    }

    #[test]
    fn action_pending_labels_double_submit_and_clearing() {
        assert_eq!(pending_action_label("machine-home", "p1"), Some("Moving…"));
        assert_eq!(pending_action_label("machine-home-replace", "p1"), Some("Moving…"));
        assert_eq!(pending_action_label("alwayson-move", "p1"), Some("Moving…"));
        assert_eq!(pending_action_label("alwayson-move-replace", "p1"), Some("Moving…"));
        assert_eq!(pending_action_label("secret-save", "@signin\u{1f}p1\u{1f}claude"), Some("Sending…"));
        assert_eq!(pending_action_label("secret-save", "@signin-key\u{1f}p1\u{1f}grok"), Some("Sending…"));
        assert_eq!(pending_action_label("secret-save", "@signin-sync"), Some("Sending…"));
        assert_eq!(pending_action_label("secret-save", "mcp-gh\u{1f}token"), None);
        assert_eq!(pending_action_label("machine-signin", "p1\u{1f}claude"), Some("Starting…"));
        assert_eq!(pending_action_label("machine-signin-sync", ""), Some("Starting…"));
        assert_eq!(pending_action_label("machine-signin-install", "p1\u{1f}grok"), Some("Installing…"));
        assert_eq!(pending_action_label("machine-signin-open", "p1"), Some("Checking…"));
        assert_eq!(pending_action_label("enterprise-connect", "vm1"), Some("Connecting…"));
        assert_eq!(pending_action_label("enterprise-vm-connect", "vm1"), Some("Connecting…"));
        assert_eq!(pending_action_label("enterprise-autolink-reconnect", ""), Some("Connecting…"));
        assert_eq!(pending_action_label("copy", "abc"), None);

        let before = serde_json::json!({"rows":[
            {"label":"3. Move Uberbot to box","buttons":[{"label":"Move Uberbot to box","action":"alwayson-move","value":"p1","on":true}]}
        ]});
        let snap = settings_snapshot(&before);
        let mut p = ActionPending::default();
        let g1 = p.start("alwayson-move", "p1", snap.clone(), None);
        assert!(g1.is_some(), "first click enters pending state immediately");
        assert_eq!(p.label_for("alwayson-move", "p1"), Some("Moving…"));
        assert!(p.start("alwayson-move", "p1", snap.clone(), None).is_none(), "double-submit blocked while in flight");

        // Identical settings snapshot from unrelated background picture keeps optimistic Moving… label.
        p.reconcile(&before);
        assert_eq!(p.label_for("alwayson-move", "p1"), Some("Moving…"));

        // Hub publishes moving / done / error state: clears automatically.
        let moving = serde_json::json!({"rows":[
            {"label":"3. Move Uberbot to box","note":"Moving Uberbot…","buttons":[]}
        ]});
        p.reconcile(&moving);
        assert!(!p.is_pending("alwayson-move", "p1"));

        // Refusal clears non-RPC actions immediately.
        assert!(p.start("machine-signin-open", "p1", snap.clone(), None).is_some());
        assert!(p.start("secret-save", "@signin\u{1f}p1\u{1f}claude", String::new(), Some("signin")).is_some());
        p.on_refused();
        assert!(!p.is_pending("machine-signin-open", "p1"), "non-RPC action cleared on refusal");
        assert_eq!(p.label_for("secret-save", "@signin\u{1f}p1\u{1f}claude"), Some("Sending…"), "direct RPC stays until rpc_done");

        // RPC completion clears on both ok and err.
        assert!(p.start("secret-save", "@signin\u{1f}p1\u{1f}claude", String::new(), Some("signin")).is_none(), "double-submit blocked for signin RPC");
        p.finish_rpc("signin");
        assert!(!p.is_pending("secret-save", "@signin\u{1f}p1\u{1f}claude"), "cleared on rpc_done");

        // Retry after err works cleanly.
        assert!(p.start("secret-save", "@signin\u{1f}p1\u{1f}claude", String::new(), Some("signin")).is_some());
        p.finish_rpc("signin");
        assert!(!p.is_pending("secret-save", "@signin\u{1f}p1\u{1f}claude"));
    }

    #[test]
    fn setting_slider_parses_action_unit_and_snaps_0_to_100() {
        let raw = serde_json::json!({
            "slider": { "name": "notify.sound.volume", "action": "setting", "unit": "%", "min": 0, "max": 100, "step": 5, "value": 40 }
        });
        let sl = slider_of(&raw).expect("slider parses");
        assert_eq!(sl.name, "notify.sound.volume");
        assert_eq!(sl.action.as_deref(), Some("setting"));
        assert_eq!(sl.unit.as_deref(), Some("%"));
        assert_eq!(sl.value, 40);
        assert!((slider_frac(&sl) - 0.4).abs() < 1e-6);
        assert_eq!(slider_at(&sl, 0., 0., SLIDER_W), 0);
        assert_eq!(slider_at(&sl, SLIDER_W / 2., 0., SLIDER_W), 50);
        assert_eq!(slider_at(&sl, SLIDER_W, 0., SLIDER_W), 100);
    }
}

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r154_settings_double, |a, cx, rx| {
    for op in ["key-del", "mcp-remove"] {
        let mut b = Btn { label: String::new(), action: op.into(), value: "item".into(), on: false };
        on_press(a, &b, cx);
        b.on = true;
        on_press(a, &b, cx);
        let mut sent = 0;
        while let Ok(c) = rx.try_recv() {
            if matches!(c, Command::Action(ref name, _) if name == op) { sent += 1; }
        }
        assert_eq!(sent, 1, "{op}");
    }
});
