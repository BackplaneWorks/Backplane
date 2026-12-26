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
                for (on, software, fixed) in [("graphics card", false, false), ("software", true, false), ("fixed rate", false, true)] {
                    let window = cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Label("one"))).unwrap()).unwrap();
                    let screen = HeadlessScreen::last().unwrap();
                    screen.set_software(software);
                    screen.set_fixed_rate(fixed);
                    let input = |cx: &mut AsyncApp| {
                        let moved = MouseMoveEvent { position: point(px(500.), px(500.)), pressed_button: None, modifiers: Modifiers::default() };
                        window.update(cx, |_, w, cx| { w.dispatch_event(PlatformInput::MouseMove(moved), cx); }).unwrap();
                    };
                    // on Linux a repeat can hold the event loop for a whole frame, so there it is left out for a graphics card too
                    let repeated = |n: usize| if software || fixed || cfg!(target_os = "linux") { 0 } else { n };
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
