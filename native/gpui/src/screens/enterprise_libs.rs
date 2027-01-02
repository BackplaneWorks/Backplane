//! The organization's shared parts: the Libraries tab of Settings → Enterprise (team.rs draws the frame and the state over it), and their 3D models in
//! the Mechanical tab's file picker. The hub keeps the library and KiCad's tables (`libraries.*`, docs/enterprise-app.md); this only shows it.
use super::composer::Composer;
use super::team::{ask as ask_tab, bar, empty, line, list, small, Tab};
use super::{accounts::button, kit};
use crate::{hub::Command, i18n::{t, tf, trs}, scale::tpx, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

/// The ids of the picker's own questions (`Event::Answer`).
const TAG: u64 = 0x6c62 << 48;
/// How many models the picker offers under the project's own files.
const IN_PICKER: usize = 8;

#[derive(Default)]
pub struct Libs {
    pub search: Option<Entity<Composer>>,
    /// What the list was last asked for.
    asked: String,
}

/// The Mechanical picker's part of it (held by the page, `PlotView::library`).
#[derive(Default)]
pub struct Picker {
    /// The parts with a 3D model.
    models: Vec<Value>,
    next: u64,
    /// A model on its way into the project: its question's id and the thread it was asked for.
    taking: Option<(u64, String)>,
    /// Why the last one did not arrive.
    note: String,
}

impl Libs {
    /// What the tab asks the hub: the list, with what is in the search box.
    pub fn question(&self) -> Value { json!({"op": "libraries.get", "q": self.asked}) }
}

pub fn open(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if this.screens.acct.team.libs.search.is_some() { return }
    let field = cx.new(|cx| Composer::one_row(cx, "AskInput"));
    field.update(cx, |f, _| f.set_placeholder(&t("team.libs.search")));
    cx.observe(&field, |this, field, cx| {
        let q = field.read(cx).content.trim().to_string();
        let libs = &mut this.screens.acct.team.libs;
        // the box also says so when only its caret moved
        if libs.asked == q { return }
        libs.asked = q;
        let ask = libs.question();
        ask_tab(this, Tab::Libraries, ask);
        cx.notify();
    }).detach();
    this.screens.acct.team.libs.search = Some(field);
}

/// The same question again, with what is in the search box.
fn again(this: &mut Backplane, op: &'static str) {
    let q = this.screens.acct.team.libs.asked.clone();
    ask_tab(this, Tab::Libraries, json!({"op": op, "q": q}));
}

/// Where the library stands in KiCad, in words, and whether pressing can put it there.
fn in_kicad(d: &Value) -> (String, &'static str, bool) {
    let nick = string(d, "nick");
    match d["in_kicad"].as_str().unwrap_or("") {
        "yes" => (tf("team.libs.kicad.yes", &[("name", (&nick).into())]), "dim", false),
        "removed" => (t("team.libs.kicad.removed"), "warn", true),
        "name_taken" => (tf("team.libs.kicad.taken", &[("name", (&nick).into())]), "warn", false),
        _ => (t("team.libs.kicad.none"), "dim", false),
    }
}

fn part_line(light: bool, i: usize, p: &Value, last: bool) -> AnyElement {
    let title = [string(p, "part_number"), string(p, "mpn")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    let problem = string(p, "problem");
    let about = [string(p, "description"), string(p, "manufacturer"), string(p, "package")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    line(light, format!("team-part-{i}"), title, if problem.is_empty() { about } else { trs(&problem) }, vec![
        (string(p, "value"), "text"),
        (if p["has_model"] == true { "3D".into() } else { String::new() }, "dim"), // i18n-ok: the same in every language
        (if problem.is_empty() { String::new() } else { t("team.libs.incomplete") }, "warn"),
    ], last)
}

pub fn page(cx: &mut Context<Backplane>, light: bool, libs: &Libs, d: &Value, waits: bool) -> Vec<AnyElement> {
    let n = |k: &str| d[k].as_u64().unwrap_or(0);
    let parts = d["parts"].as_array().cloned().unwrap_or_default();
    let mut out = vec![];
    let sync = button(cx, light, "team-libs-sync".into(), &t(if waits { "team.libs.syncing" } else { "team.libs.sync" }), false, waits, |this, _| again(this, "libraries.sync"));
    out.push(div().pb_2().flex().flex_wrap().items_center().gap_2()
        .when_some(libs.search.clone(), |r, f| r.child(kit::well(light, div().flex_1().min_w(px(200.)).px_2().py(px(5.))).child(f)))
        .child(sync).into_any_element());
    let (say, tok, can) = in_kicad(d);
    out.push(div().pb_2().flex().flex_wrap().items_center().gap_3().child(small(light, tok, say).flex_1().min_w(px(200.)))
        .when(can, |r| r.child(button(cx, light, "team-libs-add".into(), &t("team.libs.kicad.add"), true, waits, |this, _| again(this, "libraries.add_to_kicad")))).into_any_element());
    if n("total") == 0 { out.push(list(light, vec![empty(light, t("team.libs.none"))])); return out }
    if parts.is_empty() { out.push(list(light, vec![empty(light, t("team.libs.nomatch"))])); return out }
    let count = parts.len();
    out.push(list(light, parts.iter().enumerate().map(|(i, p)| part_line(light, i, p, i + 1 == count)).collect()));
    let mut foot = vec![];
    if n("found") > count as u64 { foot.push(tf("team.libs.shown", &[("n", (count as u64).into()), ("total", n("found").into())])); }
    if n("problems") > 0 { foot.push(tf("team.libs.problems", &[("n", n("problems").into())])); }
    if d["partial"] == true { foot.push(t("team.libs.partial")); }
    out.extend(bar(foot.into_iter().map(|s| Some(small(light, "dim", s).into_any_element())).collect()));
    out
}

// ---- the Mechanical tab's picker ----

fn ask(this: &mut Backplane, params: Value) -> Option<u64> {
    let lib = &mut this.screens.plots[0].library;
    lib.next += 1;
    let id = TAG + lib.next;
    this.tx.try_send(Command::Ask("enterprise".into(), params, id)).ok().map(|_| id)
}

/// The thread on show, as its own hub names it.
fn thread_of(this: &Backplane) -> String { let id = string(&this.data["thread"], "id"); id.rsplit('|').next().unwrap_or("").to_string() }

/// The picker opened: its models are asked for, so a new one is there without a visit to Settings. Signed out nothing is asked.
pub fn picker_opened(this: &mut Backplane) {
    this.screens.plots[0].library.note.clear();
    if super::enterprise::is_connected(&this.screens.acct.enterprise.view) { ask(this, json!({"op": "libraries.get", "models": true, "limit": 1000})); }
    else { this.screens.plots[0].library.models.clear(); }
}

pub fn answered(this: &mut Backplane, id: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    if id >> 48 != TAG >> 48 { return false }
    let r = &reply["result"];
    let here = thread_of(this);
    let lib = &mut this.screens.plots[0].library;
    if lib.taking.as_ref().is_some_and(|(i, _)| *i == id) {
        let (_, thread) = lib.taking.take().unwrap_or_default();
        match r["data"]["file"].as_str() {
            // only where it was asked: the person may be in another project by now
            Some(f) if thread == here => super::viewer::pick_part(this, f.to_string(), cx),
            Some(_) => {}
            None => lib.note = refusal(reply),
        }
    } else if r["op"].is_null() || r["op"] == "libraries.get" {
        lib.models = r["data"]["parts"].as_array().cloned().unwrap_or_default();
    }
    cx.notify();
    true
}
fn refusal(reply: &Value) -> String {
    let m = reply["result"]["message"].as_str().filter(|m| !m.is_empty()).or_else(|| reply["error"].as_str().filter(|m| !m.is_empty()));
    trs(m.unwrap_or("The hub did not answer. Try again.")) // i18n-ok: drawn through trs
}

/// The models a search finds, best first. Every word must be in the part somewhere.
fn matching<'a>(models: &'a [Value], query: &str) -> Vec<&'a Value> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    models.iter().filter(|p| {
        let all = ["part_number", "mpn", "manufacturer", "category", "value", "package", "description"].map(|k| string(p, k).to_lowercase()).join(" ");
        words.iter().all(|w| all.contains(w.as_str()))
    }).collect()
}

/// The library's models under the project's files in the Mechanical picker. A press copies the model into the project and shows it.
pub fn picker_rows(cx: &mut Context<Backplane>, light: bool, lib: &Picker, query: &str) -> Option<AnyElement> {
    let found = matching(&lib.models, query);
    if found.is_empty() && lib.note.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let total = found.len();
    let mut col = div().id("mech-library").flex().flex_col().border_t_1().border_color(c("line"))
        .child(div().px_2().pt(px(8.)).pb(px(3.)).flex().gap_1().text_size(tpx(10.)).text_color(c("dim")).font(crate::art::mono_font()).child(t("team.libs.picker").to_uppercase()).child(div().text_color(c("faint")).child(total.to_string())));
    for p in found.into_iter().take(IN_PICKER) {
        let id = string(p, "id");
        let sub = [string(p, "mpn"), string(p, "description")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        col = col.child(div().id(SharedString::from(format!("mech-library-{id}"))).flex().items_center().gap_2().px_2().py(px(4.)).cursor_pointer().hover(|s| s.bg(c("raise")))
            .child(crate::art::icon("box", 14., c("dim")))
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(kit::one_line(string(p, "part_number")).text_size(tpx(12.)))
                .when(!sub.is_empty(), |d| d.child(kit::one_line(sub).text_size(tpx(10.5)).text_color(c("faint")))))
            .child(crate::art::icon("plus", 14., c("accent")))
            .tooltip(crate::keys::tip(&t("team.libs.picker.use"), "", light))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.screens.plots[0].library.taking.is_some() { return }
                let thread = thread_of(this);
                let asked = ask(this, json!({"op": "libraries.use_model", "id": id, "thread": thread}));
                let lib = &mut this.screens.plots[0].library;
                match asked { Some(i) => lib.taking = Some((i, thread)), None => lib.note = t("enterprise.err.hub.unreachable") }
                cx.notify();
            })));
    }
    if total > IN_PICKER { col = col.child(div().px_2().py_1().text_size(tpx(11.)).text_color(c("faint")).child(tf("gpui.mech.more", &[("n", ((total - IN_PICKER) as u64).into())]))); }
    if !lib.note.is_empty() { col = col.child(div().px_2().py_1().text_size(tpx(11.)).text_color(c("bad")).child(lib.note.clone())); }
    Some(col.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui exports its own `test`

    #[test]
    fn a_model_is_found_by_any_of_its_words() {
        let m = vec![json!({"id": "1", "part_number": "ACME-R-1", "mpn": "RC0402", "manufacturer": "Yageo"}), json!({"id": "2", "part_number": "ACME-U-1", "mpn": "RP2350A"})];
        let ids = |q: &str| matching(&m, q).iter().map(|p| string(p, "id")).collect::<Vec<_>>();
        assert_eq!(ids(""), ["1", "2"]);
        assert_eq!(ids("yageo acme"), ["1"]);
        assert!(ids("yageo rp2350").is_empty());
    }

    #[test]
    fn each_place_in_kicad_has_words_and_one_can_be_mended_here() {
        for (s, can) in [("yes", false), ("removed", true), ("name_taken", false), ("no_kicad", false)] {
            let (say, _, press) = in_kicad(&json!({"in_kicad": s, "nick": "acme-parts"}));
            assert!(!say.is_empty() && !say.starts_with("team."), "{s}: {say}");
            assert_eq!(press, can, "{s}");
        }
    }

    #[test]
    fn a_refusal_is_the_servers_words() {
        assert_eq!(refusal(&json!({"ok": true, "result": {"state": "error", "message": "This part has no 3D model."}})), "This part has no 3D model.");
        assert!(!refusal(&json!({"ok": false})).is_empty());
    }
}
