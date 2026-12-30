//! Regions of the window drawn by their own cached views, so a frame that another region asked for reuses their last layout and paint.
//!
//! GPUI draws a frame from the root view down, and the root (`Backplane`) builds the whole window. A hover that changes a style, the
//! composer's caret blinking, a scroll, a cat's animation: each asks for a frame, and before this every such frame rebuilt and laid out
//! the sidebar and the thread's visible messages too (25 ms of CPU a frame on the person's real data, 2 such frames a second at idle).
//! A part is a view whose render is one of `Backplane`'s methods. GPUI reuses a cached view's previous frame unless that view was notified
//! (or the window refreshed), and a press, hover or animation inside a part notifies only that part (and re-renders the root's shell).
//! Every notify of `Backplane` (any change of what is shown) re-renders every part, exactly as before, so nothing can show stale state.
//! Check runs (`BACKPLANE_GPUI_RECTS`) draw parts uncached: their probes and control rectangles are recorded at paint, which a reused frame skips.
use crate::{script::CtlEntry, Backplane};
use gpui::{prelude::*, *};
use std::time::Duration;

pub type Draw = fn(&mut Backplane, &mut Window, &mut Context<Backplane>) -> AnyElement;

pub struct Part { root: WeakEntity<Backplane>, draw: Draw }
impl Render for Part {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = self.draw;
        self.root.update(cx, |b, cx| draw(b, window, cx)).unwrap_or_else(|_| Empty.into_any_element())
    }
}

/// The window's parts, made on first use, and the controls each drew (the e2e inventory; the root's own are `Backplane::controls`).
#[derive(Default)]
pub struct Parts { pub project_fold: crate::screens::sections::ProjectFold, views: Vec<(Draw, Entity<Part>)>, pub side_ctl: Vec<CtlEntry>, pub crew_ctl: Vec<CtlEntry>, pub focus_ctl: Vec<CtlEntry>, pub projects_ctl: Vec<CtlEntry>, pub rows_ctl: Vec<CtlEntry>, ticking: Vec<usize> }
impl Parts {
    /// Notify only `draw`'s cached part so region-local updates skip rebuilding the rest of the window. Returns false if `draw` has not been rendered yet.
    pub fn notify(&self, draw: Draw, cx: &mut Context<Backplane>) -> bool {
        if let Some((_, view)) = self.views.iter().find(|(d, _)| *d as usize == draw as usize) {
            view.update(cx, |_, cx| cx.notify());
            true
        } else {
            false
        }
    }

    /// The part drawing `draw`, as an element whose root is laid out with `style` (the part's own root element fills it).
    pub fn el(&mut self, draw: Draw, style: StyleRefinement, cx: &mut Context<Backplane>) -> AnyElement {
        let view = match self.views.iter().find(|(d, _)| *d as usize == draw as usize) {
            Some((_, v)) => v.clone(),
            None => {
                let root = cx.entity();
                let v = cx.new(|cx: &mut Context<Part>| { cx.observe(&root, |_, root, cx| { root.read(cx).screens.images.every_part(); cx.notify() }).detach(); Part { root: root.downgrade(), draw } });
                self.views.push((draw, v.clone())); v
            }
        };
        let any = AnyView::from(view);
        if crate::art::rects_on() { let mut d = div(); d.style().refine(&style); d.child(any).into_any_element() } else { any.cached(style).into_any_element() }
    }
}

impl Parts {
    /// Draw `draw`'s part again in `after` (a low-rate animation: that part and the root's shell, not the window 60 times a second). One wait at a time.
    pub fn tick(&mut self, draw: Draw, after: Duration, cx: &mut Context<Backplane>) {
        let key = draw as usize;
        let Some(view) = self.views.iter().find(|(d, _)| *d as usize == key).map(|(_, v)| v.clone()) else { return };
        if self.ticking.contains(&key) { return }
        self.ticking.push(key);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await; prof_cause!("anim.part");
            let _ = this.update(cx, |b, cx| { b.screens.parts.ticking.retain(|k| *k != key); view.update(cx, |_, cx| cx.notify()); });
        }).detach();
    }
}

/// The "Working..." row's rate: 5 steps a second. Each one draws the whole window again (GPUI has no partial redraw), so a step costs what a frame does.
pub const PULSE: Duration = Duration::from_millis(200);
/// How long each count of dots stays: three steps, so the dots and the square change in the same frame.
const DOTS: Duration = Duration::from_millis(600);
/// The working square's breath (0..1, eased, there and back in 1.2 s: the same six poses every time) and the dots' count (1..3, 1.8 s round) at `t`.
/// `still`: the system asks for less motion, and the square stays whole while only the dots count.
pub fn pulse(t: Duration, still: bool) -> (f32, usize) {
    let ms = t.as_millis() as u64;
    let step = PULSE.as_millis() as u64;
    let d = if still { 1.0 } else { bounce(ease_in_out)((ms / step * step % 1200) as f32 / 1200.0) };
    (d, 1 + (ms / DOTS.as_millis() as u64 % 3) as usize)
}
/// How long after `t`, when the row was drawn, to draw it again: at the next step, or the one after when that is less than half a step away. A machine
/// that takes longer than that to draw a frame skips poses rather than draw one after the other.
pub fn pulse_wait(t: Duration, still: bool) -> Duration {
    let step = if still { DOTS } else { PULSE }.as_millis() as u64;
    let left = step - t.as_millis() as u64 % step;
    Duration::from_millis(if left * 2 < step { left + step } else { left })
}

impl Backplane {
    /// Every control drawn (the e2e inventory, G4): the sidebar's, the root's, then the rows'.
    pub fn all_controls(&self) -> impl Iterator<Item = &CtlEntry> { self.screens.parts.side_ctl.iter().chain(&self.screens.parts.crew_ctl).chain(&self.screens.parts.focus_ctl).chain(&self.screens.parts.projects_ctl).chain(&self.controls).chain(&self.screens.parts.rows_ctl) }
}


#[cfg(test)]
mod tests {
    #![cfg(target_os = "linux")] // windows that draw nowhere are the Linux client's
    use crate::{art, part::*, screens::{size_matrix::child, text_bounds::test_app}};
    use serde_json::{json, Value};
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    #[core::prelude::v1::test]
    fn a_working_cats_step_redraws_no_part_but_its_own() {
        let tmp = crate::tmp::dir("cat-step-home");
        let o = child("part::tests::cat_steps_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }

    #[core::prelude::v1::test]
    fn a_picture_let_go_leaves_between_frames_and_every_part_is_drawn_again() {
        let tmp = crate::tmp::dir("let-go-home");
        let o = child("part::tests::a_picture_let_go_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }

    #[core::prelude::v1::test]
    #[ignore = "opens a window: a_picture_let_go_leaves_between_frames_and_every_part_is_drawn_again runs it in a home of its own"]
    fn a_picture_let_go_in_a_window() {
        gpui::enable_headless_windows();
        let token_file = crate::tmp::dir("let-go").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token_file);
                (a.pair, a.usable, a.sidebar_open) = (None, true, true);
                show(&mut a, "idle", cx);
                a
            })).unwrap();
            cx.spawn(async move |cx| {
                let any: AnyWindowHandle = window.into();
                let frame = |cx: &mut AsyncApp| any.update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                for _ in 0..8 { cx.background_executor().timer(art::CAT_STEP).await; frame(cx); }
                let n: Rc<RefCell<HashMap<usize, usize>>> = Default::default();
                let parts = window.update(cx, |a, _, cx| {
                    for (i, (_, p)) in a.screens.parts.views.iter().enumerate() { let n = n.clone(); cx.observe(p, move |_, _, _| *n.borrow_mut().entry(i).or_default() += 1).detach(); }
                    let pic = RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(1, 1))]);
                    a.screens.images.retire(std::sync::Arc::new(pic));
                    // only one part asks for the frame: the others are reused in it
                    let (draw, all) = (a.screens.parts.views[0].0, a.screens.parts.views.len());
                    a.screens.parts.notify(draw, cx); all
                }).unwrap();
                let whole = |cx: &mut AsyncApp| window.update(cx, |a, _, _| a.screens.images.whole_frames()).unwrap();
                let before = whole(cx);
                assert!(parts >= 3, "the sidebar's panes are drawn: {parts}");
                n.borrow_mut().clear();
                frame(cx);
                assert_eq!(window.update(cx, |a, _, _| (a.screens.images.retired(), a.screens.img_poll)).unwrap(), (1, true), "not in the frame: the poll is asked");
                assert!(n.borrow().is_empty(), "the frame asks for no other: {:?}", n.borrow());
                assert_eq!(whole(cx), before, "a frame that reuses parts does not count for the pictures");
                // no picture is on its way, and yet it goes
                cx.background_executor().timer(Duration::from_millis(600)).await;
                assert_eq!(window.update(cx, |a, _, _| (a.screens.images.retired(), a.screens.img_poll)).unwrap(), (0, false), "gone, and the poll over");
                assert!((0..parts).all(|i| n.borrow().get(&i).is_some()), "every part is drawn again: {:?} of {parts}", n.borrow());
                frame(cx);
                assert_eq!(whole(cx), before + 1, "and that frame does");
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }

    /// The hub's picture: ten bots, all in `mood`.
    fn show(a: &mut Backplane, mood: &str, cx: &mut Context<Backplane>) {
        let shown = json!({"bots": (0..10).map(|i| json!({"id": format!("b{i}"), "name": format!("Bot {i}"), "mood": mood, "look": i, "uber": i == 0})).collect::<Vec<_>>()});
        a.receive(crate::hub::Event::Picture(json!({"shown": shown}), Default::default()), cx);
    }

    #[core::prelude::v1::test]
    fn a_letter_the_hub_took_redraws_nothing() {
        let tmp = crate::tmp::dir("letter-home");
        let o = child("part::tests::a_letter_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }

    #[core::prelude::v1::test]
    #[ignore = "opens a window: a_letter_the_hub_took_redraws_nothing runs it in a home of its own"]
    fn a_letter_in_a_window() {
        gpui::enable_headless_windows();
        let token_file = crate::tmp::dir("letter").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token_file);
                (a.pair, a.usable, a.sidebar_open) = (None, true, true);
                a
            })).unwrap();
            cx.spawn(async move |cx| {
                let n: Rc<RefCell<usize>> = Default::default();
                window.update(cx, |_, _, cx| { let n = n.clone(); cx.observe_self(move |_, _| *n.borrow_mut() += 1).detach(); }).unwrap();
                let picture = |cx: &mut AsyncApp, skills: Value| window.update(cx, |a, _, cx| {
                    let shown = json!({"thread": {"id": "t1", "draft": "", "draftCaret": 0, "skills": skills, "entries": []}});
                    a.receive(crate::hub::Event::Picture(json!({"shown": shown}), Default::default()), cx);
                }).unwrap();
                // (redraws asked for, the picture's draft and caret, whether the shown data counts as new)
                let letter = |cx: &mut AsyncApp, thread: &str, draft: &str, caret: Value| {
                    *n.borrow_mut() = 0;
                    let epoch = window.update(cx, |a, _, _| a.ui_epoch).unwrap();
                    window.update(cx, |a, _, cx| a.receive(crate::hub::Event::DraftSeen(crate::delta::DraftSeen { thread: json!(thread), draft: json!(draft), caret }, Default::default()), cx)).unwrap();
                    let t = window.update(cx, |a, _, _| (a.data["thread"]["draft"].clone(), a.data["thread"].get("draftCaret").cloned(), a.ui_epoch != epoch)).unwrap();
                    (*n.borrow(), t.0, t.1, t.2)
                };
                picture(cx, json!([]));
                assert_eq!(letter(cx, "t1", "h", Value::Null), (0, json!("h"), None, false));
                assert_eq!(letter(cx, "t1", "he", json!(1)), (0, json!("he"), Some(json!(1)), false));
                assert_eq!(letter(cx, "t2", "other", Value::Null), (0, json!("he"), Some(json!(1)), false), "another thread's draft is not this one's");
                // popup rows are drawn only while they fit the box: they are looked at again
                picture(cx, json!([{"name": "/btw"}]));
                assert_eq!(letter(cx, "t1", "/", Value::Null), (1, json!("/"), None, false));
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }

    #[core::prelude::v1::test]
    #[ignore = "opens a window: a_working_cats_step_redraws_no_part_but_its_own runs it in a home of its own"]
    fn cat_steps_in_a_window() {
        gpui::enable_headless_windows();
        let token_file = crate::tmp::dir("cat-step").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token_file);
                (a.pair, a.usable, a.sidebar_open) = (None, true, true);
                show(&mut a, "work", cx);
                a
            })).unwrap();
            cx.spawn(async move |cx| {
                let any: AnyWindowHandle = window.into(); // by its typed handle the root is taken, and a frame draws it
                let frame = |cx: &mut AsyncApp| any.update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                // what starting asks for (a hub to look for, say) is over before anything is counted
                for _ in 0..8 { cx.background_executor().timer(art::CAT_STEP).await; frame(cx); }
                let n: Rc<RefCell<HashMap<&str, usize>>> = Default::default();
                window.update(cx, |a, _, cx| {
                    let count = |k: &'static str| { let n = n.clone(); move || *n.borrow_mut().entry(k).or_default() += 1 };
                    let c = count("root"); cx.observe_self(move |_, _| c()).detach();
                    for (_, p) in &a.screens.parts.views { let c = count("parts"); cx.observe(p, move |_, _, _| c()).detach(); }
                    assert!(a.screens.parts.views.len() >= 3, "the sidebar's panes are drawn: {}", a.screens.parts.views.len());
                    if let Some(bub) = a.screens.top_bounces.get("top:b0") { let c = count("cat"); cx.observe(bub, move |_, _, _| c()).detach(); }
                    if let Some(last) = a.screens.crew_bounces.get("tab:b9") { let c = count("far"); cx.observe(last, move |_, _, _| c()).detach(); }
                }).unwrap();
                for _ in 0..12 { cx.background_executor().timer(art::CAT_STEP + Duration::from_millis(10)).await; frame(cx); }
                let of = |k: &str| n.borrow().get(k).copied().unwrap_or(0);
                assert!(of("root") <= 2 && of("parts") <= 2 * 8, "a cat's step asks the root, and so every part, to redraw: {:?}", n.borrow());
                assert!(of("cat") >= 6, "the cat goes on stepping: {:?}", n.borrow());
                assert_eq!(of("far"), 0, "a cat scrolled out of the Crew pane asks for no frame");
                // to a question and back, then to rest: hops from now, the window's clock, no view
                let mut mood = |m: &str| { window.update(cx, |a, _, cx| { show(a, m, cx); cx.notify(); }).unwrap(); frame(cx);
                    window.update(cx, |a, _, cx| (a.started, a.screens.top_bounces.get("top:b0").map(|v| (v.read(cx).started, v.read(cx).moves())))).unwrap() };
                let (app, cat) = mood("wait"); assert!(cat.is_some_and(|(s, moves)| s > app && moves), "hops from the question on");
                let (app, cat) = mood("work"); assert_eq!(cat, Some((app, true)), "at work it keeps the window's clock");
                assert_eq!(mood("idle").1, None, "at rest it has no view and asks for no frame");
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }
}
