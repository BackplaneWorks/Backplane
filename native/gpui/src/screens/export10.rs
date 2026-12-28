//! "Export project for KiCad 10…": the dialog over the app. It asks the hub for the report (kicad.export10), shows what KiCad 10 cannot hold,
//! and writes the copy once the person accepts that report. The hub decides where the copy goes and what the report says; it exports
//! nothing for a report other than the one accepted here.
use crate::{hub::Command, i18n::{t, tf, trs}, theme, ui::with_rect, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

/// Lines of one group the dialog draws; the rest is counted.
const MAX_LINES: usize = 200;

/// The hub's group of what is in the copy and drawn differently.
const UNDRAWN: &str = "Drawn differently by KiCad 10"; // i18n-ok: compared with the hub's label, which is drawn through trs()
/// The sentence over the report.
fn verdict(blocked: bool, changes: bool, groups: &[(String, Vec<String>)]) -> &'static str {
    if blocked { "export10.blocked" } else if changes { "export10.review" } else if groups.iter().any(|g| g.0 == UNDRAWN) { "export10.redrawn" } else { "export10.nothing" }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Closed,
    Checking,
    /// The report as the hub sent it, to be sent back as what was accepted, its groups, and the files with edits that will not be in the copy.
    Ask { report: Value, changes: bool, groups: Vec<(String, Vec<String>)>, unsaved: Vec<String>, /** the copy cannot be made: the report is only read */ blocked: bool },
    Writing,
    Done { path: String, open_error: String },
    Failed(String),
}

#[derive(Default)]
pub struct Export10 { thread: String, project: String, step: Step, /** the number of the request whose answer is awaited */ asked: u64 }

static ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The next step after an answer of the hub's to `step`.
fn after(step: &Step, x: &Value) -> Step {
    let r = &x["result"];
    let said = |k: &str| r[k].as_str().unwrap_or("").to_string();
    match r["export10"].as_str() {
        Some(state @ ("confirm" | "blocked")) => Step::Ask { blocked: state == "blocked", report: r["report"].clone(), changes: r["changes"] == true, groups: r["groups"].as_array().into_iter().flatten().map(|g| (
            g["label"].as_str().unwrap_or("").to_string(),
            g["lines"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_string)).collect())).collect(),
            unsaved: r["unsaved"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect() },
        Some("done") if matches!(step, Step::Writing) => Step::Done { path: said("path"), open_error: said("openError") },
        _ => { let why = said("text"); Step::Failed(if why.is_empty() { super::settings::reply_error(x) } else { why }) }
    }
}

pub fn visible(this: &Backplane) -> bool { this.screens.export10.step != Step::Closed }

fn ask(this: &mut Backplane, extra: Value) {
    let e = &mut this.screens.export10;
    e.asked = ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let mut p = json!({"thread": e.thread, "project": e.project, "ask": e.asked});
    if let (Some(p), Some(x)) = (p.as_object_mut(), extra.as_object()) { p.extend(x.clone()); }
    let _ = this.tx.try_send(Command::Rpc("kicad.export10".into(), super::settings::Secret(p), "export10"));
}

/// The menu's row: the design on show, by the project its checks run on.
pub fn open(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let thread = &this.data["thread"];
    let project = thread["viewer"]["designPanels"]["checks"]["project"].as_str().filter(|p| p.ends_with(".kicad_pro")).unwrap_or("").to_string();
    this.screens.export10 = Export10 { thread: super::attach::raw_id(thread["id"].as_str().unwrap_or("")).to_string(), project, step: Step::Checking, asked: 0 };
    ask(this, json!({}));
    cx.notify();
}

fn accept(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let Step::Ask { report, unsaved, blocked: false, .. } = &this.screens.export10.step else { return };
    let (seen, unsaved) = (report.to_string(), unsaved.clone());
    this.screens.export10.step = Step::Writing;
    ask(this, json!({"anyway": true, "report": seen, "unsaved": unsaved}));
    cx.notify();
}

fn close(this: &mut Backplane, cx: &mut Context<Backplane>) { this.screens.export10 = Export10::default(); cx.notify(); }

/// Whether the answer `x` is the awaited one, not a late one to a dialog that was closed since.
fn awaited(e: &Export10, x: &Value) -> bool { matches!(e.step, Step::Checking | Step::Writing) && x["ask"].as_u64().is_none_or(|n| n == e.asked) }

/// The hub's answer. The project it names is the one that is shown and exported.
pub fn got(this: &mut Backplane, x: &Value, cx: &mut Context<Backplane>) {
    let e = &mut this.screens.export10;
    if !awaited(e, x) { return }
    if let Some(p) = x["result"]["project"].as_str().filter(|p| !p.is_empty()) { e.project = p.to_string(); }
    e.step = after(&e.step, x);
    eprintln!("GPUI_LOG {}", json!({"export10": x["result"]["export10"], "path": x["result"]["path"]}));
    cx.notify();
}

/// Enter accepts the report on show, or closes a finished dialog; Escape closes.
pub fn on_key(this: &mut Backplane, key: &str, cx: &mut Context<Backplane>) {
    match (key, &this.screens.export10.step) {
        ("enter", Step::Ask { blocked: false, .. }) => accept(this, cx),
        ("enter", Step::Ask { .. } | Step::Done { .. } | Step::Failed(_)) | ("escape", _) => close(this, cx),
        _ => {}
    }
}

fn button(cx: &mut Context<Backplane>, light: bool, id: &'static str, label: String, primary: bool, on: fn(&mut Backplane, &mut Context<Backplane>)) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let d = with_rect(crate::ui::flex_label().id(id), || format!("ui:{id}")).px_4().py(px(6.)).text_size(crate::scale::tpx(12.)).border_1().cursor_pointer().hover(|s| s.opacity(0.9));
    let d = if primary { d.bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")).font_weight(FontWeight::SEMIBOLD) } else { d.bg(c("panel")).border_color(c("line")).text_color(c("text")) };
    d.child(label).on_click(cx.listener(move |this, _, _, cx| on(this, cx))).into_any_element()
}

pub fn view(cx: &mut Context<Backplane>, light: bool, state: &Export10, focus: &FocusHandle) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let say = |words: String, color: &str| div().px_4().py_3().text_size(crate::scale::tpx(13.)).text_color(c(color)).child(words);
    let mut body = div().id("export10-body").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();
    let mut foot = div().min_h(crate::scale::tpx(52.)).flex_shrink_0().px_4().flex().items_center().justify_end().gap_2().border_t_1().border_color(c("line"));
    // A folder can hold several designs: which one this is, by its file.
    if !state.project.is_empty() { body = body.child(with_rect(div().id("export10-project"), || "ui:export10-project".into()).px_4().pt_3().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(state.project.clone())); }
    // over the buttons, where a long list does not scroll it away
    let mut note = None;
    match &state.step {
        Step::Closed => return None,
        Step::Checking => {
            body = body.child(say(t("export10.checking"), "dim"));
            foot = foot.child(button(cx, light, "export10-cancel", t("common.cancel"), false, close));
        }
        Step::Ask { groups, changes, unsaved, blocked, .. } => {
            if !unsaved.is_empty() { body = body.child(say(tf("export10.unsaved", &[("files", unsaved.join(", ").into())]), "bad")); }
            body = body.child(say(t(verdict(*blocked, *changes, groups)), "text"));
            for (label, lines) in groups {
                body = body.child(div().px_4().pt_2().font_weight(FontWeight::SEMIBOLD).text_size(crate::scale::tpx(12.)).text_color(c("text")).child(trs(label)));
                let ours = label == UNDRAWN; // the hub's own words, not kicad-cli's
                for l in lines.iter().take(MAX_LINES) { body = body.child(div().px_4().py(px(2.)).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(if ours { trs(l) } else { l.clone() })); }
                if lines.len() > MAX_LINES { body = body.child(div().px_4().py(px(2.)).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(tf("export10.more", &[("n", (lines.len() - MAX_LINES).into())]))); }
            }
            if !*blocked { note = Some(with_rect(div().id("export10-checks"), || "ui:export10-checks".into()).flex_shrink_0().px_4().py_2().border_t_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(t("export10.checks"))); }
            foot = if *blocked { foot.child(button(cx, light, "export10-close", t("common.close"), true, close)) }
                else { foot.child(button(cx, light, "export10-cancel", t("common.cancel"), false, close)).child(button(cx, light, "export10-accept", t("mech.kind.export"), true, accept)) };
        }
        Step::Writing => {
            body = body.child(say(t("export10.writing"), "dim"));
            foot = foot.child(button(cx, light, "export10-close", t("common.close"), false, close));
        }
        Step::Done { path, open_error } => {
            body = body.child(say(tf("export10.done", &[("path", path.clone().into())]), "text"));
            if !open_error.is_empty() { body = body.child(say(tf("export10.not.opened", &[("why", open_error.clone().into())]), "dim")); }
            foot = foot.child(button(cx, light, "export10-close", t("common.close"), true, close));
        }
        Step::Failed(why) => {
            body = body.child(say(trs(why), "bad"));
            foot = foot.child(button(cx, light, "export10-close", t("common.close"), true, close));
        }
    }
    let head = div().min_h(crate::scale::tpx(44.)).flex_shrink_0().px_4().flex().items_center().border_b_1().border_color(c("line"))
        .font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(14.)).child(t("export10.title"));
    let dialog = with_rect(div().id("export10-dialog"), || "ui:export10-dialog".into()).occlude().flex().flex_col().w(px(560.)).max_w_full().max_h(px(640.))
        .border_1().border_color(c("line")).bg(c("bg")).overflow_hidden().child(head).child(body).children(note).child(foot);
    Some(div().id("export10").absolute().inset_0().occlude().track_focus(focus).bg(gpui::hsla(0., 0., 0., 0.55)).flex().items_center().justify_center().p_4().child(dialog).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui::* also exports a `test` macro
    #[test] fn a_late_answer_to_a_closed_dialog_is_not_taken() {
        let e = Export10 { step: Step::Checking, asked: 3, ..Default::default() };
        assert!(!awaited(&e, &json!({"ask": 2, "ok": true, "result": {"export10": "done"}})));
        assert!(awaited(&e, &json!({"ask": 3, "ok": true, "result": {"export10": "confirm"}})));
        assert!(!awaited(&Export10 { asked: 3, ..Default::default() }, &json!({"ask": 3})), "closed");
        let Step::Ask { unsaved, .. } = after(&e.step, &json!({"ask": 3, "result": {"export10": "confirm", "unsaved": ["b.kicad_pcb"]}})) else { panic!() };
        assert_eq!(unsaved, ["b.kicad_pcb"]);
    }
    #[test] fn a_project_that_only_looks_different_is_not_called_unchanged() {
        let g = |l: &str| vec![(l.to_string(), vec!["x".to_string()])];
        assert_eq!(verdict(false, false, &g(UNDRAWN)), "export10.redrawn");
        assert_eq!(verdict(false, false, &g("Kept beside the copy")), "export10.nothing"); assert_eq!(verdict(false, false, &[]), "export10.nothing");
        assert_eq!(verdict(false, true, &g(UNDRAWN)), "export10.review"); assert_eq!(verdict(true, true, &g(UNDRAWN)), "export10.blocked");
    }
    #[test] fn nothing_counts_as_written_before_a_report_was_accepted() {
        let ask = after(&Step::Checking, &json!({"ok": true, "result": {"export10": "confirm", "report": {"entries": [1]}, "changes": true, "groups": [{"label": "Removed", "lines": ["a", "b"]}]}}));
        assert_eq!(ask, Step::Ask { report: json!({"entries": [1]}), changes: true, groups: vec![("Removed".into(), vec!["a".into(), "b".into()])], unsaved: vec![], blocked: false });
        assert!(matches!(after(&Step::Checking, &json!({"ok": true, "result": {"export10": "blocked"}})), Step::Ask { blocked: true, .. }));
        let done = json!({"ok": true, "result": {"export10": "done", "path": "/x/kicad10/", "text": "said"}});
        assert_eq!(after(&Step::Writing, &done), Step::Done { path: "/x/kicad10/".into(), open_error: String::new() });
        assert_eq!(after(&Step::Checking, &done), Step::Failed("said".into()));
        // the design changed between the report and the press: asked again
        assert!(matches!(after(&Step::Writing, &json!({"result": {"export10": "confirm"}})), Step::Ask { .. }));
        assert_eq!(after(&Step::Writing, &json!({"ok": false, "result": {"export10": "error", "text": "no room"}})), Step::Failed("no room".into()));
    }
}
