//! The rows of a sidebar pane that are in view, and empty space of the same height for the others.
//!
//! A pane is an ordinary scrolling box with its rows one under the other, and every picture built, laid out and painted all of them: with 300 threads
//! about 290 rows for the 9 the Focus pane shows. A row's height is known from its kind before it is built, so a run of rows out of view is one empty
//! box as high as they are: every row in view, the scroll place and the bar are where they were with all rows there (the layout rounds places counted
//! from the top, not single heights).
use gpui::{prelude::*, *};

/// Rows this far above and below the view are built as well: a pane that grows between two frames still shows rows at its edge.
pub const MARGIN: f32 = 200.;

pub struct Rows { pub out: Vec<AnyElement>, y: f32, gap: f32, view: View }
#[derive(Clone, Copy, PartialEq, Debug)]
enum View { /** every row is built */ All, /** none: only the height is asked for */ Height, /** those that meet this stretch, from the top of the rows */ Part(f32, f32) }

impl Rows {
    pub fn all() -> Self { Self::of(View::All) }
    pub fn height_only() -> Self { Self::of(View::Height) }
    fn of(view: View) -> Self { Self { out: vec![], y: 0., gap: 0., view } }
    /// The rows of a pane `pane` high scrolled down by `at`, of rows `total` high in all (a place past the end is the end: the box goes back there
    /// when it is laid out, after its rows were chosen).
    pub fn in_view(at: f32, pane: f32, total: f32) -> Self {
        #[cfg(test)] if tests::ALL.get() { return Self::all() }
        let (from, to) = stretch(at, pane, total); Self::of(View::Part(from, to))
    }
    /// The stretch built, for `covers`.
    pub fn built(&self) -> Option<(f32, f32)> { if let View::Part(a, b) = self.view { Some((a, b)) } else { None } }
    pub fn height(&self) -> f32 { self.y }
    /// The next row is exactly `h` high: whether to build it. Built, it is given to `put` next.
    pub fn wants(&mut self, h: Pixels) -> bool {
        let (a, h) = (self.y, f32::from(h));
        self.y += h;
        let yes = match self.view { View::All => true, View::Height => false, View::Part(from, to) => a + h > from && a < to };
        if !yes { self.gap += h; }
        yes
    }
    /// Keep an editor mounted even when its row has scrolled away.
    pub fn editable(&mut self, h: Pixels, editing: bool) -> bool {
        if editing { self.keeps(h) } else { self.wants(h) }
    }
    /// The next row (or rows) must be there also out of view: a section's head, a title being typed, a row whose height is only about `h`.
    pub fn keeps(&mut self, h: Pixels) -> bool { self.y += f32::from(h); self.view != View::Height }
    /// A row there in every view (`keeps`).
    pub fn add(&mut self, h: Pixels, row: impl FnOnce() -> AnyElement) { if self.keeps(h) { let row = row(); self.put(row); } }
    pub fn put(&mut self, row: AnyElement) { self.close(); self.out.push(row); }
    fn close(&mut self) { if self.gap > 0. { self.out.push(div().flex_shrink_0().h(px(self.gap)).into_any_element()); self.gap = 0.; } }
    pub fn is_empty(&self) -> bool { self.y == 0. && self.out.is_empty() }
    pub fn done(mut self) -> Vec<AnyElement> { self.close(); self.out }
}
fn stretch(at: f32, pane: f32, total: f32) -> (f32, f32) {
    let at = at.min(total - pane).max(0.);
    (at - MARGIN, at + pane + MARGIN)
}
/// Whether the stretch built holds all that a pane `pane` high shows at `at`.
pub fn covers(built: (f32, f32), at: f32, pane: f32, total: f32) -> bool { built.0 <= at.max(0.) && (built.1 >= at + pane || built.1 >= total) }

/// Looks, once the pane is laid out, whether its rows were chosen for the place and height it now has (it can have grown by more than `MARGIN` since the
/// frame before); if not, the pane is drawn again. Takes no room.
pub fn check(scroll: ScrollHandle, built: (f32, f32), total: f32) -> AnyElement {
    canvas(move |_, window, cx| {
        if !covers(built, -f32::from(scroll.offset().y), f32::from(scroll.bounds().size.height), total) { if let Some(view) = window.try_current_view() { cx.defer(move |cx| cx.notify(view)); } }
    }, |_, _, _, _| {}).absolute().size_0().into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn rows(mut r: Rows, n: usize, h: f32) -> (Vec<usize>, usize, f32) {
        let mut built = vec![];
        for i in 0..n { if r.wants(px(h)) { built.push(i); r.put(div().into_any_element()); } }
        let h = r.height(); (built, r.done().len(), h)
    }
    #[test] fn only_rows_near_the_view_are_built_and_the_rest_is_two_boxes() {
        let (built, boxes, h) = rows(Rows::in_view(4200., 420., 12600.), 300, 42.);
        assert_eq!(h, 12600.);
        assert_eq!((built[0], *built.last().unwrap()), (95, 114)); // 4,000 to 4,820
        assert_eq!(boxes, built.len() + 2);
        assert_eq!(rows(Rows::all(), 300, 42.).0.len(), 300);
        assert_eq!(rows(Rows::height_only(), 300, 42.), (vec![], 1, 12600.));
    }
    /// Rows went away while the pane stood at its end: the place is past the new end, and the last rows are built all the same.
    #[test] fn a_place_past_the_end_is_the_end() {
        let (built, ..) = rows(Rows::in_view(12180., 420., 840.), 20, 42.);
        assert_eq!((built[0], *built.last().unwrap()), (5, 19));
        assert_eq!(rows(Rows::in_view(900., 420., 84.), 2, 42.).0, vec![0, 1]);
    }
    #[test] fn a_row_that_must_stay_splits_the_empty_space() {
        let mut r = Rows::in_view(0., 100., 4200.);
        for i in 0..100 { let there = if i == 60 { r.keeps(px(42.)) } else { r.wants(px(42.)) }; if there { r.put(div().into_any_element()); } }
        assert_eq!(r.height(), 4200.);
        assert_eq!(r.done().len(), 8 + 1 + 1 + 1); // rows 0 to 7 (up to 300), space, row 60, space
    }
    #[test] fn a_pane_that_outgrew_its_rows_is_found() {
        let built = stretch(1000., 400., 9000.); // 800 to 1,600
        assert!(covers(built, 1000., 400., 9000.) && covers(built, 1200., 400., 9000.));
        assert!(!covers(built, 1000., 700., 9000.) && !covers(built, 700., 400., 9000.));
        assert!(covers(stretch(0., 400., 500.), 0., 900., 500.), "shorter than the pane: nothing is missing");
    }
    thread_local! { pub(super) static ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
}

/// The Focus pane in a window: every row built, against those in view.
#[cfg(all(test, target_os = "linux"))]
mod window_tests {
    use super::{*, tests::ALL};
    use core::prelude::v1::test;
    use crate::{Backplane, art, hub, scale, screens::{size_matrix::{child, child_in}, text_bounds::test_app}, theme};
    use serde_json::{Value, json};
    const TEXT: [u32; 4] = [80, 100, 125, 160];
    #[test] fn the_focus_pane_looks_and_scrolls_as_with_every_row_built() {
        let tmp = crate::tmp::dir("focus-rows-home");
        let kids: Vec<_> = TEXT.iter().flat_map(|pct| [("Classic", pct), ("Studio", pct)]).map(|(look, pct)| (format!("{look}, {pct}"), child_in("screens::rows_in_view::window_tests::focus_pane_in_a_window", &tmp.join(format!("{look}-{pct}")), look == "Studio").env("BACKPLANE_ROWS_TEST", pct.to_string()).spawn().unwrap())).collect();
        let bad: Vec<String> = kids.into_iter().filter_map(|(pct, k)| { let o = k.wait_with_output().unwrap(); (!o.status.success()).then(|| format!("at {pct}%:\n{}", String::from_utf8_lossy(&o.stderr))) }).collect();
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
    /// A hub's sections with `n` threads: some that ask (two lines, some with a third or fourth), the rest at work, one asleep, two reminders.
    fn shown(n: usize, folded: bool) -> Value {
        let row = |i: usize| json!({"id": format!("h|t{i}"), "title": format!("Thread {i}"), "ago": format!("{i}m"), "project": "synthetic", "status": "active", "provider": "claude", "settle": format!("h|t{i}"),
            "snooze": [{"label": "1 hour", "value": format!("h|t{i}|1h")}], "mark": null, "lead": [], "refs": []});
        let needs: Vec<Value> = (0..n / 10 + 2).map(|i| { let mut r = row(i); r["label"] = json!("Stopped"); if i % 3 == 1 { r["detail"] = json!("What it asks"); } if i % 6 == 4 { r["next"] = json!("Next step"); } r }).collect();
        let running: Vec<Value> = (needs.len()..n).map(row).collect();
        let sec = |id: &str, kind: &str, rows: Vec<Value>| json!({"id": id, "kind": kind, "tab": "focus", "title": id, "count": rows.len(), "fold": true, "open": true, "toggle": format!("sec:{id}"), "rows": rows, "summary": "", "more": if id == "recent" { 3 } else { 0 }});
        let mut asleep = row(9001); asleep["wake"] = json!("h|t9001"); asleep["ago"] = json!("1d");
        let agenda = (0..2).map(|i| json!({"id": format!("a{i}"), "kind": "reminder", "title": format!("Reminder {i}"), "when": "in 2h", "owner": "me"})).collect();
        json!({"thread": {"id": "t1", "entries": []}, "sections": [sec("needs", "threads", needs), sec("running", "threads", if folded { vec![] } else { running }), sec("waiting", "waiting", vec![asleep]), sec("recent", "threads", vec![{ let mut r = row(9002); r["label"] = json!("Unread"); r }]), sec("agenda", "agenda", agenda)]})
    }
    struct Seen { recs: Vec<Value>, ids: Vec<String>, at: f32, end: f32 }
    /// Draws until it stands still. A part that did not change is not painted again and leaves no records, so the frame looked at is drawn whole.
    fn draw(window: WindowHandle<Backplane>, cx: &mut AsyncApp) -> Seen { frame(window, cx, false); frame(window, cx, false); frame(window, cx, true) }
    fn frame(window: WindowHandle<Backplane>, cx: &mut AsyncApp, whole: bool) -> Seen {
        AnyWindowHandle::from(window).update(cx, |_, w, cx| { if whole { w.refresh(); } w.draw(cx).clear() }).unwrap();
        let f: Value = serde_json::from_str(&gpui::audit::take()).unwrap(); let n = |v: &Value, i: usize| v[i].as_f64().unwrap();
        let all = f["recs"].as_array().unwrap();
        // the sidebar only: the composer beside it has a caret that blinks
        let right = window.update(cx, |a, _, _| f32::from(a.pane_scroll("focus").bounds().right()) as f64).unwrap();
        let recs = all.iter().filter(|r| n(&r["b"], 0) < right).filter(|r| { let (b, m) = (&r["b"], &r["mask"]); (0..2).all(|i| n(b, i) < n(m, i) + n(m, i + 2) && n(b, i) + n(b, i + 2) > n(m, i)) }).cloned().collect();
        let ids = all.iter().filter_map(|r| r["id"].as_str()).filter(|i| i.starts_with("thread-in")).map(String::from).collect();
        let (at, end) = window.update(cx, |a, _, _| { let s = a.pane_scroll("focus"); (-f32::from(s.offset().y), f32::from(s.max_offset().height)) }).unwrap();
        Seen { recs, ids, at, end }
    }
    /// The rows of threads that can be seen, with their places.
    fn rows_seen(s: &Seen) -> Vec<(String, String)> { s.recs.iter().filter(|r| r["id"].as_str().is_some_and(|i| i.starts_with("thread-in"))).map(|r| (r["id"].to_string(), r["b"].to_string())).collect() }
    #[test]
    #[ignore = "one text size of the_focus_pane_looks_and_scrolls_as_with_every_row_built, which runs it in a home of its own"]
    fn focus_pane_in_a_window() {
        let pct: u32 = std::env::var("BACKPLANE_ROWS_TEST").expect("run by the_focus_pane_looks_and_scrolls_as_with_every_row_built").parse().unwrap();
        gpui::enable_headless_windows(); gpui::audit::enable();
        let token_file = crate::tmp::dir("focus-rows").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx); scale::set(pct);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token_file); (a.pair, a.usable, a.sidebar_open) = (None, true, true); a
            })).unwrap();
            cx.spawn(async move |cx| {
                let show = |cx: &mut AsyncApp, p: Value| window.update(cx, |a, _, cx| a.receive(hub::Event::Picture(json!({"shown": p}), Default::default()), cx)).unwrap();
                let to = |cx: &mut AsyncApp, y: f32| window.update(cx, |a, _, cx| { a.pane_scroll("focus").set_offset(point(px(0.), px(-y))); cx.notify(); }).unwrap();
                // both ways from the same place; the same must be painted where it can be seen, and the pane stand at the same place of the same way
                let same = |cx: &mut AsyncApp, y: f32, what: &str| {
                    ALL.set(true); to(cx, y); let a = draw(window, cx); ALL.set(false); to(cx, y); let b = draw(window, cx);
                    assert_eq!((a.at, a.end), (b.at, b.end), "{what}: the place and the way");
                    let (x, y): (Vec<_>, Vec<_>) = (a.recs.iter().filter(|r| !b.recs.contains(r)).take(4).collect(), b.recs.iter().filter(|r| !a.recs.contains(r)).take(4).collect());
                    assert!(x.is_empty() && y.is_empty() && a.recs.len() == b.recs.len(), "{what}: {} and {} seen\nonly with all rows: {x:?}\nonly with those in view: {y:?}", a.recs.len(), b.recs.len());
                    assert_eq!(a.recs, b.recs, "{what}: the order painted");
                    assert!(b.recs.iter().any(|r| r["id"].as_str().is_some_and(|i| i.starts_with("thread-") || i.starts_with("agenda-"))), "{what}: rows are seen");
                    (a, b)
                };
                for light in [false, true] {
                    theme::choose(if light { "light" } else { "dark" }, None);
                    for n in [10, 60, 300] {
                        show(cx, shown(n, false));
                        let (a, _) = same(cx, 0., "top");
                        for y in [37.5, a.end * 0.31, a.end * 0.77, a.end - 1., a.end, a.end + 5000.] { let (_, b) = same(cx, y, &format!("{n} threads, light {light}, at {y}")); if n == 300 && y < a.end * 0.5 && y > 1000. { assert!(b.ids.len() < 60, "{} rows built", b.ids.len()); } }
                    }
                }
                // fewer rows while the pane stands at its end, and more, and one that moves from below to the top
                show(cx, shown(300, false)); to(cx, 1e6); draw(window, cx); show(cx, shown(60, false));
                let b = draw(window, cx); assert_eq!(b.at, b.end); same(cx, b.at, "the list shrank under its end");
                show(cx, shown(300, true)); same(cx, 0., "a section folded");
                show(cx, shown(300, false)); to(cx, 3000.); let was = draw(window, cx).at;
                let mut p = shown(300, false); let r = p["sections"][1]["rows"].as_array_mut().unwrap(); let last = r.pop().unwrap(); r.insert(0, last); show(cx, p);
                assert_eq!(draw(window, cx).at, was, "a row that jumps to the top does not move the pane"); same(cx, was, "a row jumped to the top");
                // the wheel, as the pointer does it: no other redraw is asked for
                show(cx, shown(300, false)); to(cx, 0.); draw(window, cx);
                let mid = window.update(cx, |a, _, _| a.pane_scroll("focus").bounds().center()).unwrap();
                for _ in 0..12 {
                    AnyWindowHandle::from(window).update(cx, |_, w, cx| { w.dispatch_event(PlatformInput::ScrollWheel(ScrollWheelEvent { position: mid, delta: ScrollDelta::Pixels(point(px(0.), px(-333.))), ..Default::default() }), cx); }).unwrap();
                    let own = frame(window, cx, false); let whole = draw(window, cx);
                    assert_eq!(rows_seen(&own), rows_seen(&whole), "the wheel's own frame has every row in view");
                }
                let at = draw(window, cx); assert!(at.at > 3000., "the wheel moved it: {}", at.at); same(cx, at.at, "after the wheel");
                // a press on a row far down opens that thread
                let row = at.recs.iter().find(|r| r["id"].as_str().is_some_and(|i| i.starts_with("thread-in-")) && r["b"][1].as_f64() > Some(f32::from(mid.y) as f64)).unwrap().clone();
                let spot = point(px(row["b"][0].as_f64().unwrap() as f32 + 60.), px((row["b"][1].as_f64().unwrap() + row["b"][3].as_f64().unwrap() / 2.) as f32));
                AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: spot, pressed_button: None, modifiers: Default::default() }), cx);
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: spot, modifiers: Default::default(), click_count: 1, first_mouse: false }), cx);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: spot, modifiers: Default::default(), click_count: 1 }), cx);
                }).unwrap();
                let got = window.update(cx, |a, _, _| a.selected.clone()).unwrap(); assert_eq!(format!("thread-in-h|{got}"), row["id"].as_str().unwrap());
                // a title being typed stays when its row is scrolled out
                let mut p = shown(300, false); p["renaming"] = json!({"id": "h|t1", "kind": "thread", "title": "Thread 1"}); show(cx, p); to(cx, 4000.);
                assert!(draw(window, cx).ids.iter().any(|i| i == "thread-in-h|t1"), "the row whose title is typed is there");
                // the control inventory of a script run names every row
                show(cx, shown(300, false)); let names = |cx: &mut AsyncApp, all: bool| { ALL.set(all); window.update(cx, |a, _, cx| { a.script_total = 1; cx.notify(); }).unwrap(); draw(window, cx); window.update(cx, |a, _, _| a.screens.parts.focus_ctl.iter().map(|c| c.id.clone()).collect::<Vec<_>>()).unwrap() };
                let (a, b) = (names(cx, true), names(cx, false)); assert!(a.len() > 300 && a.iter().any(|i| i == "thread:t299")); assert_eq!(a, b);
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }
    #[test]
    fn large_project_fold_only_builds_rows_in_view() {
        let o = child("screens::rows_in_view::window_tests::project_fold_in_a_window", &crate::tmp::dir("project-rows-home")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        eprint!("{}", String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    #[ignore = "run by large_project_fold_only_builds_rows_in_view in its own home"]
    fn project_fold_in_a_window() {
        gpui::enable_headless_windows();
        gpui::audit::enable();
        let token_file = crate::tmp::dir("project-rows").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token_file);
                (a.pair, a.usable, a.sidebar_open) = (None, true, true);
                a
            })).unwrap();
            cx.spawn(async move |cx| {
                // Full active and Done pages, plus other projects below the one being folded.
                let picture = |folded| {
                    let projects: Vec<_> = (0..6).map(|i| {
                        let shut = i == 0 && folded;
                        let page = |start| (start..start + if shut { 0 } else { 60 }).map(|j|
                            json!({"id":format!("h|t{i}-{j}"),"title":format!("Thread {i}-{j}"),"status":if j < 60 {"active"} else {"done"}})
                        ).collect::<Vec<_>>();
                        json!({"id":format!("h|p{i}"),"title":format!("Project {i}"),"nav":format!("desk/p{i}"),
                            "fold":"project-fold","folded":shut,"under":1580,"threads":page(0),
                            "rooms":(0..if shut { 0 } else { 20 }).map(|j| json!({"id":format!("h|room{i}-{j}"),"name":format!("Room {i}-{j}"),"members":2})).collect::<Vec<_>>(),
                            "doneCount":1500,"doneOpen":true,"doneToggle":format!("proj-done:desk/p{i}"),"done":page(60)})
                    }).collect();
                    json!({"shown":{"thread":{"id":"other","entries":[]},"sections":[{"id":"active","kind":"projects","title":"Recent","rows":projects}]}})
                };
                let draw_projects = |cx: &mut AsyncApp, all: bool, folded: bool, at: f32| {
                    ALL.set(all);
                    let p = picture(folded);
                    window.update(cx, |a, _, cx| {
                        a.receive(hub::Event::Picture(p, Default::default()), cx);
                        a.pane_scroll("projects").set_offset(point(px(0.), px(-at)));
                    }).unwrap();
                    let start = std::time::Instant::now();
                    AnyWindowHandle::from(window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap();
                    let elapsed = start.elapsed();
                    let frame: Value = serde_json::from_str(&gpui::audit::take()).unwrap();
                    let (mut built, mut rooms) = (0, 0);
                    let mut seen = vec![];
                    for r in frame["recs"].as_array().unwrap() {
                        let id = r["id"].as_str().unwrap_or("");
                        if !id.starts_with("thread-pr-") && !id.starts_with("room-h|") { continue }
                        built += 1; rooms += id.starts_with("room-h|") as usize;
                        let (b, m) = (&r["b"], &r["mask"]);
                        let n = |v: &Value, i: usize| v[i].as_f64().unwrap();
                        if n(b, 1) < n(m, 1) + n(m, 3) && n(b, 1) + n(b, 3) > n(m, 1) {
                            seen.push((r["id"].clone(), b.clone()));
                        }
                    }
                    // six projects of 20 rooms; the folded one draws none of its own
                    if all { assert_eq!(rooms, if folded { 100 } else { 120 }); }
                    eprintln!("all={all} folded={folded} built={built} draw={elapsed:?}");
                    (seen, built)
                };
                draw_projects(cx, false, false, 0.);
                for (folded, at) in [(true, 0.), (false, 0.), (false, 2100.)] {
                    let (reference, n) = draw_projects(cx, true, folded, at);
                    let (visible, built) = draw_projects(cx, false, folded, at);
                    assert!(n >= 600 && built < 60, "built {built} of {n}");
                    assert!(!visible.is_empty());
                    assert_eq!(visible, reference);
                }
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }

    #[test] fn a_thread_renamed_in_running_or_waiting_has_its_title_box() {
        let o = child("screens::rows_in_view::window_tests::title_box_in_a_window", &crate::tmp::dir("title-box-home")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    /// Rename on a one-line row (Running, a snoozed thread) opened no box: the hub waited for a title nobody could type.
    #[test]
    #[ignore = "run by a_thread_renamed_in_running_or_waiting_has_its_title_box, in a home of its own"]
    fn title_box_in_a_window() {
        gpui::enable_headless_windows(); gpui::audit::enable();
        let token_file = crate::tmp::dir("title-box").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token_file); (a.pair, a.usable, a.sidebar_open) = (None, true, true); a
            })).unwrap();
            cx.spawn(async move |cx| {
                // 0 asks (two lines), 7 is at work, 9001 is snoozed
                for id in ["h|t0", "h|t7", "h|t9001"] {
                    let mut p = shown(10, false); p["renaming"] = json!({"id": id, "kind": "thread", "title": "Rename thread", "text": "Its title"});
                    window.update(cx, |a, _, cx| a.receive(hub::Event::Picture(json!({"shown": p}), Default::default()), cx)).unwrap();
                    let b = |r: &Value, i: usize| r["b"][i].as_f64().unwrap(); let m = |r: &Value, i: usize| r["mask"][i].as_f64().unwrap();
                    let whole = |s: &Seen| s.recs.iter().find(|r| r["id"] == format!("thread-in-{id}") && b(r, 1) >= m(r, 1) && b(r, 1) + b(r, 3) <= m(r, 1) + m(r, 3)).cloned();
                    // scrolled until its row is whole in view
                    let (seen, row) = (0..30).find_map(|k| {
                        window.update(cx, |a, _, cx| { a.pane_scroll("focus").set_offset(point(px(0.), px(k as f32 * -20.))); cx.notify(); }).unwrap();
                        let s = draw(window, cx); whole(&s).map(|r| (s, r))
                    }).unwrap_or_else(|| panic!("{id}: its row comes into view"));
                    let title = seen.recs.iter().find(|r| r["k"] == "t" && r["s"] == "Its title").unwrap_or_else(|| panic!("{id}: the title is in a box"));
                    let boxed = seen.recs.iter().find(|r| r["id"] == format!("rename-{id}")).unwrap_or_else(|| panic!("{id}: its row has the box"));
                    assert!(b(boxed, 1) >= b(&row, 1) && b(boxed, 1) + b(boxed, 3) <= b(&row, 1) + b(&row, 3), "{id}: the box is in its row: {boxed} {row}");
                    assert!(b(boxed, 2) > b(&row, 2) * 0.7, "{id}: the box has the row's width: {boxed} {row}");
                    assert!(b(title, 1) >= b(boxed, 1) - 1. && b(title, 0) >= b(boxed, 0), "{id}: the title is in the box: {title} {boxed}");
                }
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }
}
