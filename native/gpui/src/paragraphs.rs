//! Text a window draws again is not shaped again, however much of it there is (gpui's paragraph cache, vendor/gpui/PATCH.md).
#[cfg(test)]
mod tests {
    use crate::scale::tpx;
    use gpui::{App, AppContext as _, Application, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, StyledText, TextLayout, TextRun, Window, WindowHandle, div, px};

    struct Page {
        texts: Vec<SharedString>,
        width: f32,
        layouts: Vec<TextLayout>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let texts: Vec<_> = self.texts.iter().map(|t| StyledText::new(t.clone())).collect();
            self.layouts = texts.iter().map(|t| t.layout().clone()).collect();
            div().w(px(self.width)).text_size(tpx(14.)).children(texts.into_iter().map(|t| div().child(t)))
        }
    }

    fn page(cx: &mut App, texts: Vec<SharedString>) -> WindowHandle<Page> {
        cx.open_window(Default::default(), |_, cx| cx.new(|_| Page { texts, width: 300., layouts: vec![] })).unwrap()
    }

    /// Lines shaped by one more frame, after `change`.
    fn frame(page: WindowHandle<Page>, cx: &mut App, change: impl FnOnce(&mut Page)) -> usize {
        page.update(cx, |p, window, cx| {
            change(p);
            cx.notify();
            window.text_system().lines_shaped()
        }).and_then(|before| {
            page.update(cx, |_, window, _| window.refresh())?;
            cx.update_window(page.into(), |_, window, cx| {
                window.draw(cx).clear();
                window.text_system().lines_shaped() - before
            })
        }).unwrap()
    }

    fn numbered(n: usize) -> Vec<SharedString> {
        (0..n).map(|i| format!("paragraph {i} of a long page").into()).collect()
    }

    fn in_a_window(test: &str) {
        let tmp = crate::tmp::dir("paragraphs");
        let o = crate::screens::size_matrix::child(test, &tmp).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }

    fn headless(run: impl FnOnce(&mut App) + 'static) {
        gpui::enable_headless_windows();
        Application::headless().run(|cx| {
            run(cx);
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }

    #[test]
    fn text_drawn_again_is_not_shaped_again() { in_a_window("paragraphs::tests::drawn_again"); }

    #[test]
    #[ignore = "run by text_drawn_again_is_not_shaped_again in a home of its own"]
    fn drawn_again() {
        headless(|cx| {
            let mut wrong = vec![];
            for n in [100, 200, 250, 256, 300, 600, 1200] {
                let w = page(cx, numbered(n));
                let same: usize = (0..3).map(|_| frame(w, cx, |_| ())).sum();
                // each key shapes the line it changed, and no other
                let keys: Vec<_> = (0..80).map(|i| frame(w, cx, |p| p.texts[n - 1] = format!("typed {i}").into())).collect();
                let steps: Vec<_> = (0..80).map(|i| frame(w, cx, |p| {
                    p.texts.remove(0);
                    p.texts.push(format!("scrolled in {i}").into());
                })).collect();
                let most = |v: &[usize]| v.iter().max().copied().unwrap();
                if (same, most(&keys), most(&steps)) != (0, 1, 1) {
                    wrong.push(format!("{n} paragraphs: 3 same frames shaped {same}; 80 keys {} (most {}); 80 scroll steps {} (most {})",
                        keys.iter().sum::<usize>(), most(&keys), steps.iter().sum::<usize>(), most(&steps)));
                }
            }
            assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
        });
    }

    #[test]
    fn paragraphs_no_longer_drawn_are_bounded() { in_a_window("paragraphs::tests::bounded"); }

    #[test]
    #[ignore = "run by paragraphs_no_longer_drawn_are_bounded in a home of its own"]
    fn bounded() {
        headless(|cx| {
            let w = page(cx, numbered(1200));
            let kept = |cx: &mut App| cx.update_window(w.into(), |_, window, _| window.text_system().paragraphs_kept()).unwrap();
            assert!(kept(cx).0 >= 1200);
            frame(w, cx, |p| p.texts = numbered(10));
            assert!(kept(cx).0 <= 256 + 20, "{:?}", kept(cx));
            // long ones by bytes, on the screen and off it
            let long = |k: usize| (0..k).map(|i| SharedString::from(format!("{i} {}", "long text ".repeat(200)))).collect::<Vec<_>>();
            frame(w, cx, |p| p.texts = long(400));
            assert!(kept(cx).1 <= 16 << 20, "{:?}", kept(cx));
            assert_eq!(frame(w, cx, |_| ()), 0, "what was not kept comes from the line cache");
            frame(w, cx, |p| p.texts = numbered(10));
            assert!(kept(cx).1 <= 5 << 20, "{:?}", kept(cx));
        });
    }

    #[test]
    fn kept_paragraphs_are_what_shaping_gives() { in_a_window("paragraphs::tests::same_lines"); }

    #[test]
    #[ignore = "run by kept_paragraphs_are_what_shaping_gives in a home of its own"]
    fn same_lines() {
        headless(|cx| {
            let kinds = ["office -> != 0xFF AVATo e\u{301}a\u{308} Zażółć", "שלום (אבג) [12] עולם", "السلام (مرحبا) ١٢٣ عليكم", "नमस्ते क्षत्रिय १२३", "日本語「括弧」한국어 中文",
                "👩\u{200d}👩\u{200d}👧 🇩🇪 ❤\u{fe0f} 👍🏽", "tab\tand  spaces", "two\nlines", "", "a long line that wraps where the page is narrow, more than once, as prose in a thread does"];
            let texts: Vec<SharedString> = (0..300).map(|i| if i % 3 == 0 { kinds[i / 3 % kinds.len()].into() } else { format!("{} {i}", kinds[i % kinds.len()]).into() }).collect();
            let w = page(cx, texts.clone());
            for (turn, width) in [300., 300., 180., 300., 300., 180.].into_iter().enumerate() {
                frame(w, cx, |p| (p.width, p.texts[7]) = (width, format!("turn {turn}").into()));
                let drawn: Vec<_> = w.update(cx, |p, _, _| p.texts.iter().zip(&p.layouts).map(|(t, l)| (t.clone(), l.bounds().size, l.line_layout_for_index(0))).collect()).unwrap();
                // a new window has nothing kept
                let new = page(cx, vec![]);
                new.update(cx, |_, window, _| {
                    let font = window.text_style().font();
                    for (text, size, line) in drawn {
                        let run = TextRun { len: text.len(), font: font.clone(), color: window.text_style().color, background_color: None, underline: None, strikethrough: None };
                        let lines = window.text_system().shape_text(text.clone(), tpx(14.), &[run], Some(px(width)), None).unwrap();
                        assert_eq!(format!("{:?}", line.unwrap()), format!("{:?}", *lines[0]), "{text:?} {size:?} at {width}");
                    }
                }).unwrap();
                new.update(cx, |_, window, _| window.remove_window()).unwrap();
            }
        });
    }
}
