//! What reaches the screen after an input (vendor/gpui `src/window.rs`, `on_request_frame`): a real graphics card presents the same picture
//! again for a second, so a variable-rate display does not slow down; a renderer on the processor, a screen with a fixed rate, and Linux (where
//! a repeat can block the app) get only what changed. A picture that did not reach the screen is presented again.
#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use gpui::*;
    use std::time::Duration;

    struct Label(&'static str);
    impl Render for Label {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div().child(self.0) }
    }

    #[test]
    #[ignore = "run by a_software_renderer_presents_only_what_changed, in a process of its own"]
    fn presents() {
        gpui::enable_headless_windows();
        Application::headless().run(|cx| {
            cx.spawn(async move |cx| {
                let mut bad = Vec::new();
                let mut is = |what: &str, got: usize, want: usize| if got != want { bad.push(format!("{what}: {got} presents, not {want}")) };
                for (on, software, fixed) in [("graphics card", false, None), ("software", true, None), ("fixed rate", false, Some(Repeats::Never)), ("after fast input", false, Some(Repeats::AfterFastInput))] {
                    let window = cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Label("one"))).unwrap()).unwrap();
                    let screen = HeadlessScreen::last().unwrap();
                    screen.set_software(software);
                    screen.set_repeats(fixed);
                    let input = |cx: &mut AsyncApp| {
                        let moved = MouseMoveEvent { position: point(px(500.), px(500.)), pressed_button: None, modifiers: Modifiers::default() };
                        window.update(cx, |_, w, cx| { w.dispatch_event(PlatformInput::MouseMove(moved), cx); }).unwrap();
                    };
                    // on Linux a repeat can hold the event loop for a whole frame, so there it is left out for a graphics card too
                    let repeated = |n: usize| if software || fixed.is_some() || cfg!(target_os = "linux") { 0 } else { n };
                    screen.refresh(1, false);   // the window's first picture
                    input(cx);
                    is(&format!("{on}, an input that changed nothing"), screen.refresh(20, false), repeated(20));
                    input(cx);
                    window.update(cx, |v, _, cx| { v.0 = "two"; cx.notify(); }).unwrap();
                    is(&format!("{on}, the refresh after a change"), screen.refresh(1, false), 1);
                    is(&format!("{on}, the refreshes after that"), screen.refresh(19, false), repeated(19));
                    is(&format!("{on}, uncovered"), screen.refresh(1, true), 1);
                    cx.background_executor().timer(Duration::from_millis(1100)).await;
                    is(&format!("{on}, a second later"), screen.refresh(20, false), 0);
                    // seven inputs at once that change nothing, then seven that each change the window (as dragging does)
                    for _ in 0..7 { input(cx); }
                    is(&format!("{on}, fast inputs that changed nothing"), screen.refresh(20, false), repeated(20));
                    for _ in 0..7 { window.update(cx, |_, w, _| w.refresh()).unwrap(); input(cx); }
                    is(&format!("{on}, the change by fast inputs"), screen.refresh(1, false), 1);
                    is(&format!("{on}, the refreshes after fast inputs"), screen.refresh(20, false), repeated(20));
                    cx.background_executor().timer(Duration::from_millis(1100)).await;
                    is(&format!("{on}, a second after fast inputs"), screen.refresh(20, false), 0);
                    let mut change = |cx: &mut AsyncApp| window.update(cx, |_, _, cx| cx.notify()).unwrap();
                    // the last picture is lost, and nothing changes after it
                    screen.set_failing(true);
                    change(cx);
                    let drawn = screen.draws();
                    is(&format!("{on}, a screen that takes no pictures"), screen.refresh(200, false), 0);
                    // at refresh 1, 2, 4, 8, 16, 32, 64, 128 and 192, not at each of the 200
                    is(&format!("{on}, tries on that screen"), screen.draws() - drawn, 9);
                    screen.set_failing(false);
                    is(&format!("{on}, the lost picture"), screen.refresh(64, false), 1);
                    // the card reports the loss after the picture was given to it
                    change(cx);
                    is(&format!("{on}, a picture"), screen.refresh(1, false), 1);
                    screen.lose_last();
                    is(&format!("{on}, the same picture after the card lost it"), screen.refresh(20, false), 1);
                    window.update(cx, |_, w, _| w.remove_window()).unwrap();
                }
                if !bad.is_empty() { eprintln!("{}", bad.join("\n")); std::process::exit(1) }
                eprintln!("presents counted");
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
    }

    #[test]
    fn inputs_are_fast_from_six_in_100_ms_and_for_a_second() {
        let t = std::time::Instant::now(); let ms = |n: u64| t + Duration::from_millis(n);
        let last_fast = |every: u64, n: u64| { let mut r = InputRate::default(); for i in 0..n { r.input(ms(i * every)); } (r.is_fast(ms((n - 1) * every)), r) };
        assert!(!last_fast(16, 5).0, "five are not enough");
        let (fast, r) = last_fast(16, 6);
        assert!(fast && r.is_fast(ms(80 + 999)) && !r.is_fast(ms(80 + 1000)), "held for one second after the last one");
        assert!(last_fast(20, 60).0 && !last_fast(21, 60).0, "six within 100 ms, not five");
        assert!(!last_fast(81, 60).0, "typing 12 keys a second"); assert!(!last_fast(33, 60).0, "a held key, 30 a second");
        // slow inputs do not lengthen it
        let (_, mut r) = last_fast(16, 6); for i in 1..10 { r.input(ms(80 + i * 200)); }
        assert!(!r.is_fast(ms(80 + 1001)));
    }

    #[test]
    fn repeats_follow_the_screen_and_the_inputs() {
        // (the window above is Linux's, where nothing repeats: this is what it asks on a Mac)
        for (r, slow, fast) in [(Repeats::Never, false, false), (Repeats::AfterFastInput, false, true), (Repeats::AfterEveryInput, true, true)] {
            assert_eq!((r.now(|| false), r.now(|| true)), (slow, fast), "{r:?}");
        }
    }

    #[test]
    fn a_fast_fixed_screen_repeats_after_fast_input_and_a_varying_one_only_when_asked() {
        let hz = |f: f64| 1. / f;
        for asked in [false, true] {
            assert_eq!(screen_repeats(60, hz(60.), hz(60.), asked), Repeats::Never);
            for f in [75., 120., 143.98, 240.] { assert_eq!(screen_repeats(f64::ceil(f) as i64, hz(f), hz(f), asked), Repeats::AfterFastInput, "fixed {f}"); }
            let varying = if asked { Repeats::AfterFastInput } else { Repeats::AfterEveryInput };
            for (fps, a, b) in [(120, hz(120.), hz(24.)), (144, hz(144.), hz(48.)), (60, hz(60.), hz(48.)), (120, hz(120.), hz(119.))] { assert_eq!(screen_repeats(fps, a, b, asked), varying, "varying {fps} {a} {b}"); }
            for (fps, a, b) in [(0, hz(120.), hz(120.)), (60, 0., 0.), (120, 0., 0.), (120, f64::NAN, f64::NAN), (120, hz(120.), f64::INFINITY), (120, hz(24.), hz(120.))] {
                assert_eq!(screen_repeats(fps, a, b, asked), Repeats::AfterEveryInput, "unknown {fps} {a} {b}");
            }
        }
    }

    #[test]
    fn only_a_screen_known_to_keep_one_slow_rate_is_fixed() {
        let hz = |f: f64| 1. / f;
        assert!(screen_rate_is_fixed(60, hz(60.), hz(60.)));
        assert!(screen_rate_is_fixed(60, hz(59.94), hz(59.94)));
        assert!(screen_rate_is_fixed(30, hz(30.), hz(30.)));
        assert!(!screen_rate_is_fixed(120, hz(120.), hz(24.)), "a MacBook's own screen");
        assert!(!screen_rate_is_fixed(120, hz(120.), hz(120.)), "fixed, but fast");
        assert!(!screen_rate_is_fixed(60, hz(60.), hz(48.)), "slow, but variable");
        for (fps, a, b) in [(0, hz(60.), hz(60.)), (60, 0., 0.), (60, f64::NAN, f64::NAN), (60, hz(60.), f64::INFINITY), (60, f64::INFINITY, f64::INFINITY)] {
            assert!(!screen_rate_is_fixed(fps, a, b), "unknown: {fps} {a} {b}");
        }
    }

    #[test]
    fn a_software_renderer_presents_only_what_changed() {
        let o = crate::screens::size_matrix::child("screens::present_repeat::tests::presents", &crate::tmp::dir("present-repeat")).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success() && err.contains("presents counted"), "{err}");
    }
}
