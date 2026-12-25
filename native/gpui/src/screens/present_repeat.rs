//! What reaches the screen after an input (vendor/gpui `src/window.rs`, `on_request_frame`): a real graphics card presents the same picture
//! again for a second, so a variable-rate display does not slow down; a renderer on the processor presents only what changed.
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
                for software in [false, true] {
                    let on = if software { "software" } else { "graphics card" };
                    let window = cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Label("one"))).unwrap()).unwrap();
                    let screen = HeadlessScreen::last().unwrap();
                    screen.set_software(software);
                    let input = |cx: &mut AsyncApp| {
                        let moved = MouseMoveEvent { position: point(px(500.), px(500.)), pressed_button: None, modifiers: Modifiers::default() };
                        window.update(cx, |_, w, cx| { w.dispatch_event(PlatformInput::MouseMove(moved), cx); }).unwrap();
                    };
                    let repeated = |n: usize| if software { 0 } else { n };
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
                    window.update(cx, |_, w, _| w.remove_window()).unwrap();
                }
                if !bad.is_empty() { eprintln!("{}", bad.join("\n")); std::process::exit(1) }
                eprintln!("presents counted");
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
    }

    #[test]
    fn a_software_renderer_presents_only_what_changed() {
        let o = crate::screens::size_matrix::child("screens::present_repeat::tests::presents", &crate::tmp::dir("present-repeat")).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success() && err.contains("presents counted"), "{err}");
    }
}
