//! Production element trees, real fonts, Taffy, prepaint and paint, with names, paths and links too long for their panes, in windows that
//! draw nowhere (no display; the size matrix's `child` gives each run an empty home). Part of the merge gate.
#[cfg(test)]
pub(crate) use tests::test_app;
#[cfg(test)]
mod tests {
    use crate::{
        Backplane, art, hub, scale,
        screens::{asks, bar, combo, pane_header, provider_notice, viewer},
    };
    use gpui::{prelude::*, *};
    use serde_json::{Value, json};
    use std::time::Instant;

    fn fixture() -> Value {
        let hash = "cafedead".repeat(14);
        let path = format!("/workspace/hardware/{hash}/board.kicad_pcb");
        let url = format!("https://example.org/builds/{hash}?view=full");
        let chip = format!("@agent{hash}");
        let cells: Vec<_> = (0..9)
            .map(|i| json!({"tag":"td","kids":[{"text":format!("column_{i}")}]}))
            .collect();
        json!({
            "bots":[{"id":"bot","name":format!("Crew{hash}"),"mood":"work","note":path}],
            "sections":[
                {"id":"running","kind":"threads","label":"Running","rows":[{"id":"task","title":format!("Focus{hash}"),"project":path,"ago":"2m"}]},
                {"id":"all","kind":"projects","label":"Projects","rows":[{"id":"p","title":format!("Project{hash}"),"threads":[{"id":"t","title":format!("Thread{hash}")}]}]}
            ],
            "thread":{"id":"t","attaching":[{"label":format!("Board{hash}.txt"),"path":path}],"combo":{"full":format!("Model{hash}")},"entries":[
                {"id":"short","kind":"user","text":"Just run the build","stamp":"10:31"},
                {"id":"snug","kind":"user","text":"0123456789abcdef0123456789abcdef","stamp":"10:32"},
                {"id":"terminal","kind":"term","title":path,"key":"tty","rows":24},
                {"id":"failed","kind":"user","text":"aaa","localState":"failed","localMsg":"m","localWhy":format!("No provider connected. Open Settings → Accounts and retry {url}")},
                {"id":"pills","kind":"user","text":format!("({chip}) {hash}   more"),"refs":[{"kind":"bot","word":chip,"id":"bot"}]},
                {"id":"result","kind":"assistant","push":{"items":[{
                    "kind":"landed","badge":"LANDED","title":"Fixed and landed","body":path,"source":hash,"checks":"passed",
                    "project":{"title":path,"icon":"cpu","css":"#5b9cf5"},
                    "links":[{"label":"PR #2567","url":url},{"label":"Open thread","url":url},{"label":path,"url":url}]
                }]}},
                {"id":"burst","kind":"assistant","push":{"items":[
                    {"kind":"done","badge":"DONE","title":path,"project":{"title":hash},"links":[{"label":path,"url":url}]},
                    {"kind":"needs_you","badge":"NEEDS YOU","project":{"title":path,"icon":"usb"},"title":"Please review","body":hash,"links":[{"label":"View details","url":url}]}
                ]}},
                {"id":"call","kind":"act","run":"one","label":format!("shell_{hash}"),"text":format!("git diff -- {path}")},
                {"id":"live","kind":"act","now":true,"label":format!("tool_{hash}"),"text":path},
                {"id":"error","kind":"act","tone":"error","label":"Error","text":format!("Cannot open {path}")},
                {"id":"reply","kind":"assistant","text":"markdown","blocks":[
                    {"tag":"h2","kids":[{"text":format!("Heading{hash}")}]},
                    {"tag":"p","kids":[{"text":"Inspect "},{"tag":"a","href":url,"kids":[{"text":url}]},{"tag":"code","copy":"cmd","kids":[{"text":hash}]},{"text":" with trailing prose"}]},
                    {"tag":"blockquote","kids":[{"text":format!("Quote{hash}")}]},
                    {"tag":"ul","kids":[{"tag":"li","kids":[{"text":format!("List{path}")}]}]},
                    {"tag":"table","kids":[{"tag":"tr","kids":cells}]},
                    {"tag":"pre","copy":"cmd","kids":[{"text":format!("cargo test -- {hash}")}]}
                ]}
            ],"asks":[
                {"id":"q","kind":"input","head":"The agent asks","detail":path,"buttons":[
                    {"label":"Wait for both builds","description":format!("Merge these changes and publish {url}"),"value":"q|1"},
                    {"label":"Ship now","value":"q|2"}]},
                {"id":"a","kind":"approval","head":"Allow shell?","buttons":[{"label":"Allow once","value":"a|once"},{"label":"Deny","value":"a|decline"}]}
            ],"diff":{"summary":"Changes","reverting":true,"files":[{"name":path,"status":"modified","lines":[{"k":1,"n":"123","t":format!("added_{hash}")}]}]}}
        })
    }

    pub(crate) fn test_app(w: &mut Window, cx: &mut Context<Backplane>, token_file: std::path::PathBuf) -> Backplane {
        let config = hub::Config {
            hub: String::new(),
            token_file,
            unpaired: true,
            paired: false,
            pending: false,
            launched: false,
            swatches: false,
            gallery: false,
            fonts: false,
            pair_link: None,
            theme: None,
            exit_after: None,
            script: None,
            solid_demo: None,
        };
        Backplane::new(w, cx, config, Instant::now())
    }

    fn ask_in_thread(cx: &mut App, token_file: std::path::PathBuf, width: f32, height: f32, scrolls: bool) {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
        cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default()
        }, move |w, cx| cx.new(|cx| {
            let mut a = test_app(w, cx, token_file);
            a.pair = None;
            a.usable = true;
            a.theme_override = Some(true);
            a.sidebar_open = false;
            a.selected = "t".into();
            a.timeline.reset(1);
            a.data = json!({"thread":{"id":"t","title":"Commit attribution",
                "entries":[{"id":"m","kind":"user","text":"Check the author settings for this repository."}],
                "asks":[{
                    "id":"q","kind":"input","head":"The agent asks · Commit Attribution Fix",
                    "detail":"The repository uses different addresses for authors and committers. Changing the repository settings will affect new commits. Updating existing commits would also change their identifiers and require everyone working on this branch to resynchronize. Which commits should be updated?",
                    "inlineInput":true, "pre":"q|", "placeholder":"Or type an answer", "go":"Answer",
                    "skip":{"label":"Dismiss","value":"q|"},
                    "buttons":[
                        {"label":"Update future commits","description":"Keep the current history and change the settings for future work. This preserves existing commit identifiers, links in issue discussions, and any branches that other contributors have checked out.","value":"q|1","primary":true},
                        {"label":"Update all commits","description":"Rewrite older commits and update the branch. This changes commit identifiers throughout the history and requires everyone with a local checkout to resynchronize before pushing. Links to the old commits may stop working.","value":"q|2"},
                        {"label":"Update recent commits","description":"Select a cutoff date.","value":"q|3"}
                    ]
                }]
            }});
            if !scrolls {
                a.data["thread"]["asks"].as_array_mut().unwrap().push(json!({"id":"s","kind":"approval","head":"Suggested settings","buttons":[],
                    "proposal":{"reason":"Easier at night","from":"Fix the build","items":[{"key":"theme","label":"Theme","page":"Appearance","current":"Light","proposed":"Dark"}]}}));
            }
            asks::sync(&mut a, cx);
            a
        })).unwrap();

        let audit: Value = serde_json::from_str(&gpui::audit::take()).unwrap();
        let rect = |id: &str| {
            let row = audit["recs"].as_array().unwrap().iter().find(|r| r["id"] == id)
                .unwrap_or_else(|| panic!("missing {id} at {width}"));
            let [x, y, w, h]: [f32; 4] = serde_json::from_value(row["b"].clone()).unwrap();
            Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
        };
        let card = rect("ask-0-card");
        let skip = rect("ask-0-skip");
        let stack = rect("asks");
        let (timeline, composer) = (rect("timeline"), rect("composer-box"));
        // (Studio's docks stand a pixel in from the window's edge)
        let edge = if std::env::var_os("BP_TEST_STUDIO").is_some_and(|v| !v.is_empty()) { crate::theme::style().gap } else { 0. };
        assert_eq!(rect("send").bottom(), px(height - 12. - edge), "trailing space at {width}");
        // in the thread, in the messages' column, over nothing: the whole of the message box stays under it
        assert!(stack.bottom() <= timeline.bottom() && timeline.bottom() < composer.top(), "the question leaves the thread at {width}");
        assert_eq!((card.left(), card.right()), (composer.left(), composer.right()));
        assert!(skip.top() >= card.top() + px(12.) && skip.right() <= card.right() - px(12.));
        let first = rect("ask-0-b0");
        let second = rect("ask-0-b1");
        let third = rect("ask-0-b2");
        assert!(first.size.height > third.size.height && second.size.height > third.size.height);
        assert!(first.bottom() < second.top() && second.bottom() < third.top());
        for button in [first, second, third, rect("ask-0-go")] {
            assert!(button.left() >= card.left() + px(12.) && button.right() <= card.right() - px(12.));
        }
        assert!(third.bottom() < rect("ask-0-go").top());
        assert!(rect("ask-0-go").bottom() <= card.bottom() - px(12.));
        if scrolls {
            assert!(card.size.height > timeline.size.height && stack.bottom() > timeline.bottom() - px(40.), "a tall question scrolls with the thread, its end on screen");
        } else {
            let proposal = rect("ask-1-card");
            assert!(card.top() > timeline.top() && card.bottom() < proposal.top() && proposal.bottom() == stack.bottom(), "whole on screen at {width}, the next one under it");
            assert!(rect("ask-1-proposal-accept").right() < rect("ask-1-proposal-decline").left() && rect("ask-1-proposal-decline").bottom() <= proposal.bottom() - px(12.));
        }
    }

    struct Panes {
        app: Entity<Backplane>,
        width: f32,
    }
    impl Render for Panes {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.app.update(cx, |app, cx| {
                let panel = || div().flex_none().w(px(self.width));
                let mut chat = panel();
                for i in 0..app.data["thread"]["entries"].as_array().unwrap().len() {
                    chat = chat.child(app.timeline_row(i, cx));
                }
                let reg = &app.screens.reg;
                let th = &app.data["thread"];
                let ask = asks::view(&app.screens.ask_keys, cx, reg, false, &Default::default(), &th["asks"], &app.screens.proposals, &Default::default(), None, false).unwrap();
                let header = pane_header::pane_header(false,
                    pane_header::Identity::new("diff", &json!({"source":{"rel":th["diff"]["files"][0]["name"]}})),
                    viewer::diff_tools(cx, &th["diff"]),
                    pane_header::Controls {tools: vec![], close: viewer::viewer_close(cx, false, None)});
                let diff = viewer::diff_body(cx, reg, false, &th["diff"], Some(header));
                let attachments = crate::screens::attach::chips(cx, false, &app.screens.attacher, &app.screens.images, th).unwrap();
                let model = bar::fit(combo::chip(cx, false, th, self.width, ("",""), &Default::default(), false));
                let error = crate::ui::error_notice(cx, false, &format!("Connection failed {}", th["asks"][0]["detail"]), None);
                let notice = provider_notice::view(cx, false, &json!({"head":"No provider","text":th["asks"][0]["detail"],"button":"Accounts"}), false).unwrap();
                let queue = crate::screens::queue::strip(cx, false, &json!({"queue":[{"msg":"queued","tag":"Queued","text":th["asks"][0]["detail"],
                    "buttons":[{"action":"q-resume","label":"Resume"},{"action":"q-edit","label":"Edit"},{"action":"q-remove","label":"Remove"}]}]}), &[]).unwrap();
                let budget = crate::screens::budget::view(cx, false, &json!({"head":"At the limit","text":th["asks"][0]["detail"],
                    "buttons":[{"action":"continue","label":"Continue"},{"action":"stop","label":"Stop"}]})).unwrap();
                let side = div().w(px(self.width.min(260.))).flex_none()
                    .child(div().h(px(160.)).child(app.sidebar_crew_part(window, cx)))
                    .child(div().h(px(160.)).child(app.sidebar_focus_part(window, cx)))
                    .child(div().h(px(180.)).child(app.sidebar_projects_part(window, cx)))
                    .child(div().w(px(3.)).truncate().child("Cannot fit an ellipsis"));
                div().size_full().flex().items_start().text_size(scale::tpx(13.)).line_height(scale::tpx(20.))
                    .font_family(app.local.face()).child(side).child(chat).child(panel().child(ask).child(diff).child(notice).child(error).child(budget).child(queue).child(attachments).child(app.input.clone()).child(bar::row().child(model).child(bar::fit(div().flex_none().px_4()).child("Send"))))
            })
        }
    }

    #[core::prelude::v1::test]
    fn panes_hold_their_text_at_every_text_size() {
        let tmp = crate::tmp::dir("text-bounds-home");
        let kids: Vec<_> = TEXT.iter().flat_map(|pct| [("Classic", pct), ("Studio", pct)]).map(|(look, pct)| (format!("{look}, {pct}"), crate::screens::size_matrix::child_in("screens::text_bounds::tests::split_pane_paint_bounds", &tmp.join(format!("{look}-{pct}")), look == "Studio")
            .env("BACKPLANE_BOUNDS_TEST", pct.to_string()).spawn().unwrap())).collect();
        let bad: Vec<String> = kids.into_iter().filter_map(|(pct, k)| {
            let o = k.wait_with_output().unwrap();
            (!o.status.success()).then(|| format!("at {pct}%:\n{}", String::from_utf8_lossy(&o.stderr)))
        }).collect();
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    const TEXT: [u32; 4] = [80, 100, 125, 160];

    #[core::prelude::v1::test]
    #[ignore = "one text size of panes_hold_their_text_at_every_text_size, which runs it in a home of its own"]
    fn split_pane_paint_bounds() {
        let pct: u32 = std::env::var("BACKPLANE_BOUNDS_TEST").expect("run by panes_hold_their_text_at_every_text_size").parse().unwrap();
        gpui::enable_headless_windows();
        let tmp = crate::tmp::dir("text-bounds");
        let token_file = tmp.join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let mut failures = Vec::new();
            for width in [210., 283., 360., 480., 740.] {
                scale::set(pct);
                gpui::audit::start_extents();
                let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1800.), px(2800.)));
                let token_file = token_file.clone();
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        ..Default::default()
                    },
                    move |w, cx| {
                        let app = cx.new(|cx| {
                            let mut a = test_app(w, cx, token_file);
                            a.data = fixture();
                            a.input.update(cx, |input, cx| {
                                input.set(format!("Draft @agent {}", "xy".repeat(37)), cx)
                            });
                            a
                        });
                        cx.new(|_| Panes { app, width })
                    },
                )
                .unwrap();
                let sample = gpui::audit::take_extents();
                let texts = sample
                    .iter()
                    .filter_map(|r| r.text.as_deref())
                    .collect::<Vec<_>>();
                for prefix in [
                    "Crew",
                    "Focus",
                    "Project",
                    "Thread",
                    "Not sent",
                    "agent",
                    "Heading",
                    "Inspect",
                    "List",
                    "Quote",
                    "column_8",
                    "cargo test",
                    "added_",
                    "Draft",
                    "Model",
                    "Board",
                    "No provider",
                    "Connection failed",
                    "Merge these",
                ] {
                    if !texts.iter().any(|s| s.starts_with(prefix)) {
                        failures.push(format!("{width}/{pct}: missing {prefix}"));
                    }
                }
                let wide = sample
                    .iter()
                    .filter(|r| r.scroll && r.child.size.width > r.parent.size.width)
                    .count();
                if wide < 3 {
                    failures.push(format!(
                        "{width}/{pct}: missing scroll extent for table, diff or code ({wide})"
                    ));
                }
                for r in &sample {
                    let (p, b) = (r.parent, r.child);
                    if !r.scroll && (b.left() < p.left() - px(1.) || b.right() > p.right() + px(1.))
                        || r.text.is_some()
                            && (b.bottom() > p.bottom() + px(1.) || b.top() < p.top() - px(1.))
                    {
                        failures.push(format!("{width}/{pct}: {r:?}"));
                    }
                }
                for label in [
                    "Open thread",
                    "Run in terminal",
                    "Copy",
                    "PR #2567",
                    "Retry",
                    "Edit",
                    "Dismiss",
                    "Allow once",
                    "Deny",
                    "Ship now",
                    "Revert",
                    "Cancel",
                    "Pop out",
                    "Expand",
                    "Send",
                    "Resume",
                    "Remove",
                    "Continue",
                    "Stop",
                    "DONE",
                    "View details",
                    "LANDED",
                    "checks passed",
                ] {
                    let labels = sample
                        .iter()
                        .filter(|r| r.text.as_deref() == Some(label))
                        .collect::<Vec<_>>();
                    // a pane of fewer than some fifteen characters breaks the labels over lines, each drawn as its own run
                    if width < 1.6 * pct as f32 { continue }
                    if labels.is_empty()
                        || labels.iter().any(|r| {
                            r.parent.size.height > r.child.size.height + px(1.)
                                || r.child.size.width <= px(0.)
                        })
                    {
                        failures.push(format!("{width}/{pct}: missing or stacked {label}"));
                    }
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
            gpui::audit::enable();
            if pct == 100 { // the window sizes whose room for the card is known at this text size
                ask_in_thread(cx, token_file.clone(), 1550., 1140., false);
                ask_in_thread(cx, token_file.clone(), 850., 1000., false);
                ask_in_thread(cx, token_file, 520., 510., true);
            }
            // The event loop starts after this callback returns.
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
}

/// Give each test its own GPUI application, process and empty home.
#[cfg(test)]
macro_rules! isolated_window {
    ($name:ident, $body:expr) => {
        #[core::prelude::v1::test]
        fn $name() {
            let home = crate::tmp::dir(stringify!($name));
            let test = format!("{}::window", std::thread::current().name().unwrap());
            let out = crate::screens::size_matrix::child(&test, &home).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
        }
        mod $name {
            use super::*;
            #[core::prelude::v1::test]
            #[ignore = "launched in an isolated home"]
            fn window() { crate::screens::text_bounds::run_window($body); }
        }
    };
}
#[cfg(test)]
pub(crate) use isolated_window;

#[cfg(test)]
pub(crate) fn run_window(check: fn(&mut crate::Backplane, &mut gpui::Context<crate::Backplane>, &mut tokio::sync::mpsc::Receiver<crate::hub::Command>)) {
    use gpui::prelude::*;
    gpui::enable_headless_windows();
    gpui::Application::headless().with_assets(crate::art::Assets).run(move |cx| {
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| test_app(w, cx, home.join("token")))).unwrap();
        window.update(cx, |a, _, cx| {
            let (tx, mut rx) = tokio::sync::mpsc::channel(32);
            a.tx = tx;
            check(a, cx, &mut rx);
        }).unwrap();
        cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
    });
}
