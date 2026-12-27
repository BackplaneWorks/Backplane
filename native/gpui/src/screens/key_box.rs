//! A masked box in Settings and the Save beside it, pressed in the app's real window (one that draws nowhere): the text of that row's box goes
//! to the hub, only that box is emptied, only after the hub's yes, and what went wrong is said at that row. The gateway form in Accounts keeps
//! its boxes until the hub's yes in the same way.
#[cfg(test)]
mod tests {
    use crate::{Backplane, art, hub::{Command, Event}, screens::{accounts, settings::{self, Btn}, size_matrix::child, text_bounds::test_app}};
    use core::prelude::v1::test;
    use gpui::*;
    use serde_json::{Value, json};

    const KEY: &str = "made-up-key-4711";
    const OTHER: &str = "made-up-other-0815";

    #[test]
    fn a_masked_box_is_saved_by_the_button_of_its_own_row() {
        let o = child("screens::key_box::tests::pressed_in_a_window", &crate::tmp::dir("key-box-home")).output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(o.status.success(), "{said}");
        assert!(!said.contains(KEY) && !said.contains(OTHER), "a typed key is in the window's own output");
    }

    #[test]
    fn the_gateway_form_keeps_its_boxes_until_the_hubs_yes() {
        let home = crate::tmp::dir("gateway-box-home");
        let o = child("screens::key_box::tests::a_gateway_added_in_a_window", &home).output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(o.status.success(), "{said}");
        assert!(!said.contains(KEY) && !said.contains(OTHER), "a typed key is in the window's own output");
        let (mut dirs, mut files) = (vec![home.to_path_buf()], 0);
        while let Some(d) = dirs.pop() { for e in std::fs::read_dir(d).unwrap().flatten() {
            let (p, kind) = (e.path(), e.file_type().unwrap());
            if kind.is_dir() { dirs.push(p); } else if kind.is_file() { files += 1; let b = std::fs::read(&p).unwrap();
                for k in [KEY, OTHER] { assert!(!b.windows(k.len()).any(|w| w == k.as_bytes()), "a typed key is on the disk, in {}", p.display()); } }
        } }
        assert!(files > 0, "the window wrote nothing: this looked at no file");
    }

    #[test]
    #[ignore = "opens a window: the_gateway_form_keeps_its_boxes_until_the_hubs_yes runs it in a home of its own"]
    fn a_gateway_added_in_a_window() {
        gpui::enable_headless_windows();
        let token = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(1200.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token); (a.pair, a.usable, a.tx) = (None, true, tx);
                a.receive(Event::Picture(json!({"shown": {"thread": {"id": "t1", "entries": []}, "settings": page()}}), Default::default()), cx);
                a.receive(Event::Status("Connected".into()), cx);
                accounts::open_page(&mut a, cx);
                (a.screens.acct.gw_open, a.screens.acct.gw_provider) = (true, "claude".into());
                a
            })).unwrap();
            let fill = |cx: &mut App, texts: [&str; 3]| window.update(cx, |a, _, cx| {
                let st = &a.screens.acct;
                for (e, t) in [&st.label, &st.gw_url, &st.gw_key].map(|e| e.clone().unwrap()).into_iter().zip(texts) { e.update(cx, |i, cx| i.set(t.into(), cx)); }
            }).unwrap();
            let boxes = |cx: &mut App| window.update(cx, |a, _, cx| {
                let st = &a.screens.acct;
                ([&st.label, &st.gw_url, &st.gw_key].map(|e| e.as_ref().unwrap().read(cx).content.to_string()), st.gw_open, st.gw_wait.is_some())
            }).unwrap();
            let notice = |cx: &mut App| window.update(cx, |a, _, _| a.screens.acct.notice.clone()).unwrap();
            let press = |cx: &mut App| window.update(cx, |a, _, cx| accounts::add_gateway(a, cx)).unwrap();
            let tell = |cx: &mut App, e: Event| window.update(cx, |a, _, cx| a.receive(e, cx)).unwrap();
            // the Add requests since the last look: their keys. Nothing else may carry one.
            let mut sent = || { let mut out = vec![]; while let Ok(c) = rx.try_recv() {
                assert!(!format!("{c:?}").contains("made-up"), "a typed key can be read in what is sent");
                if let Command::Rpc(m, p, tag) = c { if m == "accounts" && p.0["op"] == "add" { assert_eq!(tag, accounts::GATEWAY_TAG); out.push(p.0["key"].as_str().unwrap().to_string()); } } } out };
            let typed = ["Mine", "https://gateway.example/api", KEY];
            let full = |b: ([String; 3], bool, bool), waits: bool| b.0 == typed.map(String::from) && b.1 && b.2 == waits;
            let snap = |error: &str| json!({"version": 1, "profiles": [], "attempts": [], "error": error});
            sent();

            // not answered yet: the boxes stand, and a second press sends nothing
            fill(cx, typed); press(cx); assert!(sent() == [KEY]); assert!(full(boxes(cx), true), "kept until the answer");
            press(cx); assert!(sent().is_empty(), "one press under way is one account");

            // refused, as the hub does it: a snapshot that names the error, under an ok
            tell(cx, Event::Data(accounts::GATEWAY_TAG, snap("The gateway address is wrong."))); tell(cx, Event::Rpc(accounts::GATEWAY_TAG, true, String::new()));
            assert!(full(boxes(cx), false), "a refusal keeps the boxes"); assert_eq!(notice(cx), "The gateway address is wrong.");
            // refused at the door: no snapshot
            press(cx); assert!(sent().len() == 1);
            tell(cx, Event::Data(accounts::GATEWAY_TAG, Value::Null)); tell(cx, Event::Rpc(accounts::GATEWAY_TAG, false, "Not from here.".into()));
            assert!(full(boxes(cx), false)); assert_eq!(notice(cx), "Not from here.");

            // the line goes before the answer: the boxes stand, it is said, and nothing goes out until it is back
            press(cx); assert!(sent().len() == 1);
            tell(cx, Event::Error("gone".into())); assert!(full(boxes(cx), false), "a lost line keeps the boxes");
            assert_eq!(notice(cx), "The hub is not reachable. Try again.");
            press(cx); assert!(sent().is_empty(), "a press with no line does not wait for one"); assert!(full(boxes(cx), false));
            tell(cx, Event::Status("Connected".into())); press(cx); assert!(sent() == [KEY], "and it goes again once the line is back");

            // the yes: emptied and shut
            tell(cx, Event::Data(accounts::GATEWAY_TAG, snap(""))); tell(cx, Event::Rpc(accounts::GATEWAY_TAG, true, String::new()));
            let (texts, open, waits) = boxes(cx); assert!(texts.iter().all(String::is_empty) && !open && !waits, "emptied once the hub has it"); assert!(notice(cx).is_empty());

            // a yes for one key does not take another that was pasted meanwhile; another request's snapshot is no answer to this one
            window.update(cx, |a, _, _| a.screens.acct.gw_open = true).unwrap();
            fill(cx, typed); press(cx); tell(cx, Event::Data("acct", snap(""))); assert!(full(boxes(cx), true), "a list is not the yes");
            fill(cx, ["", "", OTHER]); tell(cx, Event::Data(accounts::GATEWAY_TAG, snap("")));
            let (texts, open, _) = boxes(cx); assert!(texts[2] == OTHER && open, "what was pasted since stays");
            // the parent looks through what the window has written: a draft, so there is something
            window.update(cx, |a, _, _| { a.screens.drafts.set("t1", "words"); a.screens.drafts.flush() }).unwrap();
            std::process::exit(0);
        });
    }

    fn save(value: &str) -> Value { json!({"label": "Save", "action": "secret-save", "value": value, "on": true}) }
    fn masked(name: &str) -> Value { json!({"name": name, "hint": "Key", "secret": true, "vault": true, "value": ""}) }
    /// Voice's page with TypeSafe's row as the hub sends it (a second box and more buttons), an MCP server's key, and a box no window has heard of.
    fn page() -> Value {
        json!({"rows": [
            {"label": "Voice & Audio", "note": "", "pageId": "voice", "buttons": [{"label": "‹ Settings", "action": "settings-page", "value": "", "on": false}]},
            {"label": "Jev row", "note": "Needs a key.", "fields": [masked("tskey"), {"name": "vjevmodel", "hint": "jev", "secret": false, "value": ""}],
                "buttons": [save("typesafe-api-key\u{1f}for dictation"), {"label": "Use Jev", "action": "setting", "value": "voice.eot.jev=on", "on": false}, {"label": "Save model", "action": "voice-jev-model", "value": "", "on": false}]},
            {"label": "Server row", "note": "", "fields": [masked("msec.mcp-a-token")], "buttons": [save("mcp-a-token\u{1f}MCP server a\u{1f}")]},
            {"label": "Later row", "note": "", "fields": [masked("nobodys")], "buttons": [save("later-key\u{1f}\u{1f}")]},
        ]})
    }

    #[test]
    #[ignore = "opens a window: a_masked_box_is_saved_by_the_button_of_its_own_row runs it in a home of its own"]
    fn pressed_in_a_window() {
        gpui::enable_headless_windows(); gpui::audit::enable();
        let token = crate::tmp::dir("key-box").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(1200.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token); (a.pair, a.usable, a.tx) = (None, true, tx);
                a.receive(Event::Picture(json!({"shown": {"thread": {"id": "t1", "entries": []}, "settings": page()}}), Default::default()), cx);
                a
            })).unwrap();
            let type_in = |cx: &mut App, field: &str, text: &str| window.update(cx, |a, _, cx| { let i = a.screens.fields[field].input.clone(); i.update(cx, |i, cx| i.set(text.into(), cx)); }).unwrap();
            let text = |cx: &mut App, field: &str| window.update(cx, |a, _, cx| a.screens.fields[field].input.read(cx).content.to_string()).unwrap();
            let press = |cx: &mut App, value: &str| window.update(cx, |a, _, cx| settings::on_press(a, &Btn { label: "Save".into(), action: "secret-save".into(), value: value.into(), on: true }, cx)).unwrap();
            // what went out since the last look: the requests with a value in them; nothing else may carry a typed key
            let mut sent = || { let mut out = vec![]; while let Ok(c) = rx.try_recv() {
                assert!(!format!("{c:?}").contains("made-up"), "a typed key can be read in what is sent beside the request");
                if let Command::Rpc(m, p, tag) = c { if m == "secret.set" { out.push((p.0["name"].as_str().unwrap().to_string(), p.0["value"].as_str().unwrap().to_string(), tag)); } } } out };
            let answer = |cx: &mut App, tag: &'static str, ok: bool, why: &str| window.update(cx, |a, _, cx| a.receive(Event::Rpc(tag, ok, why.into()), cx)).unwrap();
            // the words drawn, each with its height in the window
            let drawn = |cx: &mut App| -> Vec<(String, f64)> {
                for _ in 0..2 { AnyWindowHandle::from(window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap(); }
                let f: Value = serde_json::from_str(&gpui::audit::take()).unwrap();
                f["recs"].as_array().unwrap().iter().filter(|r| r["k"] == "t").filter_map(|r| Some((r["s"].as_str()?.to_string(), r["b"][1].as_f64()?))).collect()
            };
            let said_at = |cx: &mut App, why: &str| -> String {
                let d = drawn(cx); assert!(!d.iter().any(|(t, _)| t.contains("made-up")), "a masked box shows its text");
                let y = d.iter().find(|(t, _)| t.contains(why)).unwrap_or_else(|| panic!("“{why}” is not drawn: {d:?}")).1;
                d.iter().filter(|(t, at)| t.ends_with(" row") && *at < y).max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0.clone()).unwrap_or_default()
            };
            let (jev, server, later) = ("typesafe-api-key\u{1f}for dictation", "mcp-a-token\u{1f}MCP server a\u{1f}", "later-key\u{1f}\u{1f}");

            // an empty box sends nothing and says so, at its row
            press(cx, jev); assert!(sent().is_empty(), "an empty box sends nothing");
            assert_eq!(said_at(cx, "Paste the secret first."), "Jev row");

            // the row's own text goes, whatever the others hold; it stays in the box until the hub has it
            type_in(cx, "tskey", KEY); type_in(cx, "msec.mcp-a-token", OTHER);
            press(cx, jev); let s = sent(); assert_eq!(s.len(), 1);
            assert!(s[0].0 == "typesafe-api-key" && s[0].1 == KEY, "the box beside the button is what is saved");
            assert!(text(cx, "tskey") == KEY, "kept until the answer");

            // refused: the text stays, and why is said at that row
            answer(cx, s[0].2, false, "The vault is locked"); assert!(text(cx, "tskey") == KEY);
            assert_eq!(said_at(cx, "The vault is locked"), "Jev row");

            // Enter is the Save; two are under way at once and answered the other way round: each answer empties its own box
            window.update(cx, |a, _, cx| settings::submit(a, "tskey", cx)).unwrap();
            press(cx, server); let s = sent(); assert_eq!(s.len(), 2, "Enter saves, as the button does");
            assert!(s[0].1 == KEY && s[1].0 == "mcp-a-token" && s[1].1 == OTHER);
            answer(cx, s[1].2, true, ""); assert!(text(cx, "msec.mcp-a-token").is_empty() && text(cx, "tskey") == KEY, "only the box that was saved is emptied");
            answer(cx, s[0].2, true, ""); assert!(text(cx, "tskey").is_empty(), "emptied once the hub has it");
            assert!(!drawn(cx).iter().any(|(t, _)| t.contains("The vault is locked")), "the refusal goes with the next Save");

            // a box added later needs no list here
            type_in(cx, "nobodys", KEY); press(cx, later); let s = sent(); assert!(s.len() == 1 && s[0].0 == "later-key" && s[0].1 == KEY);
            std::process::exit(0);
        });
    }
}
