//! The list of the thread, the boards and the rooms (the vendored gpui's `list`): under the wheel it moves as far as it is turned,
//! and one that is not full starts at the top where it is asked to.
//! Tests only: gpui's own tests are not part of the gate.
#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use gpui::*;
    use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

    /// 30 rows of 40 px in a pane of 200 px: the end is at 1000.
    struct Rows(ListState);
    impl Render for Rows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            list(self.0.clone(), |_, _, _| div().h(px(40.)).w_full().into_any()).w(px(200.)).h(px(200.))
        }
    }
    struct Chat(crate::screens::chat::Feed, Option<ListState>);
    impl Render for Chat {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let footer = self.0.footer(cx, false, "to-latest", String::new(), &[], self.1.clone());
            let viewport = match &self.1 {
                Some(l) => list(l.clone(), |_, _, _| div().h(px(40.)).w_full().into_any()).w_full().h(px(200.)).into_any_element(),
                None => div().id("scroll").w_full().h(px(200.)).overflow_y_scroll().track_scroll(&self.0.handle)
                    .child(div().h(px(1200.))).into_any_element(),
            };
            div().flex().flex_col().w(px(200.)).child(viewport).child(footer)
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
            // Press the shared footer once, mid-burst. Include both the virtual
            // timeline and the plain scroll handle used for subagent steps.
            for list in [Some(ListState::new(30, ListAlignment::Bottom, px(2000.))), None] {
                let view = Chat(Default::default(), list.clone());
                let h = view.0.handle.clone();
                let window = cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| view)).unwrap();
                cx.update_window(window.into(), |_, window, cx| {
                    let at = || match &list {
                        Some(l) => -f32::from(l.scroll_px_offset_for_scrollbar().y),
                        None => -f32::from(h.offset().y),
                    };
                    let draw = |window: &mut Window, cx: &mut App| { window.refresh(); window.draw(cx).clear(); };
                    draw(window, cx);
                    for delta in [pixels(25.), lines(1.)] {
                        for _ in 0..8 { window.dispatch_event(wheel(delta), cx); }
                        draw(window, cx);
                        draw(window, cx);
                        assert!(at() < 888.);
                        window.dispatch_event(wheel(delta), cx);
                        let position = point(px(100.), px(216.));
                        window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                            position, button: MouseButton::Left, click_count: 1, ..Default::default()
                        }), cx);
                        assert_eq!(at(), 1000., "first press, virtual: {}", list.is_some());
                        window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                            position, button: MouseButton::Left, click_count: 1, ..Default::default()
                        }), cx);
                        window.dispatch_event(wheel(delta), cx);
                        draw(window, cx);
                        window.dispatch_event(wheel(delta), cx);
                        assert_eq!(at(), 1000.);
                        window.dispatch_event(PlatformInput::ScrollWheel(ScrollWheelEvent {
                            position: point(px(50.), px(50.)), delta, touch_phase: TouchPhase::Started, ..Default::default()
                        }), cx);
                        assert!(at() < 1000.);
                    }
                }).unwrap();
            }
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }

    #[test]
    fn scroll_events_and_row_measurements_preserve_the_live_position() {
        let tmp = crate::tmp::dir("list-live");
        let o = crate::screens::size_matrix::child("list_wheel::tests::live_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    #[ignore = "run by scroll_events_and_row_measurements_preserve_the_live_position in a home of its own"]
    fn live_in_a_window() {
        enable_headless_windows();
        Application::headless().run(|cx| {
            let state = ListState::new(30, ListAlignment::Bottom, px(2000.));
            let rows = state.clone();
            let window = cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Rows(rows))).unwrap();
            let positions = cx.update_window(window.into(), |_, window, cx| {
                let draw = |window: &mut Window, cx: &mut App| { window.refresh(); window.draw(cx).clear(); };
                let at = || -f32::from(state.scroll_px_offset_for_scrollbar().y);
                state.scroll_to(ListOffset { item_ix: 10, offset_in_item: px(0.) });
                draw(window, cx);
                // Reach the end and keep turning, then reverse before the next paint.
                window.dispatch_event(wheel(pixels(-600.)), cx);
                window.dispatch_event(wheel(pixels(-10.)), cx);
                let end = at();
                window.dispatch_event(wheel(pixels(10.)), cx);
                let reversed = at();
                state.scroll_to(ListOffset { item_ix: 30, offset_in_item: px(0.) });
                draw(window, cx);
                state.splice(0..0, 40);
                window.dispatch_event(wheel(pixels(10.)), cx);
                draw(window, cx);
                let after_page = at();
                state.scroll_to(ListOffset { item_ix: 70, offset_in_item: px(0.) });
                state.scroll_by(px(-10.));
                (end, reversed, after_page, at())
            }).unwrap();

            let state = ListState::new(100, ListAlignment::Bottom, px(0.));
            let heights = Rc::new(RefCell::new(vec![40.; 100]));
            let view = Few(state.clone(), heights.clone(), Default::default());
            let window = cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| view)).unwrap();
            let measurements = cx.update_window(window.into(), |_, window, cx| {
                let draw = |window: &mut Window, cx: &mut App| {
                    window.refresh(); window.draw(cx).clear();
                    (-f32::from(state.scroll_px_offset_for_scrollbar().y), f32::from(state.max_offset_for_scrollbar().height))
                };
                draw(window, cx);
                state.scroll_to(ListOffset { item_ix: 50, offset_in_item: px(5.) });
                let before = draw(window, cx);
                // An attachment below the anchor decodes. Only its height changed.
                heights.borrow_mut()[51] += 800.;
                state.splice(51..52, 1);
                let after = draw(window, cx);
                (after.0 - before.0, after.1 - before.1)
            }).unwrap();
            let project = ListState::new(2, ListAlignment::Top, px(0.));
            let heights = Rc::new(RefCell::new(vec![400.; 2]));
            let view = Few(project.clone(), heights.clone(), Default::default());
            let window = cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| view)).unwrap();
            let block_estimate = cx.update_window(window.into(), |_, window, cx| {
                window.refresh(); window.draw(cx).clear();
                let was = project.max_offset_for_scrollbar().height;
                // The project header was all that fit before the README arrived.
                heights.borrow_mut().splice(1..1, vec![40.; 80]);
                project.splice(1..1, 80);
                window.refresh(); window.draw(cx).clear();
                f32::from(project.max_offset_for_scrollbar().height - was) / 80.
            }).unwrap();
            assert_eq!(positions, (1000., 990., 2590., 2590.), "measurements {measurements:?}, project estimate {block_estimate}");
            assert!(measurements.0.abs() < 0.01 && (measurements.1 - 800.).abs() < 0.01, "{measurements:?}");
            assert_eq!(block_estimate, 84.);
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }

    #[test]
    fn scroll_refresh_uses_the_current_place_instead_of_the_last_visit() {
        let tmp = crate::tmp::dir("list-refresh");
        let o = crate::screens::size_matrix::child("list_wheel::tests::refresh_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    #[ignore = "run by scroll_refresh_uses_the_current_place_instead_of_the_last_visit in a home of its own"]
    fn refresh_in_a_window() {
        use serde_json::json;
        enable_headless_windows();
        let token = crate::tmp::dir("refresh").join("unused");
        Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            cx.open_window(WindowOptions::default(), move |w, cx| cx.new(|cx| {
                let mut app = crate::screens::text_bounds::test_app(w, cx, token);
                app.screens.offsets.insert("thread".into(), ("stale".into(), 43.));
                let prev = json!({"id":"thread","entries":[{"id":"reading"}]});
                let fresh = json!({"id":"thread","entries":[{"id":"new"}]});
                let page = json!({"older":"page","hasMore":true});
                app.timeline.reset(1);
                app.data = json!({"thread":fresh});
                app.timeline_picture(prev.clone(), &page);
                assert_eq!(app.screens.seeking, None, "Latest must not restore a stale place");
                app.timeline.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(17.) });
                app.data = json!({"thread":fresh});
                app.screens.pages_read.insert("page".into());
                app.timeline_picture(prev, &page);
                assert_eq!(app.data["thread"]["historyOlder"], "page");
                assert_eq!(app.screens.seeking, Some(("reading".into(), 17.)));
                app.timeline.reset(2);
                app.timeline.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(9.) });
                app.data = json!({"thread":fresh});
                app.timeline_picture(json!({"id":"thread","entries":[{"id":"fold:7"},{"id":"stable"}]}), &page);
                assert_eq!(app.screens.seeking, Some(("stable".into(), 0.)));
                app
            })).unwrap();
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }

    #[test]
    fn a_history_page_lost_with_its_connection_is_asked_for_again() {
        let tmp = crate::tmp::dir("page-lost");
        let o = crate::screens::size_matrix::child("list_wheel::tests::page_lost_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    #[ignore = "run by a_history_page_lost_with_its_connection_is_asked_for_again in a home of its own"]
    fn page_lost_in_a_window() {
        use crate::hub::{Command, Event};
        use serde_json::json;
        enable_headless_windows();
        let token = crate::tmp::dir("page-lost-window").join("unused");
        Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            cx.open_window(WindowOptions::default(), move |w, cx| cx.new(|cx| {
                let mut app = crate::screens::text_bounds::test_app(w, cx, token);
                app.tx = tx;
                app.data = json!({"thread":{"id":"thread","historyOlder":"older","entries":[{"id":"a"},{"id":"b"}]}});
                app.timeline.reset(2);
                app.timeline.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.) });
                app.screens.pages_read.insert("newer".into());
                let mut asked = || std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|c| match c { Command::History(c) => Some(c), _ => None }).collect::<Vec<_>>();
                app.history_want(cx);
                assert_eq!(asked(), ["older"]);
                app.history_want(cx);
                assert!(asked().is_empty(), "it is on its way");
                app.receive(Event::Hello, cx);
                app.history_want(cx);
                assert_eq!(asked(), ["older"], "the page went with the connection");
                app.history_want(cx);
                assert!(asked().is_empty(), "once on each connection");
                assert!(app.screens.pages_read.contains("newer"));
                assert_eq!(app.data["thread"]["entries"].as_array().unwrap().len(), 2, "the rows held stay");
                app
            })).unwrap();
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
