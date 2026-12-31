//! The Fab panel (screens/mgmt.rs hosts it; the hub's fab/panel.rs publishes `mgmt.fab.<digest>`): the project's fab and tier, whether its
//! limits are in the project's DRC rules (and a press that writes them), the board setup minimums under the fab's (Apply, on the person's
//! press), the project's own rules that allow less (conflicts), what changed since the project last looked (Seen), and the limits with
//! the day each was read: the date opens its source page. Every decision is the hub's; pure rules first, tested.
use crate::{hub::Command, i18n::{tf, trs}, screens::settings::Secret, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
/// The DRC section's state in words, and the button that writes it (None when it is in sync or there is no KiCad project).
pub fn drc_words(state: &str) -> (&'static str, Option<&'static str>) {
    match state {
        "current" => ("The fab's limits are in the DRC rules", None), // i18n-ok: English the draw passes through trs
        "stale" => ("The DRC rules have older fab limits", Some("Update")), // i18n-ok: English the draw passes through trs
        "none" => ("The fab's limits are not in the DRC rules", Some("Write")), // i18n-ok: English the draw passes through trs
        _ => ("No KiCad project for DRC rules", None), // i18n-ok: English the draw passes through trs
    }
}
/// The tier in words.
pub fn tier_words(t: &str) -> &'static str { if t == "extra" { "costs-more limits" } else { "base-price limits" } } // i18n-ok: English the draw passes through trs
/// A suggestion as a line: "copper to copper spacing: board setup 0 mm, the fab 0.09 mm".
pub fn suggestion_line(x: &Value) -> String {
    let n = |k: &str| x[k].as_f64().map(|f| format!("{f}")).unwrap_or_default();
    tf("gpui.mgmt.fab.suggestion", &[("what", s(x, "label").to_string().into()), ("project", n("project").into()), ("fab", n("fab").into())])
}

/// One of the panel's buttons: `fab.profile {pro, action, key?}`; the hub publishes the panel again after it.
pub fn press(app: &mut Backplane, action: &str, key: &str, cx: &mut Context<Backplane>) {
    let pro = app.screens.mgmt.project.clone(); if pro.is_empty() { return }
    let mut p = json!({"pro": pro, "action": action}); if !key.is_empty() { p["key"] = json!(key) }
    eprintln!("GPUI_LOG {}", json!({"event": "fab_press", "action": action, "key": key}));
    let _ = app.tx.try_send(Command::Rpc("fab.profile".into(), Secret(p), "mgmt"));
    app.ui_epoch += 1; cx.notify();
}
/// Datasheets: the hub's request for the agent-judged review, sent as the person's message in the pane's thread.
pub fn judge(app: &mut Backplane, cx: &mut Context<Backplane>) {
    let text = app.screens.mgmt.data("fab")["review"]["judge"].as_str().unwrap_or("").to_string();
    let tid = crate::screens::attach::raw_id(app.data["thread"]["id"].as_str().unwrap_or("")).to_string();
    if text.is_empty() || tid.is_empty() { return }
    let msg = format!("m{}-judge", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()));
    eprintln!("GPUI_LOG {}", json!({"event": "fab_judge", "thread": tid}));
    let _ = app.tx.try_send(Command::Rpc("turn.start".into(), Secret(json!({"thread": tid, "text": text, "msg": msg})), "mgmt"));
    app.ui_epoch += 1; cx.notify();
}
/// The proposed stackup taken: `fab.profile {pro, action: "stackup", id}`.
pub fn press_stackup(app: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    let pro = app.screens.mgmt.project.clone(); if pro.is_empty() { return }
    let _ = app.tx.try_send(Command::Rpc("fab.profile".into(), Secret(json!({"pro": pro, "action": "stackup", "id": id})), "mgmt"));
    app.ui_epoch += 1; cx.notify();
}
/// The e2e harness's controls: the DRC button, each Apply, Seen and Refresh (`mgmt:fab:<what>`).
pub fn controls(m: &super::mgmt::Mgmt) -> Vec<(String, String, String)> {
    if m.peek()["open"] != "fab" { return vec![] }
    let d = m.data("fab"); let mut v: Vec<(String, String, String)> = vec![];
    if drc_words(s(&d["drc"], "state")).1.is_some() { v.push(("mgmt:fab:drc".into(), "DRC".into(), "fab:drc".into())) } // i18n-ok: English the draw passes through trs
    for x in d["suggestions"].as_array().into_iter().flatten() { v.push((format!("mgmt:fab:apply:{}", s(x, "key")), s(x, "key").into(), format!("fab:apply:{}", s(x, "key")))) }
    if d["changed"].as_array().map_or(false, |a| !a.is_empty()) { v.push(("mgmt:fab:seen".into(), "Seen".into(), "fab:seen".into())) } // i18n-ok: ctl ids
    v.push(("mgmt:fab:refresh".into(), "Refresh".into(), "fab:refresh".into())); // i18n-ok: ctl ids
    if d["review"]["running"] != true { v.push(("mgmt:fab:review".into(), "Review".into(), "fab:review".into())) } // i18n-ok: ctl ids
    if !d["review"]["at"].is_null() { v.push(("mgmt:fab:checks".into(), "Findings".into(), "fab:checks".into())) } // i18n-ok: ctl ids
    if !d["review"]["judge"].is_null() { v.push(("mgmt:fab:judge".into(), "Datasheets".into(), "fab:judge".into())) } // i18n-ok: ctl ids
    v
}
pub fn act(app: &mut Backplane, a: &str, cx: &mut Context<Backplane>) {
    match a { "drc" | "seen" | "refresh" | "review" => press(app, a, "", cx), "checks" => crate::screens::mgmt::toggle(app, "checks", cx), "judge" => judge(app, cx), _ => if let Some(k) = a.strip_prefix("apply:") { press(app, "apply", k, cx) } }
}

fn btn(cx: &mut Context<Backplane>, light: bool, id: String, label: &str, on: impl Fn(&mut Backplane, &mut Context<Backplane>) + 'static) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let rect = id.clone();
    crate::ui::with_rect(div().id(SharedString::from(id)), move || rect).flex_shrink_0().h(crate::scale::tpx(22.)).px_2().flex().items_center().text_size(crate::scale::tpx(11.)).cursor_pointer()
        .bg(c("raise")).hover(|s| s.bg(c("line"))).child(trs(label)).on_click(cx.listener(move |this, _, _, cx| { on(this, cx); cx.notify(); })).into_any_element()
}

/// The hub's line about parts it could not check (host review/mod.rs `parts_line`), whole however narrow the panel; None when it has none.
pub fn parts_row(line: &str, light: bool, rect: &'static str) -> Option<gpui::Stateful<Div>> {
    let c = |n: &str| theme::color(light, n);
    (!line.is_empty()).then(|| crate::ui::with_rect(div().id(rect), move || rect.into()).flex_shrink_0().px_2().py_1().border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("text")).child(trs(line)))
}

/// The DRC rules' line: its words in a block of their own that wraps, the button in a row under them. Both are rows of the list itself: beside
/// a button the words were painted on one line and behind it, and a row inside the words' block had its button at the left.
fn drc_rows(words: &str, button: Option<AnyElement>, light: bool) -> Vec<Div> {
    let c = |n: &str| theme::color(light, n);
    let last = |d: Div| d.pb_1().border_b_1().border_color(c("line"));
    let words = div().flex_shrink_0().px_2().pt_1().text_color(c(if button.is_some() { "warn" } else { "dim" })).child(words.to_string());
    match button {
        Some(b) => vec![words, last(div().flex_shrink_0().flex().items_center().px_2().pt_1().child(div().flex_1().min_w_0()).child(b))],
        None => vec![last(words)],
    }
}

pub fn body(_app: &mut Backplane, d: &Value, light: bool, cx: &mut Context<Backplane>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    if d.is_null() { return div().p_3().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(trs("Reading the fab's profile…")).into_any_element() }
    if !s(d, "error").is_empty() { return div().p_3().text_size(crate::scale::tpx(12.)).text_color(c("warn")).child(s(d, "error").to_string()).into_any_element() }
    // the top row: the fab, its revision and day, the board it is for, the tier, Refresh
    let read = tf("gpui.mgmt.fab.read", &[("rev", d["rev"].as_u64().unwrap_or(0).into()), ("day", s(d, "updated").to_string().into())]);
    let top = div().flex_shrink_0().min_h(crate::scale::tpx(super::head::ROW_H)).flex().items_center().gap_2().px_2().border_b_1().border_color(c("rule")).text_size(crate::scale::tpx(11.))
        .child(div().flex_shrink_0().text_color(c("text")).child(trs("The fab")))
        .child(div().flex_shrink_0().text_color(c("dim")).child(read))
        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(c("faint")).child(format!("{} · {}", s(d, "board"), trs(tier_words(s(d, "tier"))))))
        .child(btn(cx, light, "mgmt:fab:refresh".into(), "Refresh", |a, cx| press(a, "refresh", "", cx))); // i18n-ok: English the draw passes through trs
    let mut list = div().id("fab-rows").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().text_size(crate::scale::tpx(12.));
    // the design review: its last run's verdict and counts; its findings are in the Checks list
    let rv = &d["review"];
    let running = rv["running"] == true;
    let line = if running { trs("Reviewing the design…") } else if rv["at"].is_null() { trs("No design review yet") } else {
        tf("gpui.mgmt.fab.review", &[("must", rv["counts"]["error"].as_u64().unwrap_or(0).into()), ("should", rv["counts"]["warning"].as_u64().unwrap_or(0).into()), ("notes", rv["counts"]["info"].as_u64().unwrap_or(0).into()), ("scope", s(rv, "scope").to_string().into())])
    };
    let bad = rv["counts"]["error"].as_u64().unwrap_or(0) > 0;
    let mut row = div().flex_shrink_0().flex().items_center().gap_2().px_2().h(crate::scale::tpx(28.)).border_b_1().border_color(c("line"))
        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(c(if bad { "bad" } else { "dim" })).child(line));
    if !rv["at"].is_null() { row = row.child(btn(cx, light, "mgmt:fab:checks".into(), "Findings", |a, cx| crate::screens::mgmt::toggle(a, "checks", cx))) } // i18n-ok: English the draw passes through trs
    if !running { row = row.child(btn(cx, light, "mgmt:fab:review".into(), "Review", |a, cx| press(a, "review", "", cx))) } // i18n-ok: English the draw passes through trs
    if !s(rv, "judge").is_empty() { row = row.child(btn(cx, light, "mgmt:fab:judge".into(), "Datasheets", |a, cx| judge(a, cx))) } // i18n-ok: English the draw passes through trs
    list = list.child(row);
    // a DRC or ERC that did not run, with why: without it a run that found nothing reads as a clean one
    if !running { for x in rv["not_run"].as_array().into_iter().flatten().filter_map(Value::as_str) { list = list.child(div().flex_shrink_0().px_2().py_1().border_b_1().border_color(c("line")).text_color(c("warn")).child(trs(x))) } }
    // the BOM lines the parts service left open: under the verdict and never cut short, and no colour of a fault
    if !running { list = list.children(parts_row(s(rv, "parts_line"), light, "mgmt:fab:parts")) }
    // the DRC rules
    let (words, button) = drc_words(s(&d["drc"], "state"));
    let button = button.map(|b| btn(cx, light, "mgmt:fab:drc".into(), b, |a, cx| press(a, "drc", "", cx)));
    list = list.children(drc_rows(&trs(words), button, light));
    // what needs the person: conflicts, board setup suggestions, changes
    for x in d["conflicts"].as_array().into_iter().flatten() { list = list.child(div().flex_shrink_0().px_2().py_1().border_b_1().border_color(c("line")).text_color(c("bad")).child(x.as_str().unwrap_or("").to_string())) }
    for x in d["suggestions"].as_array().cloned().unwrap_or_default() {
        let key = s(&x, "key").to_string();
        list = list.child(div().flex_shrink_0().flex().items_center().gap_2().px_2().h(crate::scale::tpx(28.)).border_b_1().border_color(c("line"))
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(c("warn")).child(suggestion_line(&x)))
            .child(btn(cx, light, format!("mgmt:fab:apply:{key}"), "Apply", move |a, cx| press(a, "apply", &key, cx)))); // i18n-ok: English the draw passes through trs
    }
    // the stackup: the one picked, or the one proposed with Use
    let st = &d["stackup"];
    if let Some(id) = st["chosen"].as_str() {
        let id = id.to_string(); let proposed = st["by"] == "proposed";
        let line = tf("gpui.mgmt.fab.stackup", &[("id", id.clone().into()), ("w", st["outer_50_mm"].as_f64().map(|w| format!("{w}")).unwrap_or_default().into())]);
        let mut row = div().flex_shrink_0().flex().items_center().gap_2().px_2().h(crate::scale::tpx(28.)).border_b_1().border_color(c("line"))
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(c(if proposed { "warn" } else { "dim" })).child(if proposed { format!("{} {line}", trs("Proposed:")) } else { line })); // i18n-ok: English the draw passes through trs
        if proposed { row = row.child(btn(cx, light, "mgmt:fab:stackup".into(), "Use", move |a, cx| press_stackup(a, &id, cx))) } // i18n-ok: English the draw passes through trs
        list = list.child(row);
    }
    let changed: Vec<Value> = d["changed"].as_array().cloned().unwrap_or_default();
    if !changed.is_empty() {
        let mut box_ = div().flex_shrink_0().flex().flex_col().px_2().py_1().gap_1().border_b_1().border_color(c("line"))
            .child(div().flex().items_center().gap_2().child(div().flex_1().text_color(c("warn")).child(trs("Changed since you last looked"))).child(btn(cx, light, "mgmt:fab:seen".into(), "Seen", |a, cx| press(a, "seen", "", cx)))); // i18n-ok: English the draw passes through trs
        for l in changed.iter().take(12) { box_ = box_.child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(l.as_str().unwrap_or("").to_string())) }
        list = list.child(box_);
    }
    // the limits: what it is, free, for more, the day read (opens the source)
    let w = |i: usize| -> Div { let d = div().flex_shrink_0().overflow_hidden().whitespace_nowrap().text_ellipsis(); match i { 0 => d.flex_1().min_w_0(), 1 | 2 => d.w(px(72.)), _ => d.w(px(74.)) } };
    list = list.child(div().flex_shrink_0().flex().items_center().gap_2().px_2().h(crate::scale::tpx(22.)).border_b_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("dim"))
        .child(w(0).child(trs("Limit"))).child(w(1).child(trs("Base price"))).child(w(2).child(trs("Costs more"))).child(w(3).child(trs("Read"))));
    for (i, l) in d["limits"].as_array().cloned().unwrap_or_default().into_iter().enumerate() {
        let side = if l["free"].is_object() { &l["free"] } else { &l["extra"] };
        let (url, day, derived) = (s(side, "source").to_string(), s(side, "fetched").to_string(), s(side, "confidence") != "published");
        let mark = if l["changed"] == true { "• " } else { "" };
        let label = format!("{mark}{}", s(&l, "label"));
        let cell = |v: &Value| v["text"].as_str().map(str::to_string).unwrap_or_else(|| "—".into());
        list = list.child(div().id(SharedString::from(format!("fab-l-{i}"))).flex_shrink_0().flex().items_center().gap_2().px_2().h(crate::scale::tpx(22.)).border_b_1().border_color(c("line"))
            .child(w(0).text_color(c(if l["changed"] == true { "warn" } else if l["inherited"] == true { "dim" } else { "text" })).child(label))
            .child(w(1).child(cell(&l["free"]))).child(w(2).text_color(c("dim")).child(cell(&l["extra"])))
            .child(w(3).id(SharedString::from(format!("fab-src-{i}"))).text_color(c("faint")).cursor_pointer().hover(|x| x.text_color(c("text")))
                .child(if derived { format!("{day}*") } else { day }).on_click(move |_, _, cx| { if url.starts_with("https://") { cx.open_url(&url) } })));
    }
    list = list.child(div().p_2().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("* worked out from the fab's page (a mil in mm, a ring from a diameter). Dimmed: the rigid board's value, where this board's page says nothing else. A date opens the page it was read from.")));
    div().size_full().flex().flex_col().child(top).child(list).into_any_element()
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::*;
    #[cfg(target_os = "linux")]
    use core::prelude::v1::test;
    #[cfg(target_os = "linux")]
    #[test] fn the_drc_lines_words_wrap_above_the_button() {
        let o = crate::screens::size_matrix::child("screens::mgmt_fab::tests::the_drc_line_in_a_window", &crate::tmp::dir("fab-drc-line")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[cfg(target_os = "linux")]
    #[test] #[ignore = "opens a window: the_drc_lines_words_wrap_above_the_button runs it in a home of its own"]
    fn the_drc_line_in_a_window() {
        type Rows = fn(&str, AnyElement) -> Vec<Div>;
        /// The panel and its list as `body` nests them.
        struct Panel(&'static str, f32, Rows);
        impl Render for Panel {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let button = div().flex_shrink_0().h(crate::scale::tpx(22.)).px_2().flex().items_center().child("Write").into_any_element();
                let list = div().id("fab-rows").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().text_size(crate::scale::tpx(12.)).children((self.2)(self.0, button));
                div().w(px(self.1)).h(px(500.)).font_family(crate::art::MONO).child(div().size_full().flex().flex_col().child(list))
            }
        }
        fn rows(words: &str, button: AnyElement) -> Vec<Div> { drc_rows(words, Some(button), false) }
        /// The words beside the button, as they were drawn on one line and behind it: the check below must see that.
        fn beside(words: &str, button: AnyElement) -> Vec<Div> {
            vec![div().flex_shrink_0().flex().items_center().gap_2().px_2().py_0p5().min_h(crate::scale::tpx(28.)).border_b_1().child(div().flex_1().min_w_0().child(words.to_string())).child(button)]
        }
        gpui::enable_headless_windows();
        Application::headless().run(|cx| {
            crate::art::load_fonts(cx); gpui::audit::enable();
            // where the words and the button's label are painted: [x, y, w, h]
            let mut painted = |words: &'static str, width: f32, rows: Rows| {
                let w: AnyWindowHandle = cx.open_window(Default::default(), |_, cx| cx.new(|_| Panel(words, width, rows))).unwrap().into();
                w.update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                let frame: Value = serde_json::from_str(&gpui::audit::take()).unwrap();
                w.update(cx, |_, w, _| w.remove_window()).unwrap();
                let of = |button: bool| -> [f64; 4] { serde_json::from_value(frame["recs"].as_array().unwrap().iter().find(|r| r["k"] == "t" && (r["s"] == "Write") == button).expect("painted")["b"].clone()).unwrap() };
                (of(false), of(true))
            };
            // a sentence, and one long word without a space
            for words in ["Los límites del fabricante no están en las reglas DRC", "Leiterplattenherstellergrenzwertübernahmebestätigungsschaltfläche"] {
                let line = painted(words, 1000., rows).0[3];
                for width in [160., 344.] {
                    let mut wrong = |rows: Rows| {
                        let (text, button) = painted(words, width as f32, rows);
                        let right = button[0] + button[2];
                        [(text[3] < line * 1.5, "one line"), (text[0] + text[2] > width, "past the row"), (button[1] < text[1] + text[3], "the button over the words"), (right > width || right < width - 20., "the button not at the right")]
                            .iter().filter(|x| x.0).map(|x| format!("{words} at {width}: {}, words {text:?}, button {button:?}, a line is {line}", x.1)).collect::<Vec<_>>()
                    };
                    let found = wrong(rows); assert!(found.is_empty(), "{found:#?}");
                    assert!(!wrong(beside).is_empty(), "the check does not see the words beside the button at {width}");
                }
            }
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
}
