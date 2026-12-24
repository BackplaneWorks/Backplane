//! The model picker over the composer, as 0.14 drew it (src/web/view.bend's View.mp.*, src/core/modelpick.bend): three columns, agent | model | effort.
//! The hub sends `thread.picker` (the thread's own agent, model and effort, each list with the one in force marked; each agent with what it is and whether it
//! can be used) and `thread.pickerAgents` (every agent's models, each with what its CLI calls it, and the efforts each model takes). A cursor moves over them on
//! this client with no request per key (Tab and Shift+Tab go from column to column, Up and Down within one, Left and Right move the effort from any column);
//! Enter applies it and shuts the picker, Escape only shuts it. A click applies at once and the picker stays open (`plan`). The model column has a search and
//! scrolls through every matching model without artificial truncation; the effort column is a meter, a bar a step, the steps the model does not take drawn but disabled.
use crate::{hub::Command, string, theme, Backplane};
use super::composer::Composer;
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Choice { pub label: String, pub value: String, pub on: bool, pub note: String, pub ok: bool, pub efforts: Option<Vec<String>>,
    /// a model row's speed dial: its detents (Normal first, each with its cost as `note`); None or empty: Normal only
    pub speeds: Option<Vec<Choice>> }
#[derive(Clone, Debug, PartialEq)]
pub struct Section { pub title: &'static str, pub action: &'static str, pub choices: Vec<Choice> }

fn choices(v: &Value) -> Vec<Choice> {
    v.as_array().into_iter().flatten().map(|c| Choice { label: string(c, "label"), value: string(c, "value"), on: c["on"].as_bool().unwrap_or(false),
        note: { let n = string(c, "note"); if n.is_empty() { string(c, "cost") } else { n } }, ok: c["ok"].as_bool().unwrap_or(true),
        efforts: c["efforts"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()), speeds: c["speeds"].as_array().map(|_| choices(&c["speeds"])) }).collect()
}
pub fn parse(picker: &Value) -> Vec<Section> {
    /* i18n-ok: section titles, drawn through trs in head */ [("Agent", "provider", "providers"), ("Model", "model", "models"), ("Effort", "effort", "efforts"), ("Speed", "speed", "speeds")].into_iter()
        .map(|(title, action, key)| Section { title, action, choices: choices(&picker[key]) }).filter(|s| !s.choices.is_empty()).collect()
}
/// "@claude" (a provider row's value) as the hub names the agent.
pub fn bare(provider: &str) -> &str { provider.strip_prefix('@').unwrap_or(provider) }
/// The sections with the cursor on `provider`: another agent's models and efforts in place of the thread's. Nothing in them is in force, so nothing is marked.
pub fn for_provider(picker: &Value, agents: &Value, provider: &str) -> Vec<Section> {
    let own = parse(picker);
    let unmarked = |v: &Value| -> Vec<Choice> { choices(v).into_iter().map(|c| Choice { on: false, ..c }).collect() };
    if provider.is_empty() || provider == provider_of(&own) {
        // the thread's own lists; the effort column is the agent's (its default model's) when the hub sent it: the thread's own model's are on its row only when they differ
        let Some(mut es) = agents[bare(&provider_of(&own))]["efforts"].as_array().map(|_| unmarked(&agents[bare(&provider_of(&own))]["efforts"])) else { return own };
        if let Some(own_eff) = own.iter().find(|s| s.action == "effort") {
            for c in &mut es {
                if let Some(m) = own_eff.choices.iter().find(|x| x.value == c.value) {
                    c.ok = m.ok;
                    if !m.note.is_empty() { c.note = m.note.clone(); }
                }
            }
            for m in &own_eff.choices {
                if !es.iter().any(|c| c.value == m.value) {
                    es.push(Choice { on: false, ..m.clone() });
                }
            }
        }
        let mut out: Vec<Section> = own.into_iter().filter(|s| s.action != "effort").collect();
        /* i18n-ok: section titles, drawn through trs in head */ if !es.is_empty() { out.push(Section { title: "Effort", action: "effort", choices: es }); }
        return out
    }
    let a = &agents[bare(provider)];
    let mut models = unmarked(&a["models"]);
    let ok = a["ok"].as_bool().unwrap_or(true);
    if models.is_empty() && ok { models.push(Choice { label: "default".into(), value: String::new(), on: false, note: String::new(), ok: true, efforts: None, speeds: None }); }
    let mut out: Vec<Section> = own.into_iter().filter(|s| s.action == "provider").collect();
    /* i18n-ok: section titles, drawn through trs in head */ out.push(Section { title: "Model", action: "model", choices: models });
    let efforts = unmarked(&a["efforts"]);
    /* i18n-ok: section titles, drawn through trs in head */ if !efforts.is_empty() { out.push(Section { title: "Effort", action: "effort", choices: efforts }); }
    out
}
/// Why the cursor's agent cannot be used, or "" (the hub says: its CLI is not installed, or it lists no models).
pub fn agent_why(rows: &[Section], provider: &str, agents: &Value) -> String {
    let said = string(&agents[bare(provider)], "why");
    if !said.is_empty() { return said }
    rows.iter().find(|s| s.action == "provider").and_then(|s| s.choices.iter().find(|c| c.value == provider)).filter(|c| !c.ok).map(|c| c.note.clone()).unwrap_or_default()
}
/// What the cursor's agent needs when its CLI is older than Backplane supports ("update needed: v0.1, needs ≥ v0.2"), from the hub's agents.
pub fn update_note(agents: &Value, provider: &str) -> Option<String> { agents[bare(provider)]["update"].as_str().filter(|n| !n.is_empty()).map(str::to_string) }
pub fn agent_ok(rows: &[Section], provider: &str) -> bool {
    rows.iter().find(|s| s.action == "provider").and_then(|s| s.choices.iter().find(|c| c.value == provider)).map_or(true, |c| c.ok)
}

/// The columns, in the order Tab goes through them; the speed dial's only while the cursor's model takes a speed past Normal (`ncols`).
pub const COLS: [&str; 4] = ["provider", "model", "effort", "speed"];
/// How many columns Tab goes round for the cursor's model: the dial's too when it has more than one detent.
pub fn ncols(rows: &[Section], model: &str) -> usize { if detents(rows, model).len() > 1 { 4 } else { 3 } }
pub fn col_of(action: &str) -> usize { COLS.iter().position(|c| *c == action).unwrap_or(1) }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key { Tab, BackTab, Up, Down, Left, Right }
/// What Enter would apply, and the column the keys are in; a draft until then.
#[derive(Clone, Debug, PartialEq)]
pub struct Cursor { pub col: usize, pub provider: String, pub model: String, pub effort: String, pub speed: String }
impl Cursor {
    /// The thread's own agent, model and effort, in the model column.
    pub fn own(all: &[Section]) -> Self {
        let on = |a: &str| all.iter().find(|s| s.action == a).and_then(|s| s.choices.iter().find(|c| c.on)).map(|c| c.value.clone()).unwrap_or_default();
        Self { col: 1, provider: on("provider"), model: on("model"), effort: on("effort"), speed: on("speed") }
    }
    fn value(&self, col: usize) -> &str { match col { 0 => &self.provider, 1 => &self.model, 2 => &self.effort, _ => &self.speed } }
    /// Another agent starts on its default model, the thread's agent on the thread's model; the effort stays.
    pub fn set(&mut self, col: usize, v: &str, own: &Cursor) {
        match col {
            0 => { if self.provider != v { self.model = if v == own.provider { own.model.clone() } else { String::new() }; self.provider = v.to_string(); } }
            1 => self.model = v.to_string(),
            2 => self.effort = v.to_string(),
            _ => self.speed = v.to_string(),
        }
    }
}

// ---- the effort chips (ordered by scale, localized, with CLI descriptions) ----
/// Canonical order for known effort levels: agent default ("") first, then off/none/auto/minimal/low/medium/high/xhigh/max/ultra/persistent.
/// Any future harness-defined level outside this table is appended in the order its CLI reported it.
const SCALE: [&str; 12] = ["", "off", "none", "auto", "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "persistent"];
#[derive(Clone, Debug, PartialEq)]
pub struct Step { pub level: String, pub on: bool, pub note: String }
/// The levels the cursor's model takes ("" first; none when it takes none): its own list when the hub sent one, else its agent's,
/// filtered by `ok` so organization effort caps disable disallowed levels cleanly.
pub fn levels(rows: &[Section], model: &str) -> Vec<String> {
    let effort_sec = rows.iter().find(|s| s.action == "effort");
    let denied: Vec<&str> = effort_sec
        .map(|s| s.choices.iter().filter(|c| !c.ok).map(|c| c.value.as_str()).collect())
        .unwrap_or_default();
    if let Some(own) = rows
        .iter()
        .find(|s| s.action == "model")
        .and_then(|s| s.choices.iter().find(|c| c.value == model))
        .and_then(|c| c.efforts.clone())
    {
        return own
            .into_iter()
            .filter(|e| !denied.iter().any(|d| *d == e.as_str()))
            .collect();
    }
    effort_sec
        .map(|s| s.choices.iter().filter(|c| c.ok).map(|c| c.value.clone()).collect())
        .unwrap_or_default()
}
/// Order effort ids by `SCALE` with any unknown harness-specific levels appended in their reported order.
pub fn steps(es: &[String]) -> Vec<Step> {
    let has = |x: &str| es.iter().any(|e| e == x);
    let mut v: Vec<Step> = SCALE.iter().filter(|x| has(x)).map(|x| Step { level: x.to_string(), on: true, note: String::new() }).collect();
    for e in es {
        if !SCALE.contains(&e.as_str()) && !v.iter().any(|s| s.level == *e) {
            v.push(Step { level: e.clone(), on: true, note: String::new() });
        }
    }
    v
}
/// Effort chips for `model`: every level the model supports (ordered by `SCALE`, with unknown levels appended),
/// keeping enterprise-capped levels visible as disabled (`on: false`) with their cap reason or CLI description in `note`.
pub fn steps_for(rows: &[Section], model: &str) -> Vec<Step> {
    let effort_sec = rows.iter().find(|s| s.action == "effort");
    let raw: Vec<String> = if let Some(own) = rows
        .iter()
        .find(|s| s.action == "model")
        .and_then(|s| s.choices.iter().find(|c| c.value == model))
        .and_then(|c| c.efforts.clone())
    {
        own
    } else {
        effort_sec.map(|s| s.choices.iter().map(|c| c.value.clone()).collect()).unwrap_or_default()
    };
    let mut out = steps(&raw);
    if let Some(sec) = effort_sec {
        for s in &mut out {
            if let Some(c) = sec.choices.iter().find(|c| c.value == s.level) {
                s.on = c.ok;
                s.note = c.note.clone();
            }
        }
    }
    out
}
/// The step lit for effort `e`: `e` when the model takes it, else the agent's default; None when the model takes no effort.
pub fn lit(ss: &[Step], e: &str) -> Option<String> {
    let on: Vec<&Step> = ss.iter().filter(|s| s.on).collect();
    if on.iter().any(|s| s.level == e) { Some(e.to_string()) } else if on.iter().any(|s| s.level.is_empty()) { Some(String::new()) } else { None }
}
fn cap_first(s: &str) -> String {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) => c.to_uppercase().collect::<String>() + cs.as_str(),
        None => String::new(),
    }
}
fn effort_i18n_key(id: &str) -> Option<&'static str> {
    match id {
        "default" => Some("model.level.default"),
        "auto" => Some("model.level.auto"),
        "off" => Some("model.level.off"),
        "none" => Some("model.level.none"),
        "minimal" => Some("model.level.minimal"),
        "low" => Some("model.level.low"),
        "medium" => Some("model.level.medium"),
        "high" => Some("model.level.high"),
        "xhigh" => Some("model.level.xhigh"),
        "max" => Some("model.level.max"),
        "ultra" => Some("model.level.ultra"),
        "persistent" => Some("model.level.persistent"),
        _ => None,
    }
}
/// Clean localized label for an effort level: resolves `model.level.*` (distinguishing the agent's own
/// default from an explicit `"auto"` level, and displaying `"Extra high"` in English for `"xhigh"`),
/// falling back to a humanized form for future harness-defined levels.
pub fn effort_label(e: &str, ss: &[Step]) -> String {
    let id = if e.is_empty() {
        if ss.iter().any(|s| s.level == "auto") { "default" } else { "auto" }
    } else {
        e
    };
    if let Some(key) = effort_i18n_key(id) {
        let translated = crate::i18n::t(key);
        if id == "xhigh" && translated == "xhigh" {
            return crate::i18n::t("ios.effort.xhigh");
        }
        return cap_first(&translated);
    }
    cap_first(id.replace(['_', '-'], " ").trim())
}
/// More (Up, Right) or less (Down, Left) effort from the step lit, stopping at the ends; a model with nothing to pick leaves it.
fn step(c: &Cursor, ss: &[Step], more: bool) -> String {
    let on: Vec<&str> = ss.iter().filter(|s| s.on).map(|s| s.level.as_str()).collect();
    let Some(now) = lit(ss, &c.effort) else { return c.effort.clone() };
    let i = on.iter().position(|l| *l == now).unwrap_or(0);
    on[if more { (i + 1).min(on.len().saturating_sub(1)) } else { i.saturating_sub(1) }].to_string()
}

// ---- the speed dial (screens/dial.rs draws it) ----
/// The detents of the cursor's model: its row's, as the hub sent them (agents/speed.rs); none for Normal only.
pub fn detents(rows: &[Section], model: &str) -> Vec<Choice> {
    rows.iter().find(|s| s.action == "model").and_then(|s| s.choices.iter().find(|c| c.value == model)).and_then(|c| c.speeds.clone()).unwrap_or_default()
}
/// The detent the dial rests on for speed `v`: its own, else Normal (the first).
pub fn detent_at(ds: &[Choice], v: &str) -> usize { ds.iter().position(|d| d.value == v).unwrap_or(0) }
/// The speed a cursor applies: its own when the model takes it, else Normal ("").
pub fn speed_applied(c: &Cursor, rows: &[Section]) -> String { let ds = detents(rows, &c.model); ds.get(detent_at(&ds, &c.speed)).map(|d| d.value.clone()).unwrap_or_default() }
fn turn(c: &Cursor, rows: &[Section], up: bool) -> String {
    let ds = detents(rows, &c.model); if ds.len() < 2 { return c.speed.clone() }
    ds[super::dial::step(ds.len(), detent_at(&ds, &c.speed), up)].value.clone()
}

/// The row of `s` the cursor is on.
pub fn at(s: &Section, c: &Cursor) -> Option<usize> { s.choices.iter().position(|x| x.value == c.value(col_of(s.action))) }
/// What a key does to the cursor over the rows on show. Tab and Shift+Tab go round the three columns; Up and Down go round the rows of the agent and model columns
/// and step the effort in its own (Up is more); Left and Right step the effort from any column and stop at its ends.
pub fn key(k: Key, c: &Cursor, rows: &[Section], own: &Cursor) -> Cursor {
    let mut n = c.clone();
    let ss = steps(&levels(rows, &c.model));
    let nc = ncols(rows, &c.model);
    match k {
        Key::Tab => n.col = (c.col.min(nc - 1) + 1) % nc,
        Key::BackTab => n.col = (c.col.min(nc - 1) + nc - 1) % nc,
        Key::Up | Key::Down | Key::Left | Key::Right if c.col == 3 => n.speed = turn(c, rows, matches!(k, Key::Up | Key::Right)),
        Key::Up | Key::Down if c.col == 2 => n.effort = step(c, &ss, k == Key::Up),
        Key::Up | Key::Down => if let Some(s) = rows.iter().find(|s| col_of(s.action) == c.col).filter(|s| !s.choices.is_empty()) {
            let len = s.choices.len() as i32; let d = if k == Key::Down { 1 } else { -1 };
            let to = match at(s, &n) { Some(i) => (i as i32 + d).rem_euclid(len), None if d > 0 => 0, None => len - 1 };
            n.set(n.col, &s.choices[to as usize].value, own);
        },
        Key::Left | Key::Right => n.effort = step(c, &ss, k == Key::Right),
    }
    if n.col == 3 && ncols(rows, &n.model) < 4 { n.col = 2 } // a model with Normal only has no dial to be in
    n
}
/// The search changed: the cursor goes to the first model it finds, which is what Enter then takes.
pub fn settle(c: &Cursor, rows: &[Section], own: &Cursor) -> Cursor {
    let mut n = c.clone();
    if let Some(m) = rows.iter().find(|s| s.action == "model").and_then(|s| s.choices.first()) { n.col = 1; n.set(1, &m.value, own); }
    n
}
/// The model a cursor applies: its own when the provider lists it (or lists none yet), else the provider's default ("").
pub fn model_applied(c: &Cursor, rows: &[Section]) -> String {
    if c.model.is_empty() { return String::new() }
    match rows.iter().find(|s| s.action == "model") {
        Some(s) if !s.choices.is_empty() && !s.choices.iter().any(|ch| ch.value == c.model) => String::new(),
        _ => c.model.clone(),
    }
}
/// The effort a cursor applies: the one lit (an effort the model does not take is the agent's default; none when it takes none).
pub fn effort_applied(c: &Cursor, rows: &[Section]) -> String { lit(&steps(&levels(rows, &c.model)), &c.effort).unwrap_or_else(|| c.effort.clone()) }
/// The requests that apply a cursor against the thread's own: another agent is one switch carrying the model and any new effort, the same agent asks for what changed, nothing changed asks for nothing.
pub fn plan(c: &Cursor, now: &Cursor) -> Vec<Command> {
    let speed = (c.speed != now.speed).then(|| Command::Action("speed".into(), c.speed.clone()));
    if c.provider != now.provider {
        let mut v = format!("{}\u{1f}{}", bare(&c.provider), c.model);
        if c.effort != now.effort { v.push('\u{1f}'); v.push_str(&c.effort); }
        return std::iter::once(Command::Action("provider".into(), v)).chain(speed).collect();
    }
    let mut out = vec![];
    if c.model != now.model { out.push(Command::Action("model".into(), c.model.clone())); }
    if c.effort != now.effort { out.push(Command::Action("effort".into(), c.effort.clone())); }
    out.extend(speed);
    out
}
/// The model list's row that shows the cursor's model (the list holds model rows only).
pub fn child_of(rows: &[Section], c: &Cursor) -> Option<usize> { rows.iter().find(|s| s.action == "model").and_then(|s| at(s, c)) }
/// The keycap in a column's head, read from the column the keys are in.
pub fn cap(col: usize, here: usize, n: usize) -> &'static str {
    if col >= n { return "" } // a dial with Normal only: Tab does not go there
    /* i18n-ok: a key name */ if col == 2 && here != 3 { "←→" } else if col == here { if col == 3 { "←→" } else { "↑↓" } } else if col == (here + 1) % n { "Tab" } else { "⇧Tab" }
}

/// What the menu keeps between frames: the search box, the scroll of the model list, the cursor once a key moved it (with its thread: a cursor moved on another thread is not this one's);
/// where the chip and its row were last drawn (the menu floats from them, and a press on the chip is not a press outside the menu) and the height the open menu holds (screens/combo.rs `hold`).
#[derive(Clone, Debug, PartialEq)]
pub struct PendingFav { pub want: bool, pub seq: u64, pub acked: bool, pub acked_pictures: u8 }

#[derive(Default)]
pub struct Pick {
    pub reset_tick: Option<(u64, Task<()>)>,
    pub search: Option<Entity<Composer>>, pub q: String, pub scroll: ScrollHandle, pub ascroll: ScrollHandle, pub cur: Option<(String, Cursor)>,
    pub row: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>, pub chip: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>, pub held: std::rc::Rc<std::cell::Cell<[f32; 3]>>,
    /// the speed dial: where its knob was drawn, the scroll not yet a detent, and whether the press now down has dragged it (then its click is not a click)
    pub dial: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>, pub wheel: std::rc::Rc<std::cell::Cell<f32>>, pub dragged: std::rc::Rc<std::cell::Cell<bool>>,
    /// the knob is held down (its own record: not every platform's pointer says which button a move carries)
    pub held_dial: std::rc::Rc<std::cell::Cell<bool>>,
    /// optimistic pending favorite toggles (`"provider/model" -> PendingFav`) awaiting hub confirmation
    pub fav_pending: std::collections::BTreeMap<String, PendingFav>,
    pub fav_seq: u64,
    pub fav_inflight: std::collections::VecDeque<(String, u64)>,
    pub fav_migrate_keys: Vec<(String, u64)>,
    pub fav_migrated: bool }

/// The provider in force (the marked choice of the provider section), "" when the hub lists none.
pub fn provider_of(sections: &[Section]) -> String {
    sections.iter().find(|s| s.action == "provider").and_then(|s| s.choices.iter().find(|c| c.on)).map(|c| c.value.clone()).unwrap_or_default()
}
pub fn norm_fav_pair_opt(provider: &str, model: &str) -> Option<(String, String)> {
    if provider.chars().any(char::is_control) || model.chars().any(char::is_control) {
        return None;
    }
    let p = bare(provider.trim()).trim().to_ascii_lowercase();
    let m = model.trim();
    if p.is_empty() || m.is_empty() || p.contains('/') || p.chars().any(char::is_whitespace) {
        return None;
    }
    if p.len() + 1 + m.len() > 200 {
        return None;
    }
    Some((p, m.to_string()))
}
pub fn norm_fav_key(provider: &str, model: &str) -> String {
    format!("{}/{}", bare(provider.trim()).trim().to_ascii_lowercase(), model.trim())
}
pub fn norm_fav_str(key: &str) -> String {
    match key.split_once('/') { Some((p, m)) => norm_fav_key(p, m), None => key.trim().to_string() }
}
pub fn fav_key(provider: &str, value: &str) -> String { norm_fav_key(provider, value) }

/// Legacy GPUI `local.favs` entries ready to migrate once when hub `picker.favorites` arrives empty.
pub fn legacy_favs_to_migrate(thread: &Value, local_favs: &[String], migrated: bool) -> Option<Vec<String>> {
    if migrated || local_favs.is_empty() {
        return None;
    }
    let arr = thread["picker"]["favorites"].as_array()?;
    if !arr.is_empty() {
        return None;
    }
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in local_favs {
        let Some((p, m)) = raw.split_once('/').and_then(|(p, m)| norm_fav_pair_opt(p, m)) else { continue };
        let k = format!("{p}/{m}");
        if seen.insert(k.clone()) {
            out.push(k);
            let encoded_len = serde_json::to_string(&out).map_or(usize::MAX, |s| s.len());
            if encoded_len > 4096 {
                out.pop();
                break;
            }
            if out.len() >= 64 {
                break;
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Effective favorite model keys (`"provider/model"`), preferring hub's `thread.picker.favorites` over local fallback, with optimistic `pending` applied.
pub fn favorites_of(thread: &Value, local_fallback: &[String], pending: &std::collections::BTreeMap<String, PendingFav>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    fn push_unique(out: &mut Vec<String>, k: String) {
        if !k.is_empty() && k.contains('/') && !out.iter().any(|x| x == &k) { out.push(k); }
    }
    if let Some(arr) = thread["picker"]["favorites"].as_array() {
        for v in arr { if let Some(s) = v.as_str() { push_unique(&mut out, norm_fav_str(s)); } }
    } else {
        for s in local_fallback { push_unique(&mut out, norm_fav_str(s)); }
    }
    for (k, p) in pending {
        let nk = norm_fav_str(k);
        if p.want { push_unique(&mut out, nk); } else { out.retain(|x| x != &nk); }
    }
    out
}

/// Drop pending optimistic favorite toggles once the hub's `thread.picker.favorites` matches them or after acked pictures settle.
pub fn reconcile_fav_pending(thread: &Value, pending: &mut std::collections::BTreeMap<String, PendingFav>) {
    if let Some(arr) = thread["picker"]["favorites"].as_array() {
        let hub: Vec<String> = arr.iter().filter_map(Value::as_str).map(norm_fav_str).collect();
        pending.retain(|k, p| {
            let nk = norm_fav_str(k);
            if hub.iter().any(|x| x == &nk) == p.want {
                return false;
            }
            if p.acked {
                p.acked_pictures = p.acked_pictures.saturating_add(1);
                if p.acked_pictures >= 2 {
                    return false;
                }
            }
            true
        });
    } else {
        pending.retain(|_, p| !p.acked);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FavoriteItem { pub key: String, pub provider: String, pub model: String, pub label: String, pub note: String, pub on: bool, pub ok: bool, pub why: String }

/// Normalize short hyphenated version numbers (`5-6`, `4-5-1`) to dotted form (`5.6`, `4.5.1`)
/// without touching date suffixes (`-20251001`, `2025-08-07`) or non-numeric hyphens.
pub fn normalize_versions(s: &str) -> String {
    let low = s.to_lowercase();
    let b = low.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'-' && i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit() {
            let mut l = i;
            while l > 0 && b[l - 1].is_ascii_digit() { l -= 1; }
            let mut r = i + 1;
            while r < b.len() && b[r].is_ascii_digit() { r += 1; }
            let (llen, rlen) = (i - l, r - (i + 1));
            let after_year = l >= 2 && b[l - 1] == b'-' && {
                let mut y = l - 1;
                while y > 0 && b[y - 1].is_ascii_digit() { y -= 1; }
                (l - 1 - y) >= 4
            };
            if (1..=3).contains(&llen) && (1..=3).contains(&rlen) && !after_year {
                out.push(b'.');
                i += 1;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or(low)
}

fn contains_query_word(hay: &str, w: &str) -> bool {
    if !w.contains('.') { return hay.contains(w); }
    let lb = w.as_bytes().first().is_some_and(u8::is_ascii_digit);
    let rb = w.as_bytes().last().is_some_and(u8::is_ascii_digit);
    let hb = hay.as_bytes();
    let mut from = 0;
    while let Some(rel) = hay[from..].find(w) {
        let start = from + rel;
        let end = start + w.len();
        let ok_l = !lb || start == 0 || !hb[start - 1].is_ascii_digit();
        let ok_r = !rb || end == hb.len() || !hb[end].is_ascii_digit();
        if ok_l && ok_r { return true; }
        from = start + w.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Multi-word case-insensitive model query match, normalizing hyphenated version numbers (`5-6` ↔ `5.6`)
/// with digit boundaries while excluding date suffixes like `-20251001`.
pub fn matches_model_query(q: &str, hay: &str) -> bool {
    let norm_q = normalize_versions(q);
    let words: Vec<&str> = norm_q.split_whitespace().collect();
    if words.is_empty() { return true }
    let norm_hay = normalize_versions(hay);
    words.iter().all(|w| contains_query_word(&norm_hay, w))
}

/// Resolve persisted favorite keys against `thread["picker"]` and `thread["pickerAgents"]`, filtered by search query `q`.
pub fn favorite_items(thread: &Value, favs: &[String], q: &str) -> Vec<FavoriteItem> {
    let mine = parse(&thread["picker"]);
    let own = Cursor::own(&mine);
    let own_prov = bare(&own.provider).to_ascii_lowercase();
    let agents = &thread["pickerAgents"];
    let mut out = Vec::new();
    for raw in favs {
        let nk = norm_fav_str(raw);
        let Some((p, m)) = nk.split_once('/') else { continue };
        let (p, m) = (p.to_string(), m.to_string());
        if p.is_empty() || m.is_empty() { continue }
        let (mut ok, mut why) = if let Some(a) = agents.get(&p).filter(|a| a.is_object()) {
            (a["ok"].as_bool().unwrap_or(true), string(a, "why"))
        } else {
            let row = mine.iter().find(|s| s.action == "provider").and_then(|s| s.choices.iter().find(|c| bare(&c.value) == p));
            row.map_or((true, String::new()), |c| (c.ok, if c.ok { String::new() } else { c.note.clone() }))
        };
        let in_own = p == own_prov;
        let listed: Vec<Choice> = if in_own {
            mine.iter().find(|s| s.action == "model").map(|s| s.choices.clone()).unwrap_or_default()
        } else {
            choices(&agents[&p]["models"])
        };
        let has_catalog = listed.iter().any(|c| !c.value.is_empty());
        let choice = listed.into_iter().find(|c| c.value == m);
        if ok && has_catalog && choice.is_none() {
            ok = false;
            /* i18n-ok: fallback reason for missing model */ why = "not available on this machine".into();
        }
        let label = choice.as_ref().map(|c| c.label.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| m.clone());
        let note = choice.as_ref().map(|c| c.note.clone()).unwrap_or_default();
        /* i18n-ok: search haystack */ let hay = format!("{p} {m} {label} {note}");
        if !matches_model_query(q, &hay) { continue }
        out.push(FavoriteItem { key: nk, on: in_own && own.model == m, provider: p, model: m, label, note, ok, why });
    }
    out
}

/// How the menu lays out in the room it has: three columns when wide, the agents narrow beside the model list over the effort when less, one column at a time
/// (agent, then model, then effort, a back control in each head) when narrower still. Everything scales with the person's text size, and nothing is taller
/// than the window leaves: the lists shrink first, the menu scrolls inside last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode { Wide, Stack, Drill }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit { pub mode: Mode, pub s: f32, pub w: f32, pub agent_w: f32, pub effort_w: f32, pub list_h: f32, pub menu_h: f32, pub side_row: bool }
/// The menu's width: the composer's (0 until measured), kept to what the window shows of it.
pub fn menu_width(bar_w: f32, shown_w: f32) -> f32 { let shown = shown_w.max(280.); if bar_w > 0. { bar_w.min(shown) } else { shown.min(898.) } }
/// The menu's width (the composer's, 0 until measured), the height it may take (the room between the chip's row and the window's edge, screens/combo.rs `spot`), the text size in percent.
pub fn fit(menu_w: f32, room_h: f32, pct: u32) -> Fit {
    let s = (pct as f32 / 100.).clamp(0.6, 2.);
    let w = if menu_w > 0. { menu_w } else { 898. };
    let mode = if w >= 700. * s { Mode::Wide } else if w >= 420. * s { Mode::Stack } else { Mode::Drill };
    let agent_w = match mode { Mode::Wide => (220. * s).min(w * 0.3), Mode::Stack => (150. * s).min(w * 0.4), Mode::Drill => w };
    // the menu floats over the thread: it may take the room it is given, and no less than a usable minimum
    let menu_h = room_h.max(160.);
    let chrome = match mode { Mode::Wide => 64., Mode::Stack => 206., Mode::Drill => 64. } * s;
    let side = 150. * s; // Account and Usage under the columns: it scrolls inside its own cap, so it never pushes the lists out
    let list_h = (menu_h - chrome - side.min(menu_h * 0.35)).clamp(110. * s, 300. * s);
    Fit { mode, s, w, agent_w, effort_w: 250. * s, list_h, menu_h, side_row: w >= 760. * s }
}

/// The model rows for a search text and the starred models of `provider`: a model stays when every word of the text is in its id, label, or note (any case, equating `.` and `-`); the starred
/// ones lead, the hub's order otherwise; all matching models stay scrollable without artificial truncation. The other columns are never filtered.
pub fn arrange(sections: &[Section], provider: &str, q: &str, favs: &[String]) -> Vec<Section> {
    sections.iter().map(|s| {
        if s.action != "model" { return s.clone() }
        let mut ch: Vec<Choice> = s.choices.iter().filter(|c| matches_model_query(q, &format!("{} {} {}", c.value, c.label, c.note))).cloned().collect();
        ch.sort_by_key(|c| { let key = fav_key(provider, &c.value); !favs.iter().any(|f| norm_fav_str(f) == key) }); // stable: the rest keep the hub's order
        Section { choices: ch, ..s.clone() }
    }).collect()
}
/// Whether `thread` carries picker sections to draw (matching `shown` / `view`, which mount `PickInput`).
pub fn has_picker(thread: &Value) -> bool {
    let p = &thread["picker"];
    ["providers", "models", "efforts", "speeds"]
        .iter()
        .any(|k| p[*k].as_array().is_some_and(|a| !a.is_empty()))
}
/// The menu as it stands: the thread's own cursor, the cursor, every row for its agent, and the filtered rows on show.
pub struct Shown { pub own: Cursor, pub cur: Cursor, pub all: Vec<Section>, pub rows: Vec<Section> }
pub fn shown(thread: &Value, pick: &Pick, favs: &[String]) -> Option<Shown> {
    let mine = parse(&thread["picker"]);
    if mine.is_empty() { return None }
    let own = Cursor::own(&mine); let id = string(thread, "id");
    let mut cur = pick.cur.as_ref().filter(|(t, _)| *t == id).map_or_else(|| own.clone(), |(_, c)| c.clone());
    let all = for_provider(&thread["picker"], &thread["pickerAgents"], &cur.provider);
    cur.model = model_applied(&cur, &all);
    let rows = arrange(&all, &cur.provider, &pick.q, favs);
    Some(Shown { own, cur, all, rows })
}

/// A provider's colour and fallback initial: a square of its colour with its initial. (The hub sends no artwork; these stand in.)
pub fn mark(provider: &str) -> (u32, &'static str) {
    match provider { "claude" => (0xd97757, "A"), "codex" => (0x10a37f, "O"), "grok" => (0x6b7280, "X"), "muse" => (0x8b5cf6, "M"), "opencode" => (0x2563eb, "C"),
        "pi" => (0xdb2777, "π"), "omp" => (0xc026d3, "Ω"), "deepseek" => (0x4d6bfe, "D"), "antigravity" | "agy" => (0x4285f4, "G"), _ => (0x64748b, "?") }
}
pub fn logo(provider: &str) -> AnyElement {
    let provider = match bare(provider) { "agy" => "antigravity", p => p };
    let (rgb_, letter) = mark(provider);
    if let Some(m) = crate::art::mark_info(provider) { return crate::art::mark(m, 16., rgb_).into_any_element(); }
    div().w(px(16.)).h(px(16.)).flex_shrink_0().flex().items_center().justify_center().bg(rgb(rgb_)).text_color(rgb(0xffffff)).text_size(crate::scale::tpx(10.)).font_weight(FontWeight::BOLD).child(letter).into_any_element()
}

/// The thumb of a scroll bar: (top, height) in px inside a track of `track` px, for a view `view` px tall holding `max + view` px, scrolled `y` (>= 0).
pub fn thumb(track: f32, view: f32, max: f32, y: f32) -> Option<(f32, f32)> {
    if max <= 0.5 || track <= 0. { return None }
    let h = (track * view / (view + max)).clamp(24., track); Some(((track - h) * (y / max).clamp(0., 1.), h))
}

/// The note under the effort chips: what the thread's agent runs at, or that the cursor's model takes no effort.
pub fn meter_note(ss: &[Step], provider: &str, own: &Cursor) -> String {
    if ss.iter().all(|s| !s.on) { crate::i18n::tf("gpui.picker.no.effort", &[("agent", bare(provider).into())]) } else { crate::i18n::tf("gpui.picker.now", &[("effort", effort_label(&own.effort, ss).into())]) }
}

pub fn view(cx: &mut Context<Backplane>, light: bool, thread: &Value, open: bool, pick: &Pick, favs: &[String], f: &Fit) -> Option<AnyElement> {
    if !open { return None; }
    let c = |n: &str| theme::color(light, n);
    let z = |v: f32| px(v * f.s);
    let eff_favs = favorites_of(thread, favs, &pick.fav_pending);
    let fav_items = favorite_items(thread, &eff_favs, &pick.q);
    let Shown { cur, own, rows, .. } = shown(thread, pick, &eff_favs)?;
    let provider = cur.provider.clone();
    let drill = f.mode == Mode::Drill;
    // a column's head: its title (cut short, never over its keys), its keys; in a one-column menu a back control to the column before
    let plan_row = plan_once_row(cx, light, thread); // built before `head` borrows cx
    let perms_row = permissions_row(cx, light, thread);
    let nc = ncols(&rows, &cur.model);
    let speed_body = speed_dial(cx, light, &rows, &cur, &own, pick, f); // so is the dial
    let fav_strip = (!fav_items.is_empty()).then(|| {
        let mut chips = div().id("picker-fav-chips").max_h(px(110. * f.s)).overflow_y_scroll().px_3().pb_2().flex().flex_wrap().gap(z(6.));
        for (fi, item) in fav_items.iter().enumerate() {
            let (fp, fm, ok) = (item.provider.clone(), item.model.clone(), item.ok);
            let (fp2, fm2) = (fp.clone(), fm.clone());
            let mut tip_lines = vec![format!("{} · {}", item.provider, crate::i18n::trs(&item.label))];
            if !item.note.is_empty() { tip_lines.push(crate::i18n::trs(&item.note)); }
            if !item.ok && !item.why.is_empty() { tip_lines.push(crate::i18n::trs(&item.why)); }
            let main_btn = div().id(SharedString::from(format!("pick-fav-{fi}"))).flex().items_center().gap_2().px_2().py(px(3. * f.s))
                .when(ok, |d| d.cursor_pointer()).when(!ok, |d| d.opacity(0.55))
                .when(item.on, |d| d.child(div().text_color(c("accent")).child("✓")))
                .child(logo(&item.provider))
                .child(div().max_w(px(190. * f.s)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(if item.on { c("accent") } else { c("text") }).child(crate::i18n::trs(&item.label)))
                .tooltip(tip_of(tip_lines.join("\n"), light))
                .when(ok, |d| d.on_click(cx.listener(move |this, _, _, cx| this.picker_pick_favorite(&fp, &fm, cx))));
            let star_btn = div().id(SharedString::from(format!("pick-fav-star-{fi}"))).px(px(6. * f.s)).py(px(3. * f.s)).cursor_pointer()
                .border_l_1().border_color(if item.on { c("accent") } else { c("line") })
                .text_color(c("accent")).hover(|s| s.bg(c("raise")))
                .tooltip(tip_of(crate::i18n::trs("Remove from favorites"), light))
                .child("★")
                .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.picker_toggle_fav(&fp2, &fm2, cx); }));
            chips = chips.child(div().flex().items_center().border_1().border_color(if item.on { c("accent") } else { c("line") })
                .bg(if item.on { c("raise") } else { c("panel") }).hover(|st| st.bg(c("raise")))
                .child(main_btn).child(star_btn));
        }
        div().id("picker-favorites").w_full().min_w_0().flex().flex_col().border_b_1().border_color(c("line"))
            .child(div().px_3().pt_2().pb_1().flex().items_center().gap_1().text_size(z(11.))
                .child(div().text_color(c("accent")).child("★"))
                /* i18n-ok: section title, drawn through trs */ .child(div().text_color(c("faint")).child(crate::i18n::trs("Favorites").to_uppercase())))
            .child(chips)
    });
    let head = |col: usize, title: &str| {
        let back = (drill && col > 0).then(|| div().id(SharedString::from(format!("pick-back-{col}"))).flex_shrink_0().pr_2().cursor_pointer().text_color(c("dim")).child("‹")
            .on_click(cx.listener(move |this, _, _, cx| this.picker_go(col - 1, cx))));
        div().px_3().pt_2().pb_1().flex().items_center().gap_1().text_size(z(11.)).text_color(if col == cur.col { c("accent") } else { c("faint") })
            .children(back).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(crate::i18n::trs(title).to_uppercase()))
            .child(div().flex_shrink_0().whitespace_nowrap().child(cap(col, cur.col, nc)))
    };
    let col_w = match f.mode { Mode::Wide => (f.w - f.agent_w - f.effort_w).max(120. * f.s), Mode::Stack => (f.w - f.agent_w).max(120. * f.s), Mode::Drill => f.w };
    // the agent column: each agent, what it is dim beside it; the cursor's row raised with the accent edge, the thread's own ticked
    let agents_h = f.list_h + 64. * f.s + if f.mode == Mode::Stack { 142. * f.s } else { 0. };
    let mut agents = div().id("picker-agents").track_scroll(&pick.ascroll).w(px(f.agent_w)).flex_shrink_0().h(px(agents_h)).overflow_y_scroll().flex().flex_col().when(!drill, |d| d.border_r_1().border_color(c("line")));
    /* i18n-ok: section titles, drawn through trs in head */ agents = agents.child(head(0, "Agent"));
    for (ci, ch) in rows.iter().find(|s| s.action == "provider").map(|s| s.choices.clone()).unwrap_or_default().into_iter().enumerate() {
        let (here, value) = (ch.value == cur.provider, ch.value.clone());
        let full = if ch.note.is_empty() { ch.label.clone() } else { format!("{}  {}", ch.label, crate::i18n::trs(&ch.note)) };
        agents = agents.child(div().id(SharedString::from(format!("pick-a-{ci}"))).flex().items_center().gap_2().px_3().py_1().cursor_pointer().hover(|st| st.bg(c("raise")))
            .when(here, |d| d.bg(c("raise")).border_l_2().border_color(c("accent"))).when(!ch.ok, |d| d.opacity(0.55))
            .child(div().w(z(10.)).flex_shrink_0().text_color(c("accent")).child(if ch.value == own.provider { "✓" } else { "" }))
            .child(logo(&ch.value))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().when(here, |d| d.text_color(c("accent"))).child(ch.label.clone()))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(z(11.)).text_color(c("faint")).child(crate::i18n::trs(&ch.note)))
            .tooltip(tip_of(full, light))
            .on_click(cx.listener(move |this, _, _, cx| { this.picker_press(0, &value, cx); if drill { this.picker_go(1, cx) } })));
    }
    // the model column: the search, then each model's name and what its CLI calls it
    let why = agent_why(&rows, &provider, &thread["pickerAgents"]);
    let models = rows.iter().find(|s| s.action == "model").map(|s| s.choices.clone()).unwrap_or_default();
    let namew = (models.iter().map(|m| crate::i18n::trs(&m.label).chars().map(|c| if (c as u32) >= 0x1100 { 2 } else { 1 }).sum::<usize>()).max().unwrap_or(7).clamp(7, 34) as f32 * 7.3 * f.s + 8.).min((col_w - 70. * f.s).max(60. * f.s) * 0.6);
    let mut list = div().id("picker-list").track_scroll(&pick.scroll).h(px(f.list_h)).overflow_y_scroll().flex().flex_col().pb_1().pr(px(10.));
    /* i18n-ok: drawn through trs */ if models.is_empty() { list = list.child(div().px_3().py_1().text_color(c("faint")).child(crate::i18n::trs(if !why.is_empty() { &why } else if pick.q.trim().is_empty() { "No models" } else { "Nothing matches" }))); }
    let own_agent = cur.provider == own.provider;
    for (ci, ch) in models.iter().enumerate() {
        let value = ch.value.clone();
        let fav = fav_key(&provider, &ch.value);
        let starred = eff_favs.iter().any(|f| *f == fav);
        let here = ch.value == cur.model;
        let full = if ch.note.is_empty() { crate::i18n::trs(&ch.label) } else { format!("{}\n{}", crate::i18n::trs(&ch.label), crate::i18n::trs(&ch.note)) };
        let mut row = div().flex().items_center().hover(|st| st.bg(c("raise"))).when(here, |d| d.bg(c("raise"))).when(!ch.ok, |d| d.opacity(0.55))
            .child(div().id(SharedString::from(format!("pick-m-{ci}"))).flex_1().min_w_0().flex().items_center().gap_2().px_3().py_1().when(ch.ok, |d| d.cursor_pointer())
                .when(here && cur.col == 1, |d| d.border_l_2().border_color(c("accent")))
                .child(div().w(z(10.)).flex_shrink_0().text_color(c("accent")).child(if own_agent && ch.value == own.model { "✓" } else { "" }))
                .child(div().w(px(namew)).flex_shrink_0().overflow_hidden().whitespace_nowrap().text_ellipsis().when(here, |d| d.text_color(c("accent"))).child(crate::i18n::trs(&ch.label)))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(z(11.)).text_color(c("faint")).child(crate::i18n::trs(&ch.note)))
                .tooltip(tip_of(full, light))
                .when(ch.ok, |d| d.on_click(cx.listener(move |this, _, _, cx| { this.picker_press(1, &value, cx); if drill { this.picker_go(2, cx) } }))));
        if !ch.value.is_empty() {
            let (fp, fm) = (provider.clone(), ch.value.clone());
            /* i18n-ok: star tip drawn through trs */ let tip = crate::i18n::trs(if starred { "Remove from favorites" } else { "Add to favorites" });
            row = row.child(div().id(SharedString::from(format!("fav-{ci}"))).flex_shrink_0().px_2().py_1().cursor_pointer()
                .text_color(if starred { c("accent") } else { c("faint") }).when(!starred, |d| d.hover(|s| s.text_color(c("text"))))
                .tooltip(tip_of(tip, light))
                .child(if starred { "★" } else { "☆" })
                .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.picker_toggle_fav(&fp, &fm, cx); })));
        }
        list = list.child(row);
    }
    let (view_h, max, y) = (f32::from(pick.scroll.bounds().size.height), f32::from(pick.scroll.max_offset().height), -f32::from(pick.scroll.offset().y));
    let bar = thumb(view_h, view_h, max, y).map(|(top, h)| div().absolute().top(px(top)).right(px(2.)).w(px(6.)).h(px(h)).bg(c("faint")).opacity(0.7));
    let search = pick.search.clone().map(|s| div().mx_3().mb_1().px_2().py_1().border_1().border_color(c("line")).flex().items_center().gap_2().child(div().flex_shrink_0().text_color(c("faint")).child("⌕")).child(div().flex_1().min_w_0().overflow_hidden().child(s)));
    // the effort column: wrapping localized chips for the levels this model supports (including harness-specific modes
    // like Codex's `persistent`), with disabled chips for organization-capped levels and CLI descriptions on hover and below
    let ss = steps_for(&rows, &cur.model);
    let on_now = lit(&ss, &cur.effort);
    let active_note = on_now
        .as_deref()
        .and_then(|l| ss.iter().find(|s| s.level == l))
        .map(|s| s.note.as_str())
        .filter(|n| !n.is_empty());
    let mut chips = div().flex().flex_wrap().items_center().gap(z(6.)).px_3().pt_2();
    for (i, s) in ss.iter().enumerate() {
        let (litd, level, ok) = (on_now.as_deref() == Some(s.level.as_str()), s.level.clone(), s.on);
        let label = effort_label(&s.level, &ss);
        let tip = if !s.note.is_empty() {
            format!("{label}\n{}", crate::i18n::trs(&s.note))
        } else {
            String::new()
        };
        let chip = div()
            .id(SharedString::from(format!("pick-e-{i}")))
            .px_2()
            .py(px(3. * f.s))
            .border_1()
            .border_color(c(if litd { "accent" } else { "line" }))
            .bg(c(if litd { "raise" } else { "panel" }))
            .text_size(z(11.))
            .text_color(c(if litd { "accent" } else { "dim" }))
            .when(litd, |d| d.font_weight(FontWeight::SEMIBOLD))
            .when(ok, |d| d.cursor_pointer().hover(|st| st.bg(c("raise")).text_color(c("text"))))
            .when(!ok, |d| d.opacity(0.45))
            .when(!tip.is_empty(), |d| d.tooltip(tip_of(tip, light)))
            .child(label)
            .when(ok, |d| d.on_click(cx.listener(move |this, _, _, cx| this.picker_press(2, &level, cx))));
        chips = chips.child(chip);
    }
    /* i18n-ok: section titles, drawn through trs in head */ let effort_body = div().flex().flex_col().child(head(2, "Effort"))
        .when(!ss.is_empty(), |d| d.child(chips))
        .children(active_note.map(|n| div().px_3().pt_2().text_size(z(11.)).text_color(c("dim")).child(crate::i18n::trs(n))))
        .child(div().px_3().pt_2().pb_2().text_size(z(11.)).text_color(c("faint")).child(meter_note(&ss, &cur.provider, &own)))
        /* i18n-ok: section titles, drawn through trs in head */ .child(div().border_t_1().border_color(c("line")).child(head(3, "Speed")).child(speed_body));
    // an installed CLI older than Backplane supports: still offered, with what it needs and an Update button (the CLI's own updater, run by the hub)
    let update = update_note(&thread["pickerAgents"], &provider).map(|note| { let p = bare(&provider).to_string();
        div().mx_3().mb_1().px_2().py_1().flex().items_center().gap_2().border_1().border_color(c("line")).text_size(z(11.))
            .child(div().flex_1().min_w_0().text_color(c("faint")).child(crate::i18n::trs(&note)))
            /* i18n-ok: drawn through trs */ .child(div().id("picker-update").flex_shrink_0().px_2().cursor_pointer().text_color(c("accent")).child(crate::i18n::trs("Update"))
                .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(crate::hub::Command::Rpc("onboard.install".into(), super::settings::Secret(serde_json::json!({"tool": format!("update:{p}")})), "agent-update")); cx.notify(); }))) });
    /* i18n-ok: section titles, drawn through trs in head */ let model_col = div().flex_1().min_w_0().flex().flex_col().child(head(1, "Model")).children(update).children(search).child(div().relative().child(list).children(bar));
    let body = match f.mode {
        Mode::Wide => div().flex().items_start().child(agents).child(model_col)
            .child(div().id("picker-effort").w(px(f.effort_w)).flex_shrink_0().h(px(agents_h)).overflow_y_scroll().border_l_1().border_color(c("line")).child(effort_body)),
        Mode::Stack => div().flex().items_start().child(agents).child(div().flex_1().min_w_0().flex().flex_col().child(model_col).child(div().border_t_1().border_color(c("line")).child(effort_body))),
        Mode::Drill => div().flex().flex_col().child(match cur.col { 0 => agents.into_any_element(), 2 | 3 => effort_body.into_any_element(), _ => model_col.into_any_element() }),
    };
    // as tall as the agent column in every mode (one column at a time too): stepping from column to column or a shorter list leaves the menu's height as it is;
    // thread permissions and "Plan first, this turn only" under the columns, in every mode
    let body = body.id("picker").w_full().min_w_0().min_h(px(agents_h)).text_size(z(12.));
    Some(div().w_full().min_w_0().flex().flex_col().children(fav_strip).child(body)
        .children(perms_row.map(|r| div().pt_2().border_t_1().border_color(c("line")).child(r)).into_iter())
        .children(plan_row.map(|r| div().pt_2().border_t_1().border_color(c("line")).child(r)).into_iter())
        .into_any_element())
}

/// The speed dial under the effort meter: the knob, and beside it each detent's name and cost (a press picks it); the one in force lit. With Normal only
/// the knob is drawn dim with no pointer, and says on hover that the model runs at Normal speed only.
fn speed_dial(cx: &mut Context<Backplane>, light: bool, rows: &[Section], cur: &Cursor, own: &Cursor, pick: &Pick, f: &Fit) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let z = |v: f32| px(v * f.s);
    let ds = detents(rows, &cur.model);
    let size = 56. * f.s;
    let on = ds.len() > 1;
    let at = detent_at(&ds, &cur.speed);
    let knob = super::dial::knob(ds.len(), at, size, c("dim"), c("faint"), c("accent"), on, pick.dial.clone());
    let model = if cur.model.is_empty() { crate::i18n::trs("default") } else { cur.model.clone() };
    if !on {
        let why = crate::i18n::tf("gpui.picker.speed.normal.only", &[("model", model.into())]);
        return div().id("pick-speed").flex().items_center().gap_3().px_3().py_2().opacity(0.45)
            .child(knob).child(div().flex_1().min_w_0().text_size(z(11.)).text_color(c("faint")).child(why.clone()))
            .tooltip(tip_of(why, light)).into_any_element()
    }
    let (n, dial, wheel, dragged) = (ds.len(), pick.dial.clone(), pick.wheel.clone(), pick.dragged.clone());
    let values: Vec<String> = ds.iter().map(|d| d.value.clone()).collect();
    let (v1, v2, v3) = (values.clone(), values.clone(), values.clone());
    let (dr1, dr2) = (dragged.clone(), dragged.clone());
    let (h1, h2, h3, h4) = (pick.held_dial.clone(), pick.held_dial.clone(), pick.held_dial.clone(), pick.held_dial.clone());
    let knob_box = crate::ui::with_rect(div().id("pick-speed-knob"), || "pick:speed-knob".to_string()).flex_shrink_0().cursor_pointer()
        .child(knob)
        // a press starts a turn; a drag points it at the nearest detent; a click that did not drag goes to the next detent, round
        .on_mouse_down(MouseButton::Left, cx.listener(move |_, _: &MouseDownEvent, _, _| { dr1.set(false); h1.set(true) }))
        .on_mouse_up(MouseButton::Left, cx.listener(move |_, _: &MouseUpEvent, _, _| h2.set(false)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(move |_, _: &MouseUpEvent, _, _| h3.set(false)))
        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
            if !(e.dragging() || h4.get()) { return }
            let b = dial.get(); let (x0, y0) = (f32::from(b.origin.x) + f32::from(b.size.width) / 2., f32::from(b.origin.y) + f32::from(b.size.height) / 2.);
            let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
            if (x - x0).hypot(y - y0) < 6. { return } // too near the centre to say an angle
            dr2.set(true);
            let i = super::dial::nearest(n, super::dial::angle_at(x0, y0, x, y));
            if this.picker_cur_speed() != v1[i] { this.picker_press(3, &v1[i], cx) }
        }))
        .on_click(cx.listener(move |this, _, _, cx| {
            if dragged.replace(false) { return }
            let i = super::dial::next(n, detent_at_value(&v2, &this.picker_cur_speed())); this.picker_press(3, &v2[i], cx)
        }))
        // the wheel: up is faster, a notch a detent, stopping at the ends
        .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
            let (k, rest) = match e.delta { ScrollDelta::Lines(l) => (super::dial::notch(l.y), 0.), ScrollDelta::Pixels(p) => super::dial::wheel(wheel.get(), f32::from(p.y)) }; wheel.set(rest);
            if k == 0 { return }
            let mut i = detent_at_value(&v3, &this.picker_cur_speed());
            for _ in 0..k.unsigned_abs() { i = super::dial::step(n, i, k > 0) }
            if this.picker_cur_speed() != v3[i] { this.picker_press(3, &v3[i], cx) }
            cx.stop_propagation();
        }));
    let mut names = div().flex_1().min_w_0().flex().flex_col().gap(z(2.));
    for (i, d) in ds.iter().enumerate() {
        let (lit, value) = (i == at, d.value.clone());
        let here = cur.col == 3 && lit;
        names = names.child(div().id(SharedString::from(format!("pick-s-{i}"))).flex().items_center().gap_2().px_1().cursor_pointer().hover(|s| s.bg(c("raise")))
            .when(here, |d| d.border_l_2().border_color(c("accent")))
            .child(div().w(z(10.)).flex_shrink_0().text_color(c("accent")).child(if d.value == own.speed && cur.provider == own.provider && cur.model == own.model { "✓" } else { "" }))
            .child(div().flex_shrink_0().text_color(if lit { c("accent") } else { c("text") }).child(crate::i18n::trs(&d.label)))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(z(10.)).text_color(c("faint")).child(crate::i18n::trs(&d.note)))
            .on_click(cx.listener(move |this, _, _, cx| this.picker_press(3, &value, cx))));
    }
    let now = &ds[at];
    let tip = if now.note.is_empty() { crate::i18n::trs(&now.label) } else { format!("{}: {}", crate::i18n::trs(&now.label), crate::i18n::trs(&now.note)) };
    div().id("pick-speed").flex().items_center().gap_3().px_3().py_2().child(knob_box.tooltip(tip_of(tip, light))).child(names).into_any_element()
}
fn detent_at_value(values: &[String], v: &str) -> usize { values.iter().position(|x| x == v).unwrap_or(0) }

/// Runtime permission mode choices sent by the hub in `thread.permissions.choices` (#2408).
pub fn permission_choices(thread: &Value) -> Vec<Choice> {
    choices(&thread["permissions"]["choices"]).into_iter().filter(|c| !c.value.is_empty()).collect()
}

/// RPC payload sent when choosing a thread's runtime permission mode in the composer picker (#2408).
pub fn permission_mode_rpc(thread_id: &str, runtime: &str) -> Option<(&'static str, Value)> {
    if thread_id.is_empty() || runtime.is_empty() { return None }
    Some(("thread.modes", serde_json::json!({"thread": thread_id, "runtime": runtime})))
}

/// Thread permissions selector (`Approval required` / `Auto-accept edits` / `Auto` / `Full access`),
/// sending `thread.modes {thread, runtime}` so desktop users can adjust tool approvals for any agent (#2408).
fn permissions_row(cx: &mut Context<Backplane>, light: bool, thread: &Value) -> Option<AnyElement> {
    let items = permission_choices(thread);
    if items.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    // beside their heading when the menu has the room, else on lines of their own under it
    let least = crate::scale::tpx(190.);
    let mut chips = div().flex_grow().flex_shrink().flex_basis(least).min_w_0().flex().flex_wrap().items_center().gap_1();
    for (i, ch) in items.into_iter().enumerate() {
        let val = ch.value.clone();
        let on = ch.on;
        let ok = ch.ok;
        chips = chips.child(
            div().id(SharedString::from(format!("pick-perm-{i}")))
                .px_2().py(px(2.)).text_size(crate::scale::tpx(11.)).border_1()
                .border_color(c(if on { "accent" } else { "line" }))
                .bg(c(if on { "raise" } else { "panel" }))
                .text_color(c(if on { "accent" } else { "dim" }))
                .when(ok, |d| d.cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text"))))
                .when(!ok, |d| d.opacity(0.45))
                .child(crate::i18n::trs(&ch.label))
                .when(ok, |d| d.on_click(cx.listener(move |this, _, _, cx| {
                    if let Some((method, params)) = permission_mode_rpc(&this.selected, &val) {
                        let _ = this.tx.try_send(crate::hub::Command::Rpc(method.into(), super::settings::Secret(params), "permissions"));
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))),
        );
    }
    Some(div().id("pick-permissions").mx_3().mb_2().flex().flex_wrap().items_center().gap_2()
        .child(div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(crate::i18n::t("native.thread.permissions").to_uppercase()))
        .child(chips)
        .into_any_element())
}

/// "Plan first, this turn only" / Plan mode selector (a Claude thread): `1 turn`, `Always`, or `Off` synced with `thread.planMode`.
fn plan_once_row(cx: &mut Context<Backplane>, light: bool, thread: &Value) -> Option<AnyElement> {
    if thread["claude"] != true { return None }
    let c = |n: &str| theme::color(light, n);
    let on = thread["planOnce"] == true;
    let always = thread["planMode"]["interaction"] == "plan" && !on;
    let mode_chip = |id: &'static str, lbl: String, lit: bool| div().id(id).px(px(6.)).py(px(1.)).text_size(crate::scale::tpx(10.)).border_1()
        .border_color(c(if lit { "input" } else { "line" }))
        .bg(c(if lit { "raise" } else { "panel" }))
        .text_color(c(if lit { "input" } else { "dim" }))
        .hover(|s| s.bg(c("raise")).text_color(c("text")))
        .child(lbl);
    Some(crate::ui::with_rect(div().id("pick-plan-once"), || "pick:plan-once".to_string()).mx_3().mb_2().px_2().py_1().flex().items_center().gap_2().cursor_pointer().border_1()
        .border_color(c(if on || always { "input" } else { "line" })).hover(|s| s.bg(c("raise")))
        .child(div().w(crate::scale::tpx(12.)).text_color(c("input")).child(if on || always { "\u{2713}" } else { "" }))
        .child(div().flex_1().min_w_0().flex().flex_col()
            .child(div().text_size(crate::scale::tpx(12.)).text_color(c(if on || always { "input" } else { "text" })).child(crate::i18n::trs("Plan first, this turn only")))
            .child(div().text_size(crate::scale::tpx(10.)).text_color(c("faint")).child(crate::i18n::trs("Claude proposes a plan and waits for Implement; the thread goes back to its own mode after."))))
        .child(mode_chip("pick-plan-always", crate::i18n::trs("Always"), always).on_click(cx.listener(move |this, _, _, cx| {
            let th = this.selected.clone(); if th.is_empty() { return }
            let target = if always { "default" } else { "plan" };
            let _ = this.tx.try_send(crate::hub::Command::Rpc("thread.modes".into(), super::settings::Secret(serde_json::json!({"thread": th, "interaction": target})), "planmode"));
            cx.stop_propagation();
            cx.notify();
        })))
        .when(on || always, |d| d.child(mode_chip("pick-plan-off", crate::i18n::trs("Off"), false).on_click(cx.listener(move |this, _, _, cx| {
            let th = this.selected.clone(); if th.is_empty() { return }
            let _ = this.tx.try_send(crate::hub::Command::Rpc("thread.modes".into(), super::settings::Secret(serde_json::json!({"thread": th, "interaction": "default"})), "planmode"));
            cx.stop_propagation();
            cx.notify();
        }))))
        .on_click(cx.listener(move |this, _, _, cx| {
            let th = this.selected.clone(); if th.is_empty() { return }
            let _ = this.tx.try_send(crate::hub::Command::Rpc("thread.planonce".into(), super::settings::Secret(serde_json::json!({"thread": th, "on": !on})), "planonce"));
            cx.notify();
        })).into_any_element())
}
/// A hover with the whole text of a row, for what the row had to cut short.
fn tip_of(text: String, light: bool) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static { move |w, cx| { let at = w.mouse_position(); cx.new(|_| super::combo::Tip::new(text.clone(), light, at)).into() } }

impl Backplane {
    /// The model chip or its key: open or shut the menu; opening clears the search and puts the keyboard in it.
    pub(crate) fn picker_toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screens.picker_open { self.picker_close(cx); return; }
        self.picker_show(window, cx);
    }
    /// Ensure the model-picker search box exists and is cleared (without changing focus).
    pub(crate) fn picker_ensure_search(&mut self, cx: &mut Context<Self>) -> Entity<Composer> {
        if self.screens.pick.search.is_none() {
            let input = cx.new(|cx| Composer::one_row(cx, "PickInput"));
            /* i18n-ok: the hint, drawn through trs by the composer */ input.update(cx, |i, _| i.set_placeholder("Search models"));
            cx.observe(&input, |this, input, cx| {
                let q = input.read(cx).content.to_string();
                if q != this.screens.pick.q { this.screens.pick.q = q; this.picker_searched(); }
                cx.notify();
            }).detach();
            self.screens.pick.search = Some(input);
        }
        let s = self.screens.pick.search.clone().unwrap();
        s.update(cx, |i, cx| i.set(String::new(), cx));
        self.screens.pick.q.clear();
        s
    }
    /// Open the menu (screens/combo.rs) with the keyboard in the model search; returns `false` when no picker can mount.
    pub(crate) fn picker_show(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.thread_chrome_active() || self.chip_menu_covered() || !has_picker(&self.data["thread"]) { return false; }
        self.screens.picker_open = true; self.screens.pick.cur = None; self.screens.pick.held.set([0.; 3]);
        let s = self.picker_ensure_search(cx);
        window.focus(&s.focus_handle(cx));
        self.picker_reveal();
        cx.notify();
        true
    }
    /// The menu has the arrow keys only while nothing is open over it.
    pub(crate) fn picker_keys(&self) -> bool { self.screens.picker_open && !self.screens.palette.open && self.screens.lightbox.is_none() && !self.screens.acct.menu && !super::settings::is_open(self) }
    /// Shut the menu: the cursor and the search go, the keyboard goes back to the composer.
    pub(crate) fn picker_close(&mut self, cx: &mut Context<Self>) {
        self.screens.picker_open = false; self.screens.acct.menu = false; self.screens.pick.cur = None; self.want_focus = true; cx.notify();
    }
    /// The speed the cursor is on now (the dial's handlers read it as it is, not as it was drawn).
    fn picker_cur_speed(&self) -> String { self.picker_shown().map(|s| s.cur.speed).unwrap_or_default() }
    pub(crate) fn picker_favs(&self) -> Vec<String> { favorites_of(&self.data["thread"], &self.local.favs, &self.screens.pick.fav_pending) }
    fn picker_shown(&self) -> Option<Shown> { let favs = self.picker_favs(); shown(&self.data["thread"], &self.screens.pick, &favs) }
    pub(crate) fn picker_toggle_fav(&mut self, provider: &str, model: &str, cx: &mut Context<Self>) {
        let Some((b, m)) = norm_fav_pair_opt(provider, model) else { return };
        let key = format!("{b}/{m}");
        let next = !self.picker_favs().iter().any(|f| f == &key);
        self.screens.pick.fav_seq = self.screens.pick.fav_seq.saturating_add(1);
        let seq = self.screens.pick.fav_seq;
        self.screens.pick.fav_pending.insert(key.clone(), PendingFav { want: next, seq, acked: false, acked_pictures: 0 });
        self.screens.pick.fav_inflight.push_back((key, seq));
        let _ = self.tx.try_send(Command::Rpc("models.favorite".into(), super::settings::Secret(serde_json::json!({"provider": b, "model": m, "on": next})), "models-fav"));
        cx.notify();
    }
    pub(crate) fn picker_pick_favorite(&mut self, provider: &str, model: &str, cx: &mut Context<Self>) {
        let Some(s) = self.picker_shown() else { return };
        let b = bare(provider);
        let p = format!("@{b}");
        let all = for_provider(&self.data["thread"]["picker"], &self.data["thread"]["pickerAgents"], &p);
        if !agent_ok(&all, &p) { return }
        let mut c = s.cur.clone();
        c.provider = p;
        c.model = model.to_string();
        c.col = 1;
        self.picker_apply(c.clone(), &all, &s.own);
        self.picker_store(c);
        cx.notify();
    }
    pub(crate) fn picker_fav_replied(&mut self, ok: bool, why: &str, cx: &mut Context<Self>) {
        let entry = self.screens.pick.fav_inflight.pop_front();
        if !ok {
            if let Some((key, seq)) = entry {
                if self.screens.pick.fav_pending.get(&key).is_some_and(|p| p.seq == seq) {
                    self.screens.pick.fav_pending.remove(&key);
                }
            } else {
                self.screens.pick.fav_pending.clear();
            }
            if !why.is_empty() { self.error = why.to_string(); }
        } else if let Some((key, seq)) = entry {
            if self.data["thread"]["picker"]["favorites"].is_array() {
                if let Some(p) = self.screens.pick.fav_pending.get_mut(&key).filter(|p| p.seq == seq) {
                    p.acked = true;
                }
            } else if self.screens.pick.fav_pending.get(&key).is_some_and(|p| p.seq == seq) {
                self.screens.pick.fav_pending.remove(&key);
            }
        }
        cx.notify();
    }
    pub(crate) fn picker_migrate_local_favs(&mut self) {
        if self.screens.pick.fav_migrated || self.local.favs.is_empty() { return }
        let Some(arr) = self.data["thread"]["picker"]["favorites"].as_array() else { return };
        self.screens.pick.fav_migrated = true;
        if !arr.is_empty() { return }
        let Some(keys) = legacy_favs_to_migrate(&self.data["thread"], &self.local.favs, false) else { return };
        let Ok(val) = serde_json::to_string(&keys) else { return };
        self.screens.pick.fav_migrate_keys.clear();
        for k in keys {
            self.screens.pick.fav_seq = self.screens.pick.fav_seq.saturating_add(1);
            let seq = self.screens.pick.fav_seq;
            self.screens.pick.fav_pending.insert(k.clone(), PendingFav { want: true, seq, acked: false, acked_pictures: 0 });
            self.screens.pick.fav_migrate_keys.push((k, seq));
        }
        let _ = self.tx.try_send(Command::Rpc("setting.set".into(), super::settings::Secret(serde_json::json!({"key": "models.favorites", "value": val})), "models-fav-migrate"));
    }
    pub(crate) fn picker_fav_migrate_replied(&mut self, ok: bool, _why: &str, cx: &mut Context<Self>) {
        let keys = std::mem::take(&mut self.screens.pick.fav_migrate_keys);
        if ok {
            self.local.favs.clear();
            self.local.save();
            let has_arr = self.data["thread"]["picker"]["favorites"].is_array();
            for (k, seq) in keys {
                if has_arr {
                    if let Some(p) = self.screens.pick.fav_pending.get_mut(&k).filter(|p| p.seq == seq) {
                        p.acked = true;
                    }
                } else if self.screens.pick.fav_pending.get(&k).is_some_and(|p| p.seq == seq) {
                    self.screens.pick.fav_pending.remove(&k);
                }
            }
        } else {
            for (k, seq) in keys {
                if self.screens.pick.fav_pending.get(&k).is_some_and(|p| p.seq == seq) {
                    self.screens.pick.fav_pending.remove(&k);
                }
            }
        }
        cx.notify();
    }
    fn picker_store(&mut self, c: Cursor) { self.screens.pick.cur = Some((string(&self.data["thread"], "id"), c)); self.picker_reveal(); }
    /// Scroll the cursor's model into view.
    fn picker_reveal(&mut self) {
        let Some(s) = self.picker_shown() else { return };
        if let Some(ix) = child_of(&s.rows, &s.cur) { self.screens.pick.scroll.scroll_to_item(ix); }
        if let Some(ix) = s.rows.iter().find(|x| x.action == "provider").and_then(|x| x.choices.iter().position(|c| c.value == s.cur.provider)) { self.screens.pick.ascroll.scroll_to_item(ix + 1); }
        self.m("pick", serde_json::json!({"col": COLS[s.cur.col], "provider": s.cur.provider, "model": s.cur.model, "effort": s.cur.effort, "speed": s.cur.speed, "child": child_of(&s.rows, &s.cur), "y": -f32::from(self.screens.pick.scroll.offset().y),
            "models": s.rows.iter().find(|x| x.action == "model").map_or(0, |x| x.choices.len()), "hidden": 0}));
    }
    fn picker_searched(&mut self) {
        let Some(s) = self.picker_shown() else { return };
        if !self.screens.pick.q.trim().is_empty() { let c = settle(&s.cur, &s.rows, &s.own); self.picker_store(c); }
    }
    /// A key moved the cursor: here, with no request. The list scrolls while it paints, so the scroll bar is drawn again from the next frame (once).
    pub(crate) fn picker_key(&mut self, k: Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.picker_shown() else { return };
        self.picker_store(key(k, &s.cur, &s.rows, &s.own));
        cx.on_next_frame(window, |_, _, cx| cx.notify());
        cx.notify();
    }
    /// Left and Right: the search's caret while it holds text, else the effort.
    pub(crate) fn picker_side(&mut self, k: Key, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.screens.pick.search.clone().filter(|s| !self.screens.pick.q.is_empty() && s.focus_handle(cx).is_focused(window));
        match search { Some(s) => s.update(cx, |i, cx| i.caret(if k == Key::Left { -1 } else { 1 }, cx)), None => self.picker_key(k, window, cx) }
    }
    /// Enter: the cursor applies and the menu shuts; with no model on show it asks for nothing.
    pub(crate) fn picker_enter(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.picker_shown() { if s.rows.iter().any(|x| x.action == "model" && !x.choices.is_empty()) { self.picker_apply(s.cur, &s.all, &s.own); } }
        self.picker_close(cx);
    }
    /// One column on its own (the one-column menu): the cursor keeps its agent, model and effort and the keys go to `col`.
    fn picker_go(&mut self, col: usize, cx: &mut Context<Self>) {
        if let Some(s) = self.picker_shown() { let mut c = s.cur.clone(); c.col = col.min(ncols(&s.rows, &s.cur.model) - 1); self.picker_store(c); }
        cx.notify();
    }
    /// A row pressed (0 agent, 1 model, 2 effort, 3 the speed dial): the cursor moves there and applies at once; the menu stays open (0.14's Mpk.click).
    fn picker_press(&mut self, col: usize, value: &str, cx: &mut Context<Self>) {
        if let Some(s) = self.picker_shown() {
            let mut c = s.cur.clone(); c.set(col, value, &s.own); c.col = col;
            let all = for_provider(&self.data["thread"]["picker"], &self.data["thread"]["pickerAgents"], &c.provider);
            self.picker_apply(c.clone(), &all, &s.own);
            self.picker_store(c);
        }
        cx.notify();
    }
    /// Apply a cursor: an agent that cannot be used here is only shown (its column says why), never switched to.
    fn picker_apply(&self, mut c: Cursor, all: &[Section], own: &Cursor) {
        if !agent_ok(all, &c.provider) { return }
        c.model = model_applied(&c, all);
        let model_ok = all
            .iter()
            .find(|s| s.action == "model")
            .and_then(|s| s.choices.iter().find(|ch| ch.value == c.model))
            .map_or(true, |ch| ch.ok);
        if !model_ok { return }
        c.effort = effort_applied(&c, all);
        c.speed = speed_applied(&c, all);
        for cmd in plan(&c, own) { let _ = self.tx.try_send(cmd); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn fixture() -> (Value, Value) {
        let picker = serde_json::json!({"provider": "claude", "chip": "claude / opus / high",
            "providers": [{"label": "claude", "value": "@claude", "on": true, "note": "Claude Code", "ok": true}, {"label": "codex", "value": "@codex", "note": "Codex CLI", "ok": true}, {"label": "grok", "value": "@grok", "ok": false, "note": "not installed on this machine"}],
            "models": [{"label": "default", "value": "", "note": "Claude Code's own default"}, {"label": "opus", "value": "opus", "on": true, "note": "Opus 5.5 · claude-opus-5-5"}, {"label": "haiku", "value": "haiku", "efforts": []}, {"label": "sonnet", "value": "sonnet"}],
            "efforts": [{"label": "auto", "value": ""}, {"label": "low", "value": "low"}, {"label": "high", "value": "high", "on": true}]});
        let agents = serde_json::json!({"codex": {"ok": true, "models": [{"label": "default", "value": ""}, {"label": "gpt", "value": "gpt", "note": "GPT · fast", "efforts": ["", "low", "medium"]}], "efforts": [{"label": "auto", "value": ""}, {"label": "low", "value": "low"}, {"label": "xhigh", "value": "xhigh"}]},
            "grok": {"ok": false, "why": "not installed on this machine", "models": [], "efforts": []}});
        (picker, agents)
    }
    fn acts(v: Vec<Command>) -> Vec<(String, String)> { v.into_iter().map(|c| match c { Command::Action(a, v) => (a, v), c => panic!("{c:?}") }).collect() }
    fn pair(a: &str, v: &str) -> (String, String) { (a.to_string(), v.to_string()) }
    #[test] fn enter_asks_for_what_changed_and_another_agent_is_one_switch() {
        let (p, _) = fixture(); let own = Cursor::own(&parse(&p));
        assert!(plan(&own, &own).is_empty());
        let mut c = own.clone(); c.model = "sonnet".into(); assert_eq!(acts(plan(&c, &own)), [pair("model", "sonnet")]);
        c.effort = "".into(); assert_eq!(acts(plan(&c, &own)), [pair("model", "sonnet"), pair("effort", "")]);
        let d = Cursor { col: 0, provider: "@codex".into(), model: "gpt".into(), effort: "high".into(), speed: String::new() }; assert_eq!(acts(plan(&d, &own)), [pair("provider", "codex\u{1f}gpt")]);
        let d = Cursor { effort: "low".into(), ..d }; assert_eq!(acts(plan(&d, &own)), [pair("provider", "codex\u{1f}gpt\u{1f}low")]);
    }
    #[test] fn a_cursor_moved_on_another_thread_is_not_this_ones() {
        let (p, a) = fixture(); let t = serde_json::json!({"id": "h|t2", "picker": p, "pickerAgents": a});
        let far = Cursor { col: 0, provider: "@codex".into(), model: "gpt".into(), effort: "low".into(), speed: String::new() };
        let pick = Pick { cur: Some(("h|t1".into(), far.clone())), ..Default::default() };
        let s = shown(&t, &pick, &[]).unwrap(); assert_eq!(s.cur, s.own);
        let pick = Pick { cur: Some(("h|t2".into(), far.clone())), ..Default::default() };
        let s = shown(&t, &pick, &[]).unwrap(); assert_eq!(s.cur, far); assert_eq!(s.rows[1].choices.len(), 2, "its agent's rows");
    }
    #[test] fn switching_provider_or_applying_cursor_never_sends_stale_model_across_providers() {
        let (p, a) = fixture(); let s = parse(&p); let own = Cursor::own(&s);
        let mut c = own.clone();
        c.set(0, "@codex", &own);
        assert_eq!(c.provider, "@codex");
        assert_eq!(c.model, "", "switching provider clears previous provider's model");
        assert_eq!(acts(plan(&c, &own)), [pair("provider", "codex\u{1f}")]);

        let codex_rows = for_provider(&p, &a, "@codex");
        let stale = Cursor { col: 0, provider: "@codex".into(), model: "opus".into(), effort: "high".into(), speed: String::new() };
        assert_eq!(model_applied(&stale, &codex_rows), "", "stale claude model is cleared for codex");
        let valid = Cursor { model: "gpt".into(), ..stale };
        assert_eq!(model_applied(&valid, &codex_rows), "gpt");
    }
    #[test] fn favorites_merge_reconcile_resolve_across_providers_and_filter() {
        assert_eq!(norm_fav_key("@Claude", "opus"), "claude/opus");
        assert_eq!(norm_fav_str(" @Codex/gpt "), "codex/gpt");
        assert_eq!(norm_fav_pair_opt("@Claude", "opus"), Some(("claude".into(), "opus".into())));
        assert_eq!(norm_fav_pair_opt("cl aude", "opus"), None);
        assert_eq!(norm_fav_pair_opt("claude", "opus\n"), None);

        let (mut p, a) = fixture();
        p["favorites"] = serde_json::json!(["claude/sonnet", "codex/gpt"]);
        let thread = serde_json::json!({"id":"t1","picker":p,"pickerAgents":a});
        let mut pending = std::collections::BTreeMap::new();
        pending.insert("claude/opus".into(), PendingFav { want: true, seq: 1, acked: false, acked_pictures: 0 });
        pending.insert("claude/sonnet".into(), PendingFav { want: false, seq: 2, acked: false, acked_pictures: 0 });
        let eff = favorites_of(&thread, &["claude/haiku".into()], &pending);
        assert_eq!(eff, vec!["codex/gpt", "claude/opus"]);

        // Reconcile drops pending entries once the hub picture reflects them
        let mut thread_after = thread.clone();
        thread_after["picker"]["favorites"] = serde_json::json!(["codex/gpt", "claude/opus"]);
        reconcile_fav_pending(&thread_after, &mut pending);
        assert!(pending.is_empty(), "{pending:?}");

        // Acked pending entry drops after 2 mismatched pictures (e.g. remote device overwrote) or when favorites array is absent
        pending.insert("claude/opus".into(), PendingFav { want: true, seq: 3, acked: true, acked_pictures: 0 });
        reconcile_fav_pending(&thread, &mut pending);
        assert_eq!(pending.get("claude/opus").map(|x| x.acked_pictures), Some(1));
        reconcile_fav_pending(&thread, &mut pending);
        assert!(pending.is_empty(), "{pending:?}");

        // Fallback to local favs when hub picture lacks favorites, and drop acked pending without favorites array
        let no_hub = serde_json::json!({"id":"t1","picker":{"provider":"claude","providers":[]},"pickerAgents":{}});
        pending.insert("claude/haiku".into(), PendingFav { want: true, seq: 4, acked: true, acked_pictures: 0 });
        pending.insert("claude/opus".into(), PendingFav { want: true, seq: 5, acked: false, acked_pictures: 0 });
        reconcile_fav_pending(&no_hub, &mut pending);
        assert!(!pending.contains_key("claude/haiku") && pending.contains_key("claude/opus"));
        pending.clear();
        assert_eq!(favorites_of(&no_hub, &["@Claude/opus".into()], &pending), vec!["claude/opus"]);

        // Legacy local.favs migration runs only when hub favorites array is present and empty
        let mut empty_hub = thread.clone();
        empty_hub["picker"]["favorites"] = serde_json::json!([]);
        assert_eq!(legacy_favs_to_migrate(&empty_hub, &["@Claude/opus".into(), "bad key/x".into(), "claude/opus".into()], false), Some(vec!["claude/opus".into()]));
        assert_eq!(legacy_favs_to_migrate(&thread, &["claude/opus".into()], false), None);
        assert_eq!(legacy_favs_to_migrate(&empty_hub, &["claude/opus".into()], true), None);

        // Resolve favorite items across providers, marking active, missing-from-catalog, and unavailable agents, and filtering by search
        let items = favorite_items(&thread, &["claude/opus".into(), "claude/retired".into(), "codex/gpt".into(), "grok/grok-4".into()], "");
        assert_eq!(items.len(), 4);
        assert!(items[0].on && items[0].ok && items[0].note == "Opus 5.5 · claude-opus-5-5");
        assert!(!items[1].ok && items[1].why == "not available on this machine");
        assert!(!items[2].on && items[2].ok && items[2].note == "GPT · fast");
        assert!(!items[3].ok && items[3].why == "not installed on this machine");
        let filtered = favorite_items(&thread, &["claude/opus".into(), "codex/gpt".into()], "fast");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].key, "codex/gpt");
    }
    #[test] fn effort_levels_exclude_enterprise_capped_choices() {
        let p = serde_json::json!({
            "providers": [{"label": "claude", "value": "@claude", "on": true, "ok": true}],
            "models": [{"label": "opus", "value": "opus", "on": true, "ok": true, "efforts": ["", "low", "medium", "high", "max"]}],
            "efforts": [
                {"label": "auto", "value": "", "on": false, "ok": true},
                {"label": "low", "value": "low", "on": false, "ok": true},
                {"label": "medium", "value": "medium", "on": true, "ok": true},
                {"label": "high", "value": "high", "on": false, "ok": false, "note": "Capped at medium"},
                {"label": "max", "value": "max", "on": false, "ok": false, "note": "Capped at medium"}
            ]
        });
        let rows = parse(&p);
        let lv = levels(&rows, "opus");
        assert_eq!(lv, vec!["", "low", "medium"]);
        let ss = steps_for(&rows, "opus");
        assert!(ss.iter().find(|s| s.level == "medium").unwrap().on);
        let high = ss.iter().find(|s| s.level == "high").unwrap();
        let max = ss.iter().find(|s| s.level == "max").unwrap();
        assert!(!high.on && high.note == "Capped at medium");
        assert!(!max.on && max.note == "Capped at medium");
    }
    #[test] fn permissions_choices_and_rpc_match_hub_contract() {
        let th = serde_json::json!({
            "id": "t-omp",
            "permissions": {
                "current": "Permissions: Approval required",
                "choices": [
                    {"label": "Approval required", "value": "approval-required", "on": true},
                    {"label": "Accept edits", "value": "auto-accept-edits", "on": false},
                    {"label": "Auto", "value": "auto", "on": false},
                    {"label": "Full access", "value": "full-access", "on": false}
                ]
            }
        });
        let items = permission_choices(&th);
        assert_eq!(items.len(), 4);
        assert!(items[0].on && items[0].value == "approval-required");
        assert!(!items[3].on && items[3].value == "full-access");
        assert!(permission_choices(&serde_json::json!({"id": "t-none"})).is_empty());
        assert_eq!(
            permission_mode_rpc("t-omp", "auto"),
            Some(("thread.modes", serde_json::json!({"thread": "t-omp", "runtime": "auto"})))
        );
        assert_eq!(permission_mode_rpc("", "auto"), None);
        assert_eq!(permission_mode_rpc("t-omp", ""), None);
    }
    #[test] fn search_matches_versioned_claude_labels_and_dot_hyphen_variants() {
        let p = serde_json::json!({
            "providers": [{"label": "claude", "value": "@claude", "on": true, "ok": true}],
            "models": [
                {"label": "default", "value": "", "note": "Default (recommended) · claude-opus-5-6"},
                {"label": "opus", "value": "opus", "on": true, "note": "Opus 5.6 · claude-opus-5-6"},
                {"label": "sonnet", "value": "sonnet", "note": "Sonnet 5 · claude-sonnet-5"},
                {"label": "haiku", "value": "haiku", "note": "Haiku 4.5 · claude-haiku-4-5-20251001"},
                {"label": "claude-opus-5-5", "value": "claude-opus-5-5", "note": "From gateway"},
            ],
            "efforts": [{"label": "auto", "value": ""}]
        });
        let secs = parse(&p);
        let hits = |q: &str| arrange(&secs, "@claude", q, &[]).into_iter().find(|s| s.action == "model").unwrap().choices.into_iter().map(|c| c.value).collect::<Vec<_>>();
        assert_eq!(hits("opus 5.6"), vec!["", "opus"]);
        assert_eq!(hits("opus 5-6"), vec!["", "opus"]);
        assert_eq!(hits("opus 5.5"), vec!["claude-opus-5-5"]);
        assert_eq!(hits("haiku 4.5"), vec!["haiku"]);
        assert_eq!(hits("haiku 4-5"), vec!["haiku"]);
        assert!(hits("opus 5.9").is_empty());
        assert!(hits("haiku 5.2").is_empty(), "5.2 must not match claude-haiku-4-5-20251001");
        assert!(hits("haiku 5-2").is_empty(), "5-2 must not match claude-haiku-4-5-20251001");
        assert!(matches_model_query("gpt 6-1", "gpt-6.1-sol"));
        assert!(!matches_model_query("opus 5.6", "Opus 5.5 · claude-opus-5-5"));
        assert!(!matches_model_query("opus 5.6", "Opus 15.6 · claude-opus-15-6"));
        assert!(!matches_model_query("opus 5.6", "Opus 5.60 · claude-opus-5-60"));
        assert!(!matches_model_query("gpt 8.07", "gpt-5-2025-08-07"));
    }
}
