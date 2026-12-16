//! Shared ordered context menu. CEF renders it natively over its child window.
use crate::i18n::trs;
#[derive(Clone, Debug, Default)]
pub struct Hit {
    pub link: String,
    pub image: String,
    pub page: String,
    pub selection: String,
    pub editable: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub enum MenuAction {
    Open(String),
    CopyText(String),
    Save(String),
    CopyImage(String),
    Search(String),
    Copy,
    Cut,
    Paste,
    SelectAll,
    Back,
    Forward,
    Reload,
    SavePage,
    Inspect,
}
pub fn web(u: &str) -> bool {
    u.starts_with("http://") || u.starts_with("https://")
}
impl Hit {
    pub fn items(&self, embedded: bool) -> Vec<(String, MenuAction)> {
        use MenuAction::*;
        let mut items = vec![];
        let mut add = |label: String, action| items.push((label, action));
        if !self.link.is_empty() {
            if web(&self.link) {
                add(trs("Open link in new tab"), Open(self.link.clone()));
            }
            add(trs("Copy link address"), CopyText(self.link.clone()));
            if web(&self.link) {
                add(trs("Save link as…"), Save(self.link.clone()));
            }
        }
        if !self.image.is_empty()
            && (web(&self.image) || self.image.starts_with("data:image/") || self.image.starts_with("blob:"))
        {
            // The streamed helper only opens and saves HTTP(S) URLs.
            let can_navigate = embedded || web(&self.image);
            if can_navigate {
                add(trs("Open image in new tab"), Open(self.image.clone()));
            }
            add(trs("Copy image"), CopyImage(self.image.clone()));
            add(trs("Copy image address"), CopyText(self.image.clone()));
            if can_navigate {
                add(trs("Save image as…"), Save(self.image.clone()));
            }
        }
        if self.editable {
            add(trs("Cut"), Cut);
        }
        if self.editable || !self.selection.is_empty() {
            add(trs("Copy"), Copy);
        }
        if self.editable {
            add(trs("Paste"), Paste);
            add(trs("Select all"), SelectAll);
        }
        if !self.selection.trim().is_empty() {
            let query: String = self.selection.trim().chars().take(2048).collect();
            let sample = query.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut short: String = sample.chars().take(26).collect();
            if short.len() < sample.len() {
                short.push('…')
            }
            add(
                format!("{} “{short}”", trs("Search web for")), // i18n-ok: translated label and quoted selection
                Search(format!(
                    "https://www.google.com/search?q={}",
                    super::downloads::pct(&query)
                )),
            );
        }
        add(trs("Back"), Back);
        add(trs("Forward"), Forward);
        add(trs("Reload"), Reload);
        add(trs("Copy page URL"), CopyText(self.page.clone()));
        add(trs("Save page as…"), SavePage);
        if embedded {
            add(trs("Inspect"), Inspect);
        }
        items
    }
}
#[cfg(test)]
mod tests {
    use super::{Hit, MenuAction};
    #[test]
    fn linked_image_editing_and_search_are_contextual() {
        let hit = Hit {
            link: "https://example.org".into(),
            image: "https://example.org/p.png".into(),
            selection: "a & b".into(),
            ..Default::default()
        };
        let actions = hit.items(true).into_iter().map(|(_, a)| a).collect::<Vec<_>>();
        assert!(actions.contains(&MenuAction::CopyText(hit.link.clone())));
        assert!(actions.contains(&MenuAction::CopyImage(hit.image.clone())));
        assert!(actions.contains(&MenuAction::Save(hit.image.clone())));
        assert!(actions.contains(&MenuAction::Search(
            "https://www.google.com/search?q=a%20%26%20b".into()
        )));
        assert!(actions.contains(&MenuAction::Inspect) && !actions.contains(&MenuAction::Paste));
        let editable = Hit {
            editable: true,
            link: "javascript:alert(1)".into(),
            ..Default::default()
        }
        .items(false);
        assert!(editable.iter().any(|(_, a)| *a == MenuAction::Paste));
        assert!(
            !editable
                .iter()
                .any(|(_, a)| matches!(a, MenuAction::Open(_) | MenuAction::Save(_) | MenuAction::Inspect))
        );
    }
}

use gpui::{prelude::*, *};

/// GPUI version for streamed and off-screen pages. Position is in window pixels.
pub fn popup<T: 'static>(
    at: Point<Pixels>,
    labels: Vec<String>,
    light: bool,
    window: &Window,
    cx: &mut Context<T>,
    choose: fn(&mut T, Option<usize>, &mut Context<T>),
) -> AnyElement {
    let c = |name| crate::theme::color(light, name);
    let mut menu = div()
        .id("br-menu")
        .occlude()
        .w(px(270.).min(window.viewport_size().width - px(16.)))
        .max_h(window.viewport_size().height - px(16.))
        .overflow_y_scroll()
        .bg(c("panel"))
        .border_1()
        .border_color(c("line"))
        .shadow_md()
        .py_1()
        .text_color(c("text"))
        .text_size(crate::scale::tpx(12.))
        .on_mouse_down_out(cx.listener(move |this, _, _, cx| choose(this, None, cx)));
    for (idx, text) in labels.into_iter().enumerate() {
        menu = menu.child(
            div()
                .id(("br-item", idx))
                .h(crate::scale::tpx(27.))
                .px_3()
                .flex()
                .items_center()
                .hover(move |s| s.bg(crate::theme::color(light, "raise")))
                .cursor_pointer()
                .child(div().truncate().child(text))
                .on_click(cx.listener(move |this, _, _, cx| choose(this, Some(idx), cx))),
        );
    }
    deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(menu))
        .with_priority(3)
        .into_any_element()
}
