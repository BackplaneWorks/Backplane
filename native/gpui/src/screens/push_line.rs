//! The red line a refused Push leaves on a project's page, in the app's real window (one that draws nowhere): the Push button is pressed with the
//! pointer, the hub's answers come in any order, and only a push of the same project that goes through takes its refusal away.
#[cfg(test)]
mod tests {
    use crate::{Backplane, art, hub::{Command, Event}, screens::{size_matrix::child, text_bounds::test_app}};
    use core::prelude::v1::test;
    use gpui::*;
    use serde_json::{Value, json};

    const SILENT: &str = "This project's folder does not answer: /drive/a. Is its drive connected?";
    /// The same words for every project.
    const NOWHERE: &str = "main has no upstream to push to";
    const OTHER: &str = "Something else went wrong";

    /// A push that went out, and how its answer finds the window: by a word every push shares, or by a number of its own.
    enum Sent { Word(&'static str), Number(u64) }
    struct Rig { window: WindowHandle<Backplane>, rx: tokio::sync::mpsc::Receiver<Command> }
    impl Rig {
        fn receive(&self, cx: &mut App, e: Event) { self.window.update(cx, |a, _, cx| a.receive(e, cx)).unwrap() }
        /// What the hub shows: both projects, a thread under them.
        fn picture(&self, cx: &mut App) {
            self.receive(cx, Event::Picture(json!({"shown": {"thread": {"id": "t1", "entries": []}, "projects": [{"id": "h|pA", "title": "Alpha", "threads": []}, {"id": "h|pB", "title": "Beta", "threads": []}]}}), Default::default()));
        }
        /// Answers the pages' own reads (each project has a commit to push) and gives back the pushes that went out: (project, how it is answered).
        fn sent(&mut self, cx: &mut App) -> Vec<(String, Sent)> {
            let mut out = vec![];
            while let Ok(c) = self.rx.try_recv() { match c {
                Command::Rpc(m, p, tag) if m == "project.push" => out.push((p.0["project"].as_str().unwrap().to_string(), Sent::Word(tag))),
                Command::Ask(m, p, tag) if m == "project.push" => out.push((p["project"].as_str().unwrap().to_string(), Sent::Number(tag))),
                Command::Ask(m, _, tag) if m == "fab.look" => self.receive(cx, Event::Answer(tag, json!({"ok": true, "result": {"unpushed": {"count": 1, "upstream": "origin/main"}}}))),
                _ => {}
            } }
            out
        }
        /// Opens the project's page, as a click on its name does. Nothing is pushed by it.
        fn open(&mut self, cx: &mut App, pid: &str) {
            self.window.update(cx, |a, _, cx| a.open_project(pid.into(), cx)).unwrap();
            assert!(self.sent(cx).is_empty(), "opening a page pushes nothing");
        }
        fn frame(&self, cx: &mut App) -> Vec<Value> {
            for _ in 0..2 { AnyWindowHandle::from(self.window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap(); }
            let f: Value = serde_json::from_str(&gpui::audit::take()).unwrap(); f["recs"].as_array().unwrap().clone()
        }
        /// The pointer on the page's Push: one push goes out, of that project.
        fn press(&mut self, cx: &mut App, pid: &str) -> Sent {
            self.open(cx, pid);
            let recs = self.frame(cx); let b = &recs.iter().find(|r| r["id"] == "page-push").expect("the page has no Push")["b"];
            let n = |i: usize| b[i].as_f64().unwrap() as f32; let spot = point(px(n(0) + n(2) / 2.), px(n(1) + n(3) / 2.));
            AnyWindowHandle::from(self.window).update(cx, |_, w, cx| {
                w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: spot, pressed_button: None, modifiers: Default::default() }), cx);
                w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: spot, modifiers: Default::default(), click_count: 1, first_mouse: false }), cx);
                w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: spot, modifiers: Default::default(), click_count: 1 }), cx);
            }).unwrap();
            let mut s = self.sent(cx); assert_eq!(s.len(), 1, "one press, one push"); let (project, by) = s.remove(0);
            assert_eq!(project, pid); by
        }
        /// The hub's answer to one push: through (`Ok`), or refused with these words. An answer pushes nothing.
        fn answer(&mut self, cx: &mut App, push: Sent, how: Result<(), &str>) {
            self.receive(cx, match (push, how) {
                (Sent::Word(tag), how) => Event::Rpc(tag, how.is_ok(), how.err().unwrap_or("").into()),
                (Sent::Number(tag), Ok(())) => Event::Answer(tag, json!({"ok": true, "result": {"pushed": "origin/main", "unpushed": 0}})),
                (Sent::Number(tag), Err(why)) => Event::Answer(tag, json!({"ok": false, "error": why})),
            });
            assert!(self.sent(cx).is_empty(), "an answer pushes nothing");
        }
        fn line(&self, cx: &mut App) -> String { self.window.update(cx, |a, _, _| a.error.clone()).unwrap() }
        /// Whether these words are in the window (the record of a frame holds a text's first 60 letters).
        fn drawn(&self, cx: &mut App, words: &str) -> bool { let head: String = words.chars().take(40).collect(); self.frame(cx).iter().any(|r| r["k"] == "t" && r["s"].as_str().is_some_and(|s| s.contains(&head))) }
    }

    #[test]
    fn a_push_that_goes_through_takes_only_its_own_projects_refusal_away() {
        let o = child("screens::push_line::tests::pushed_in_a_window", &crate::tmp::dir("push-line-home")).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    #[ignore = "opens a window: a_push_that_goes_through_takes_only_its_own_projects_refusal_away runs it in a home of its own"]
    fn pushed_in_a_window() {
        gpui::enable_headless_windows(); gpui::audit::enable();
        let token = crate::tmp::dir("push-line").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let (tx, rx) = tokio::sync::mpsc::channel(256);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token); (a.pair, a.usable, a.tx) = (None, true, tx); a
            })).unwrap();
            let mut r = Rig { window, rx }; r.picture(cx); r.open(cx, "pA"); assert_eq!(r.line(cx), "");

            // refused: said, and still said when the drive is back and the page is opened again; neither pushes
            let a = r.press(cx, "pA"); r.answer(cx, a, Err(SILENT)); assert!(r.drawn(cx, SILENT), "the refusal is drawn");
            r.picture(cx); r.open(cx, "pB"); r.open(cx, "pA"); assert_eq!(r.line(cx), SILENT, "only a push takes it away");
            // the next press goes through: its refusal is over
            let a = r.press(cx, "pA"); r.answer(cx, a, Ok(()));
            assert_eq!(r.line(cx), "", "a push that went through leaves its project's old refusal on show");
            assert!(!r.drawn(cx, SILENT), "nor is it drawn");

            // two projects under way, answered the other way round: B's push says nothing of A's
            let a = r.press(cx, "pA"); let b = r.press(cx, "pB");
            r.answer(cx, a, Err(SILENT)); r.answer(cx, b, Ok(())); assert_eq!(r.line(cx), SILENT, "B's push took A's refusal away");
            let a = r.press(cx, "pA"); r.answer(cx, a, Ok(())); assert_eq!(r.line(cx), "");

            // the same words for both: the line is the last one refused's
            let a = r.press(cx, "pA"); r.answer(cx, a, Err(NOWHERE)); let b = r.press(cx, "pB"); r.answer(cx, b, Ok(()));
            assert_eq!(r.line(cx), NOWHERE, "B's push took A's refusal away, by its words");
            let b = r.press(cx, "pB"); r.answer(cx, b, Err(NOWHERE)); let a = r.press(cx, "pA"); r.answer(cx, a, Ok(()));
            assert_eq!(r.line(cx), NOWHERE, "A's push took B's refusal away, by its words");
            let b = r.press(cx, "pB"); r.answer(cx, b, Ok(())); assert_eq!(r.line(cx), "");

            // a second refusal takes the first one's place, and goes the same way
            let a = r.press(cx, "pA"); r.answer(cx, a, Err(SILENT)); let a = r.press(cx, "pA"); r.answer(cx, a, Err(NOWHERE));
            assert_eq!(r.line(cx), NOWHERE); let a = r.press(cx, "pA"); r.answer(cx, a, Ok(())); assert_eq!(r.line(cx), "");

            // a newer error of something else stays, also one that says the same words
            for other in [OTHER, SILENT] {
                let a = r.press(cx, "pA"); r.answer(cx, a, Err(SILENT)); r.receive(cx, Event::Refused(other.into()));
                let a = r.press(cx, "pA"); r.answer(cx, a, Ok(())); assert_eq!(r.line(cx), other, "a push took another error away");
            }

            // a push that waits is still known by its project after its page was opened many times over
            let a = r.press(cx, "pA"); for _ in 0..20 { r.window.update(cx, |a, _, cx| a.open_project("pA".into(), cx)).unwrap(); }
            r.answer(cx, a, Err(NOWHERE)); assert_eq!(r.line(cx), NOWHERE, "the refusal of a push that waited is lost");
            let a = r.press(cx, "pA"); r.answer(cx, a, Ok(())); assert_eq!(r.line(cx), "");
            std::process::exit(0);
        });
    }
}
