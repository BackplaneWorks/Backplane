//! The list of the thread, the boards and the rooms (the vendored gpui's `list`) under the wheel: it moves as far as it is turned.
//! Tests only: gpui's own tests are not part of the gate.
#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use gpui::{*, prelude::*};

    /// 30 rows of 40 px in a pane of 200 px: the end is at 1000.
    struct Rows(ListState);
    impl Render for Rows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            list(self.0.clone(), |_, _, _| div().h(px(40.)).w_full().into_any()).w(px(200.)).h(px(200.))
        }
    }
    fn wheel(delta: ScrollDelta) -> PlatformInput { PlatformInput::ScrollWheel(ScrollWheelEvent { position: point(px(50.), px(50.)), delta, ..Default::default() }) }
    fn pixels(y: f32) -> ScrollDelta { ScrollDelta::Pixels(point(px(0.), px(y))) }
    fn lines(y: f32) -> ScrollDelta { ScrollDelta::Lines(point(0., y)) }

    #[test]
    fn the_wheel_moves_the_list_as_far_as_it_is_turned_however_many_events_a_frame_has() {
        let tmp = crate::tmp::dir("list-wheel");
        let o = crate::screens::size_matrix::child("list_wheel::tests::in_a_window", &tmp).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    #[ignore = "run by the_wheel_moves_the_list_as_far_as_it_is_turned_however_many_events_a_frame_has in a home of its own"]
    fn in_a_window() {
        enable_headless_windows();
        Application::headless().run(|cx| {
            let state = ListState::new(30, ListAlignment::Bottom, px(2000.));
            let rows = state.clone();
            let window = cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Rows(rows))).unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                let from = |window: &mut Window, cx: &mut App, y: f32| {
                    state.scroll_to(ListOffset { item_ix: (y / 40.) as usize, offset_in_item: px(y % 40.) });
                    window.refresh(); window.draw(cx).clear();
                };
                // these events are one frame's: it is drawn after the last of them
                let turn = |window: &mut Window, cx: &mut App, events: &[ScrollDelta]| {
                    for delta in events { window.dispatch_event(wheel(*delta), cx); }
                    window.refresh(); window.draw(cx).clear();
                };
                let at = || { let top = state.logical_scroll_top(); top.item_ix as f32 * 40. + f32::from(top.offset_in_item) };

                // a touchpad's pixels and a wheel's lines (20 px each), up and down: three events in one frame, and one in each of three
                for (event, moves) in [(pixels(-7.5), 7.5), (pixels(7.5), -7.5), (lines(-1.), 20.), (lines(3.), -60.)] {
                    from(window, cx, 500.); turn(window, cx, &[event]); assert_eq!(at(), 500. + moves, "one event of {event:?}");
                    from(window, cx, 500.); turn(window, cx, &[event; 3]); assert_eq!(at(), 500. + 3. * moves, "three of {event:?} in one frame");
                    from(window, cx, 500.); for _ in 0..3 { turn(window, cx, &[event]); } assert_eq!(at(), 500. + 3. * moves, "three of {event:?} in three frames");
                }
                // there and back within a frame
                from(window, cx, 500.); turn(window, cx, &[pixels(-30.), pixels(-30.), pixels(60.)]); assert_eq!(at(), 500.);

                // the end is followed again when the last event reaches it, and not before
                from(window, cx, 960.); turn(window, cx, &[pixels(-15.); 2]); assert_eq!(at(), 990.);
                from(window, cx, 960.); turn(window, cx, &[pixels(-15.); 3]); assert_eq!(state.logical_scroll_top().item_ix, 30);

                // three rows come above the reader between two events of a frame: they stay on their row, moved by both
                from(window, cx, 500.);
                window.dispatch_event(wheel(pixels(-10.)), cx); state.splice(0..0, 3); window.dispatch_event(wheel(pixels(-10.)), cx);
                assert_eq!(at(), 500. + 3. * 40. + 20.);
            }).unwrap();
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
}
