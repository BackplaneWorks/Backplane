//! Shared in-flow footer. Virtual lists own their row anchor, including history
//! splices. Ordinary scroll handles need an explicit follow request before layout.
use super::scrollbar::Src;
use crate::{art, i18n::trs, theme, Backplane};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Position {
    away: bool,
    unread: bool,
}

#[derive(Default)]
pub struct Feed {
    key: String,
    tail: String,
    state: Rc<Cell<Position>>,
    pub handle: ScrollHandle,
}

impl Feed {
    fn update(&mut self, key: String, tail: String) {
        if self.key != key {
            *self = Self {
                key,
                ..Default::default()
            };
        }
        let mut pos = self.state.get();
        if pos.away && !self.tail.is_empty() && tail != self.tail && !tail.is_empty() {
            pos.unread = true;
        }
        self.tail = tail;
        self.state.set(pos);
    }

    pub fn footer(
        &mut self,
        cx: &mut Context<Backplane>,
        light: bool,
        id: &'static str,
        key: String,
        tail: String,
        list: Option<ListState>,
    ) -> Div {
        self.update(key, tail);
        let state = self.state.clone();
        let pos = state.get();
        let src = list
            .map(Src::List)
            .unwrap_or_else(|| Src::Handle(self.handle.clone()));
        // A wheel event may already have moved a plain handle since the
        // previous paint. Never overwrite that first upward tick.
        if !pos.away && src.max() - src.offset() <= 2. {
            if let Src::Handle(h) = &src {
                h.scroll_to_bottom();
            }
        }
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
                            let away = gap > 2.;
                            if away != state.get().away {
                                state.set(Position {
                                    away,
                                    unread: false,
                                });
                                cx.defer(move |cx| {
                                    let _ = me.update(cx, |_, cx| cx.notify());
                                });
                            }
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0(),
            )
            .when(pos.away, |bar| {
                bar.py_1().child(
                    div()
                        .id(id)
                        .tab_index(0)
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_3()
                        .py_1()
                        .border_1()
                        .border_color(c(if pos.unread { "accent" } else { "line" }))
                        .bg(c("raise"))
                        .cursor_pointer()
                        .hover(|s| s.bg(c("panel")))
                        .text_size(crate::scale::tpx(12.))
                        .text_color(c("text"))
                        .tooltip(crate::keys::tip("Go to the newest message", "", light))
                        .child(art::icon("chevron-down", 14., c("dim")))
                        .child(trs("Latest"))
                        .when(pos.unread, |d| d.child(div().size(px(6.)).bg(c("accent"))))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            match &src {
                                Src::List(l) => l.scroll_to(ListOffset {
                                    item_ix: l.item_count(),
                                    offset_in_item: px(0.),
                                }),
                                Src::Handle(h) => h.scroll_to_bottom(),
                            }
                            state.set(Position::default());
                            cx.notify();
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Feed, Position};
    #[test]
    fn unread_tracks_tail_and_resets_on_switch() {
        let mut f = Feed::default();
        f.update("a".into(), "2".into());
        f.state.set(Position {
            away: true,
            unread: false,
        });
        f.update("a".into(), "2".into());
        assert!(!f.state.get().unread);
        f.update("a".into(), "3".into());
        assert!(f.state.get().unread);
        f.update("b".into(), "4".into());
        assert_eq!(f.state.get(), Position::default());
    }
}
