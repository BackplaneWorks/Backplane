//! The list of the thread, the boards and the rooms (the vendored gpui's `list`): under the wheel it moves as far as it is turned,
//! and one that is not full starts at the top where it is asked to.
//! Tests only: gpui's own tests are not part of the gate.
#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use gpui::{*, prelude::*};
    use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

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

    /// Rows of these heights in a pane of 100 px with 4 above and below, and where each was drawn last
    struct Few(ListState, Rc<RefCell<Vec<f32>>>, Rc<RefCell<BTreeMap<usize, Bounds<Pixels>>>>);
    impl Render for Few {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (heights, seen) = (self.1.clone(), self.2.clone());
            list(self.0.clone(), move |ix, _, _| {
                let seen = seen.clone();
                canvas(move |bounds, _, _| { seen.borrow_mut().insert(ix, bounds); }, |_, _, _, _| {}).w_full().h(px(heights.borrow()[ix])).into_any_element()
            }).w(px(100.)).h(px(100.)).py(px(4.))
        }
    }

    #[test]
    fn a_short_list_starts_at_the_top_where_asked_and_still_follows_its_end() {
        let tmp = crate::tmp::dir("list-short");
        let o = crate::screens::size_matrix::child("list_wheel::tests::short_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    #[ignore = "run by a_short_list_starts_at_the_top_where_asked_and_still_follows_its_end in a home of its own"]
    fn short_in_a_window() {
        enable_headless_windows();
        Application::headless().run(|cx| {
            for flag in [true, false] {
                let state = ListState::new(3, ListAlignment::Bottom, px(100.));
                let state = if flag { state.short_at_top() } else { state };
                let (heights, seen) = (Rc::new(RefCell::new(vec![20.; 3])), Rc::new(RefCell::new(BTreeMap::new())));
                let view = Few(state.clone(), heights.clone(), seen.clone());
                let window = cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| view)).unwrap();
                cx.update_window(window.into(), |_, window, cx| {
                    // the first row's top and the last one's end
                    let draw = |window: &mut Window, cx: &mut App| {
                        seen.borrow_mut().clear();
                        window.refresh(); window.draw(cx).clear();
                        let seen = seen.borrow();
                        (f32::from(seen.values().next().unwrap().top()), f32::from(seen.values().last().unwrap().bottom()))
                    };

                    // three rows of 20
                    let short = if flag { (4., 64.) } else { (36., 96.) };
                    assert_eq!(draw(window, cx), short, "asked: {flag}");

                    // the wheel does not move them, up or down, and the end is still followed
                    for y in [30., -30.] {
                        window.dispatch_event(wheel(pixels(y)), cx);
                        assert_eq!(draw(window, cx), short, "asked: {flag}, wheel {y}");
                        assert_eq!(state.logical_scroll_top().item_ix, 3, "asked: {flag}, wheel {y}");
                    }

                    // one more row, then more than fit: the last one stands at the bottom edge
                    heights.borrow_mut().push(20.); state.splice(3..3, 1);
                    assert_eq!(draw(window, cx), if flag { (4., 84.) } else { (16., 96.) }, "asked: {flag}");
                    heights.borrow_mut().extend([20., 20.]); state.splice(4..4, 2);
                    assert_eq!(draw(window, cx).1, 96., "asked: {flag}, full");

                    // the last row grows: its end stays at the edge
                    heights.borrow_mut()[5] = 35.; state.splice(5..6, 1);
                    assert_eq!(draw(window, cx).1, 96., "asked: {flag}, grown");
                }).unwrap();
            }
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
}
