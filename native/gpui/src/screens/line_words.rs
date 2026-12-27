//! What a broken line to the hub means for the changes made meanwhile, in one line: beside the title of Settings, and for one that was given up also
//! over the message box while Settings is shut. Said once for each time the line is lost, and gone again by itself.
use crate::{Backplane, i18n::t};
use gpui::*;
use std::time::Duration;

/// How long it stands once the hub is back.
const STANDS: Duration = Duration::from_secs(20);
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Said { /** given up, and surely not with the hub */ NotSent, /** on the line when it broke */ Unanswered }
impl Said { pub fn text(self) -> String { match self { Said::NotSent => t("gpui.line.not.sent"), Said::Unanswered => t("gpui.line.unanswered") } } }
#[derive(Default)]
pub struct LineWords { now: Option<Said>, /** said since the line was lost */ before: Vec<Said>, /** which saying the timer is for */ nth: u64, /** the line put over the message box */ note: String }
impl LineWords {
    /// None: it was said already for this loss. Some: which saying this is.
    fn say(&mut self, what: Said) -> Option<u64> {
        if self.before.contains(&what) { return None }
        self.before.push(what); self.nth += 1;
        // what is surely lost is not hidden by what may be
        if self.now != Some(Said::NotSent) { self.now = Some(what); }
        Some(self.nth)
    }
    /// The hub is there again: the next loss is a new one.
    pub fn back(&mut self) { self.before.clear(); }
    /// The time of the `nth` saying is over. True: nothing newer was said, and it is gone.
    fn over(&mut self, nth: u64) -> bool { let last = nth == self.nth; if last { self.now = None; } last }
    /// The line beside the title of Settings. `away`: there is no line to the hub, for longer than a blink.
    pub fn line(&self, away: bool) -> Option<String> { self.now.map(Said::text).or_else(|| away.then(|| t("gpui.line.offline"))) }
}
/// There is no line to the hub, for longer than a blink.
pub fn away(this: &Backplane) -> bool { this.status != "Connected" && !crate::reconnect::quiet(this.lost, std::time::Instant::now()) } // i18n-ok: protocol status
pub fn say(this: &mut Backplane, what: Said, cx: &mut Context<Backplane>) {
    let open = super::settings::is_open(this);
    // one that may be saved is worth a line only where changes are looked at
    if what == Said::Unanswered && !open { return }
    let Some(nth) = this.screens.line_words.say(what) else { return };
    if !open && this.note.is_empty() { this.note = what.text(); this.screens.line_words.note = this.note.clone(); }
    cx.spawn(async move |me, cx| loop {
        cx.background_executor().timer(STANDS).await;
        let again = me.update(cx, |this, cx| {
            if this.status != "Connected" && this.screens.line_words.nth == nth { return true } // i18n-ok: protocol status
            if this.screens.line_words.over(nth) { let note = std::mem::take(&mut this.screens.line_words.note); if !note.is_empty() && this.note == note { this.note.clear(); } cx.notify(); }
            false
        });
        if !matches!(again, Ok(true)) { break }
    }).detach();
    cx.notify();
}

#[cfg(test)] mod tests {
    use super::*; use core::prelude::v1::test;
    #[test] fn each_loss_is_said_once_and_goes_by_itself() {
        let mut w = LineWords::default();
        assert_eq!((w.line(false), w.line(true)), (None, Some(t("gpui.line.offline"))));
        let first = w.say(Said::Unanswered).unwrap(); assert_eq!(w.line(true), Some(Said::Unanswered.text()), "the loss is said before the wait"); // i18n-ok: test
        assert!(w.say(Said::Unanswered).is_none(), "not once more for each press"); // i18n-ok: test
        let second = w.say(Said::NotSent).unwrap(); assert_eq!(w.line(true), Some(Said::NotSent.text()));
        assert!(!w.over(first), "the first one's time does not end the second"); assert!(w.over(second)); assert_eq!(w.line(false), None); // i18n-ok: test
        assert!(w.say(Said::NotSent).is_none()); w.back(); assert!(w.say(Said::NotSent).is_some(), "lost again: said again"); // i18n-ok: test
    }
}

/// In the app's real window, one that draws nowhere.
#[cfg(all(test, target_os = "linux"))] mod window_tests {
    use super::*; use core::prelude::v1::test;
    use crate::{art, hub::Event, reconnect::QUIET, screens::{size_matrix::child, text_bounds::test_app}};
    use serde_json::{Value, json};

    #[test] fn settings_says_what_becomes_of_a_change() {
        let o = child("screens::line_words::window_tests::said_in_a_window", &crate::tmp::dir("line-words-home")).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
    #[test]
    #[ignore = "opens a window: settings_says_what_becomes_of_a_change runs it in a home of its own"] // i18n-ok: test
    fn said_in_a_window() {
        gpui::enable_headless_windows(); gpui::audit::enable();
        let token = crate::tmp::dir("line-words").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(1200.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| { let mut a = test_app(w, cx, token); (a.pair, a.usable) = (None, true); a })).unwrap();
            let shown = |settings: Value| Event::Picture(json!({"shown": {"thread": {"id": "t1", "entries": []}, "settings": settings}}), Default::default());
            let page = json!({"rows": [{"label": "Voice & Audio", "note": "", "pageId": "voice", "buttons": [{"label": "‹ Settings", "action": "settings-page", "value": "", "on": false}]}, {"label": "A row", "note": "A note."}]}); // i18n-ok: test
            let tell = |cx: &mut App, e: Event| window.update(cx, |a, _, cx| a.receive(e, cx)).unwrap();
            // the line was lost some time ago, not in this blink
            let long_ago = |cx: &mut App| window.update(cx, |a, _, _| { assert!(a.lost.is_some()); a.lost = std::time::Instant::now().checked_sub(QUIET); }).unwrap();
            let drawn = |cx: &mut App, words: &str| -> bool {
                for _ in 0..2 { AnyWindowHandle::from(window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap(); }
                let f: Value = serde_json::from_str(&gpui::audit::take()).unwrap();
                f["recs"].as_array().unwrap().iter().any(|r| r["k"] == "t" && r["s"].as_str().is_some_and(|s| s.contains(words)))
            };
            let (off, maybe, given_up) = (t("gpui.line.offline"), Said::Unanswered.text(), Said::NotSent.text());
            tell(cx, Event::Status("Connected".into())); tell(cx, shown(page.clone())); // i18n-ok: test
            assert!(drawn(cx, "A row") && !drawn(cx, &off), "nothing to say while there is a line"); // i18n-ok: test
            // a blink says nothing; a loss that lasts does
            tell(cx, Event::Error("gone".into())); assert!(!drawn(cx, &off)); long_ago(cx); assert!(drawn(cx, &off));
            tell(cx, Event::Status("Connected".into())); assert!(!drawn(cx, &off), "the line is back"); // i18n-ok: test
            // a change was on the line: that is said, and stands a while after it is back
            tell(cx, Event::Unanswered); tell(cx, Event::Error("gone".into())); long_ago(cx); assert!(drawn(cx, &maybe) && !drawn(cx, &off));
            tell(cx, Event::Status("Connected".into())); assert!(drawn(cx, &maybe)); // i18n-ok: test
            // Settings shut: only a change that is surely lost is worth a line, and it is over the message box
            tell(cx, shown(Value::Null)); tell(cx, Event::NotSent); assert!(drawn(cx, &given_up));
            std::process::exit(0);
        });
    }
}
