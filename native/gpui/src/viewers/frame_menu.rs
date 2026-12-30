//! Right-click on the live frame. Only the active request may populate a menu.
use super::{
    browser::BrowserPage,
    browser_menu::{self, Hit, MenuAction},
    downloads,
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Menu {
    at: Point<Pixels>,
    x: u32,
    y: u32,
    hit: Hit,
}
#[derive(Default)]
pub struct ContextState {
    menu: Option<Menu>,
    pending: u64,
}
impl ContextState {
    pub fn close(&mut self) -> bool {
        let shown = self.menu.take().is_some();
        if shown {
            self.pending = 0;
        }
        shown
    }
    pub fn render(&self, light: bool, w: &Window, cx: &mut Context<BrowserPage>) -> Option<AnyElement> {
        // Wait for the hit test so a link or image cannot shift actions under the pointer.
        if self.pending != 0 {
            return None;
        }
        let menu = self.menu.as_ref()?;
        Some(browser_menu::popup(
            menu.at,
            menu.hit.items(false).into_iter().map(|(s, _)| s).collect(),
            light,
            w,
            cx,
            BrowserPage::choose,
        ))
    }
}
impl BrowserPage {
    pub(super) fn show_context(&mut self, at: Point<Pixels>, x: u32, y: u32, cx: &mut Context<Self>) {
        self.bar.context.menu = Some(Menu {
            at,
            x,
            y,
            hit: Hit {
                page: self.bar.url.clone(),
                ..Default::default()
            },
        });
        self.query_context(x, y, "", "", cx);
    }
    fn query_context(&mut self, x: u32, y: u32, action: &str, source: &str, cx: &mut Context<Self>) {
        static NEXT: AtomicU64 = AtomicU64::new(0x6272000000000000);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.bar.context.pending = id;
        let args = json!({"op":"context","bot":self.bar.owner,"x":x,"y":y,"action":action,"source":source});
        if self
            .bar
            .hub
            .try_send(crate::hub::Command::Ask("bots.browser".into(), args, id))
            .is_err()
        {
            self.bar.context = ContextState::default();
            self.tools.update(cx, |t, cx| t.error(crate::i18n::trs("Browser is offline"), cx));
        }
        cx.notify();
    }
    pub fn context_answer(&mut self, id: u64, reply: &Value, cx: &mut Context<Self>) {
        use base64::Engine;
        if id != self.bar.context.pending {
            return;
        }
        self.bar.context.pending = 0;
        if reply["ok"] != true {
            self.bar.context.close();
            self.tools.update(cx, |t, cx| t.error(crate::hub::rpc_error(reply), cx));
            return;
        }
        let v = &reply["result"];
        let get = |k: &str| v[k].as_str().unwrap_or("").to_owned();
        let decode = |key: &str| base64::engine::general_purpose::STANDARD.decode(get(key)).ok();
        if v["png"].is_string() {
            if let Some(data) = decode("png") {
                cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, data)));
            }
        } else if v["html"].is_string() || v["file"].is_string() {
            let (name, bytes) = if v["html"].is_string() {
                ("page.html".to_string(), Some(get("html").into_bytes()))
            } else {
                (downloads::safe_name(&get("filename")), decode("file"))
            };
            let Some(data) = bytes else { return };
            let pick = cx.prompt_for_new_path(&downloads::downloads_folder(), Some(&name));
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(Some(path))) = pick.await {
                    let result = cx
                        .background_executor()
                        .spawn(async move { std::fs::write(path, data) })
                        .await;
                    if let Err(e) = result {
                        let _ = this.update(cx, |p, cx| p.tools.update(cx, |t, cx| t.error(e.to_string(), cx)));
                    }
                }
            })
            .detach();
        } else if let Some(menu) = &mut self.bar.context.menu {
            menu.hit = Hit {
                page: get("page"),
                link: get("link"),
                image: get("image"),
                selection: get("selection"),
                editable: v["editable"] == true,
            };
        }
        cx.notify();
    }
    fn choose(&mut self, idx: Option<usize>, cx: &mut Context<Self>) {
        let Some(menu) = self.bar.context.menu.take() else {
            return;
        };
        self.bar.context.pending = 0;
        cx.notify();
        let Some((_, a)) = idx.and_then(|i| menu.hit.items(false).into_iter().nth(i)) else {
            return;
        };
        match a {
            MenuAction::CopyText(t) => cx.write_to_clipboard(ClipboardItem::new_string(t)),
            MenuAction::Copy | MenuAction::Cut => {
                if !menu.hit.selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(menu.hit.selection));
                }
                if a == MenuAction::Cut {
                    self.bar.input(json!({"op":"press","key":"ControlOrMeta+x"})); // i18n-ok: Playwright keyboard shortcut
                }
            }
            MenuAction::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.bar.input(json!({"op":"type","text":text}));
                }
            }
            MenuAction::SelectAll => self.bar.input(json!({"op":"press","key":"ControlOrMeta+a"})), // i18n-ok: Playwright keyboard shortcut
            MenuAction::Open(url) | MenuAction::Search(url) => {
                self.bar.toolbar("tabs", json!({"new":true,"url":url}))
            }
            MenuAction::Back => self.bar.toolbar("back", json!({})),
            MenuAction::Forward => self.bar.toolbar("forward", json!({})),
            MenuAction::Reload => self.bar.toolbar("reload", json!({})),
            MenuAction::Save(url) => self.query_context(menu.x, menu.y, "save", &url, cx),
            MenuAction::SavePage => self.query_context(menu.x, menu.y, "page", "", cx),
            MenuAction::CopyImage(url) => self.query_context(menu.x, menu.y, "image", &url, cx),
            MenuAction::SignIn(_) | MenuAction::Inspect => {}
        }
    }
}
