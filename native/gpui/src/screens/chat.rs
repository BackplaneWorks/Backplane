//! Shared in-flow footer. Virtual lists own their row anchor, including history
//! splices. Ordinary scroll handles need an explicit follow request before layout.
use super::scrollbar::Src;
use crate::{i18n::trs, theme};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

// A trackpad can keep delivering momentum after the button disappears
// under the pointer. Platforms without gesture phases report only Moved.
// Treat a pause, a reversal or a fresh gesture as new input.
#[derive(Clone, Copy, Default)]
struct Wheel {
    last: Option<(Instant, bool, bool)>,
    interrupted: bool,
}

impl Wheel {
    const GAP: Duration = Duration::from_millis(120);

    fn interrupt(&mut self, now: Instant) {
        self.interrupted = self
            .last
            .is_some_and(|(at, _, _)| now.duration_since(at) < Self::GAP);
    }

    fn suppress(&mut self, e: &ScrollWheelEvent, now: Instant) -> bool {
        if matches!(e.touch_phase, TouchPhase::Started) {
            self.interrupted = false;
        }
        let y = e.delta.pixel_delta(px(20.)).y;
        if y == px(0.) {
            return false;
        }
        let up = y > px(0.);
        let precise = e.delta.precise();
        self.interrupted &= self.last.is_some_and(|(at, was_up, pixels)| {
            now.duration_since(at) < Self::GAP && up == was_up && precise == pixels
        });
        self.last = Some((now, up, precise));
        self.interrupted
    }
}

#[derive(Default, Clone)]
struct Latest(Rc<Cell<Wheel>>);

impl Latest {
    fn listen(&self, src: Src, window: &mut Window) {
        let wheel = self.0.clone();
        window.on_mouse_event(move |e: &ScrollWheelEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let bounds = match &src {
                Src::List(l) => l.viewport_bounds(),
                Src::Handle(h) => h.bounds(),
            };
            if !bounds.contains(&e.position) {
                return;
            }
            let mut burst = wheel.get();
            if burst.suppress(e, Instant::now()) {
                cx.stop_propagation();
            }
            wheel.set(burst);
        });
    }

    fn jump(&self, src: &Src) {
        let mut burst = self.0.get();
        burst.interrupt(Instant::now());
        self.0.set(burst);
        match src {
            Src::List(l) => l.scroll_to(ListOffset {
                item_ix: l.item_count(),
                offset_in_item: px(0.),
            }),
            Src::Handle(h) => {
                h.set_offset(point(h.offset().x, -h.max_offset().height));
                h.scroll_to_bottom(); // remeasure after the dock disappears
            }
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Position {
    away: bool,
    visible: bool,
    offset: f32,
    unread: usize,
}

impl Position {
    fn measured(self, offset: f32, gap: f32) -> Self {
        let away = gap > 2.;
        let unread = if away { self.unread } else { 0 };
        let visible = away && (unread > 0 || gap > if self.visible { 24. } else { 112. });
        Self {
            away,
            visible,
            offset,
            unread,
        }
    }

    fn follow(self, offset: f32) -> bool {
        !self.away && offset >= self.offset - 2.
    }
}

#[derive(Default)]
pub struct Feed {
    key: String,
    tail: String,
    state: Rc<Cell<Position>>,
    latest: Latest,
    pub handle: ScrollHandle,
}

impl Feed {
    fn update(&mut self, key: String, rows: &[serde_json::Value]) {
        fn id(row: &serde_json::Value) -> &str {
            row["id"]
                .as_str()
                .or_else(|| row["text"].as_str())
                .unwrap_or_default()
        }
        let tail = rows.last().map(id).unwrap_or_default();
        if self.key != key {
            *self = Self {
                key,
                ..Default::default()
            };
        }
        let mut pos = self.state.get();
        if pos.away && !self.tail.is_empty() && tail != self.tail && !tail.is_empty() {
            // Only the suffix after the old tail is new. Prepends can be batched with appends.
            if let Some(delta) = rows.iter().rev().position(|row| id(row) == self.tail) {
                pos.unread += delta;
            }
        }
        self.tail = tail.to_owned();
        self.state.set(pos);
    }

    pub fn footer<V: 'static>(
        &mut self,
        cx: &mut Context<V>,
        light: bool,
        id: &'static str,
        key: String,
        rows: &[serde_json::Value],
        list: Option<ListState>,
    ) -> Div {
        self.update(key, rows);
        let state = self.state.clone();
        let pos = state.get();
        let src = list
            .map(Src::List)
            .unwrap_or_else(|| Src::Handle(self.handle.clone()));
        // A wheel event may already have moved a plain handle since the
        // previous paint. Never overwrite that first upward tick.
        if pos.follow(src.offset()) {
            if let Src::Handle(h) = &src {
                h.scroll_to_bottom();
            }
        }
        let latest = self.latest.clone();
        let jump = {
            let src = src.clone();
            let state = state.clone();
            let latest = latest.clone();
            move || {
                latest.jump(&src);
                state.set(Position::default());
            }
        };
        let c = |n: &str| theme::color(light, n);
        div()
            .flex_none()
            .flex()
            .justify_center()
            .child(
                canvas(
                    {
                        let me = cx.entity().downgrade();
                        let state = state.clone();
                        let src = src.clone();
                        move |_, _, cx| {
                            let gap = src.max() - src.offset();
                            let previous = state.get();
                            let next = previous.measured(src.offset(), gap);
                            state.set(next);
                            if next.visible != previous.visible {
                                cx.defer(move |cx| {
                                    let _ = me.update(cx, |_, cx| cx.notify());
                                });
                            }
                        }
                    },
                    move |_, _, window, _| latest.listen(src, window),
                )
                .absolute()
                .size_0(),
            )
            .when(pos.visible, |bar| {
                bar.border_t_1().border_color(c("line")).py_1().child(
                    div()
                        .id(id)
                        .tab_index(0)
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_3()
                        .py_1()
                        .border_1()
                        .border_color(c(if pos.unread > 0 { "accent" } else { "line" }))
                        .bg(c("raise"))
                        .cursor_pointer()
                        .hover(|s| s.bg(c("panel")))
                        .text_size(crate::scale::tpx(12.))
                        .text_color(c(if pos.unread > 0 { "accent" } else { "text" }))
                        .tooltip(crate::keys::tip("Go to the newest message", "", light))
                        .child("↓")
                        .child(if pos.unread > 0 {
                            crate::i18n::tf(
                                "native.thread.new",
                                &[("n", (pos.unread as u64).into())],
                            )
                        } else {
                            trs("Latest")
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener({
                                let jump = jump.clone();
                                move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    jump();
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |_, e, _, cx| {
                            if matches!(e, ClickEvent::Keyboard(_)) {
                                jump();
                                cx.notify();
                            }
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Feed, Instant, Position, Wheel};
    use gpui::{point, ScrollDelta, ScrollWheelEvent, TouchPhase};
    #[test]
    fn latest_only_stops_the_current_wheel_burst() {
        let mut wheel = Wheel::default();
        let now = Instant::now();
        let mut event = ScrollWheelEvent {
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..Default::default()
        };
        assert!(!wheel.suppress(&event, now));
        wheel.interrupt(now);
        for i in 1..10 {
            assert!(wheel.suppress(&event, now + Duration::from_millis(40 * i)));
        }
        let later = now + Duration::from_secs(1);
        assert!(!wheel.suppress(&event, later));
        wheel.interrupt(later);
        event.delta = ScrollDelta::Lines(point(0., -1.));
        assert!(!wheel.suppress(&event, later));
        wheel.interrupt(later);
        event.touch_phase = TouchPhase::Started;
        assert!(!wheel.suppress(&event, later));
    }

    #[test]
    fn unread_tracks_tail_and_resets_on_switch() {
        let mut f = Feed::default();
        f.update("a".into(), &[serde_json::json!({"id":"2"})]);
        f.state.set(Position {
            away: true,
            ..Default::default()
        });
        let rows = ["1", "2", "3", "4"].map(|id| serde_json::json!({"id":id}));
        f.update("a".into(), &rows[..2]);
        assert_eq!(f.state.get().unread, 0);
        f.update("a".into(), &rows);
        assert_eq!(f.state.get().unread, 2);
        f.update("b".into(), &rows);
        assert_eq!(f.state.get(), Position::default());
    }

    #[test]
    fn growing_content_and_user_motion_are_distinct() {
        let pinned = Position::default().measured(800., 0.);
        assert!(pinned.follow(800.));
        assert!(!pinned.follow(790.));
        let reading = pinned.measured(790., 10.);
        assert!(reading.away && !reading.visible);
        let far = reading.measured(600., 200.);
        assert!(far.visible && far.measured(710., 90.).visible);
        assert!(!far.measured(780., 20.).visible);
    }
}
