//! The place on the screen and the box that has the keys are the same: one rule for every way of getting somewhere. A room, another machine's bot and a
//! bot's page are drawn over the open thread, whose message box is still there under them: words typed into it went to a thread nobody could see.
use crate::{Backplane, string};
use gpui::{Context, Entity, FocusHandle, Focusable};
use serde_json::Value;

/// Who has the keys on the main page: the message box, a room's or another machine's bot's box (its field), or no box (a bot's Memory, Settings…).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keys { Message, Field(&'static str), Page }
/// By what is drawn (ui.rs, bots.rs `page`): a project's page over all, else the open room or bot, else the thread.
pub fn keys(data: &Value, page: Option<&str>) -> Keys {
    if crate::ui::has_home(data, page) { return Keys::Message }
    match data["bot"]["kind"].as_str() {
        Some("room") => Keys::Field("rpost"),
        Some("remote") => Keys::Field("rtext"),
        Some("bot") if data["bot"]["tab"].as_str().unwrap_or("chat") != "chat" => Keys::Page,
        _ => Keys::Message,
    }
}
/// The name a half-written post is kept under, beside the threads' drafts; "" with no such box. (A thread's id has no colon.)
pub fn post_key(bot: &Value) -> String {
    let id = string(bot, "id");
    match bot["kind"].as_str() { Some("room" | "remote") if !id.is_empty() => format!("room:{}", super::attach::raw_id(&id)), _ => String::new() }
}

impl Backplane {
    pub(crate) fn keys_go(&self) -> Keys { keys(&self.data, self.project_page.as_deref()) }
    /// The box on the screen; None on a page without one.
    pub(crate) fn shown_box(&self) -> Option<Entity<super::composer::Composer>> {
        match self.keys_go() { Keys::Message => Some(self.input.clone()), Keys::Field(n) => self.screens.fields.get(n).map(|s| s.input.clone()), Keys::Page => None }
    }
    /// What is drawn over the whole page and takes the keys from it, topmost first: the shortcuts sheet, Improvements, Settings, the folder picker,
    /// a New bot, New room or swarm form. Without this the message box under it kept them: Enter on the shortcuts sheet sent the half-written message.
    pub(crate) fn over_focus(&self, cx: &Context<Self>) -> Option<FocusHandle> {
        if self.screens.keysheet { return Some(self.screens.keysheet_focus.clone()) }
        if let Some(h) = super::improvements::first_field(self, cx) { return Some(h) }
        if super::settings::is_open(self) { return Some(self.screens.settings_focus.clone()) }
        if self.data["folders"].is_object() { return self.screens.projects.folder.as_ref().map(|i| i.focus_handle(cx)) }
        let form = ["newBot", "newRoom", "newSwarm"].iter().any(|f| self.data[*f].is_object()) && !self.data["renaming"].is_object();
        form.then(|| self.screens.fields.get(&super::bots::focus_target(&self.data)).map(|s| s.input.focus_handle(cx))).flatten()
    }
    pub(crate) fn shown_focus(&self, cx: &Context<Self>) -> FocusHandle {
        if let Some(h) = self.over_focus(cx) { return h }
        self.shown_box().map_or_else(|| self.screens.root_focus.clone(), |i| i.focus_handle(cx))
    }
    /// The post box is one box for every room: on another room it gets that room's own words.
    pub(crate) fn post_box_follows(&mut self, cx: &mut Context<Self>) {
        let of = post_key(&self.data["bot"]);
        if self.screens.drafts.post_of == of { return }
        self.screens.drafts.post_of = of.clone();
        let Some(input) = ["rpost", "rtext"].iter().find_map(|n| self.screens.fields.get(*n)).map(|s| s.input.clone()).filter(|_| !of.is_empty()) else { return };
        let words = self.drafts.get(&of).cloned().unwrap_or_default();
        if input.read(cx).content.to_string() != words { input.update(cx, |i, cx| i.set(words, cx)); }
    }
    /// The words in the post box changed: they are kept for its room.
    pub(crate) fn post_typed(&mut self, field: &str, text: &str) {
        if !matches!(field, "rpost" | "rtext") || self.screens.drafts.post_of.is_empty() { return }
        let of = self.screens.drafts.post_of.clone();
        if self.drafts.get(&of).map_or(text.is_empty(), |d| d == text) { return }
        if text.is_empty() { self.drafts.remove(&of); } else { self.drafts.insert(of.clone(), text.to_string()); }
        self.screens.drafts.set(&of, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    #[test] fn the_keys_belong_to_the_place_that_is_drawn() {
        let p = json!([{"id": "h|p1", "threads": []}]);
        let on = |bot: Value, page: Option<&str>| keys(&json!({"projects": p, "bot": bot, "thread": {"id": "t1"}}), page);
        assert_eq!(on(Value::Null, None), Keys::Message);
        assert_eq!(on(json!({"kind": "room", "id": "a"}), None), Keys::Field("rpost"));
        assert_eq!(on(json!({"kind": "remote", "id": "a"}), None), Keys::Field("rtext"));
        assert_eq!((on(json!({"kind": "bot", "tab": "chat"}), None), on(json!({"kind": "bot"}), None), on(json!({"kind": "bot", "tab": "memory"}), None)), (Keys::Message, Keys::Message, Keys::Page));
        assert_eq!(on(json!({"kind": "room", "id": "a"}), Some("p1")), Keys::Message, "a project's page is drawn over the room, with its own box");
        assert_eq!(on(json!({"kind": "room", "id": "a"}), Some("gone")), Keys::Field("rpost"), "no such project: the room is what is drawn");
    }
}
#[cfg(all(test, target_os = "linux"))]
mod window_tests {
    use crate::{Backplane, art, hub::Event, screens::{size_matrix::child, text_bounds::test_app}};
    use core::prelude::v1::test;
    use gpui::*;
    use serde_json::{Value, json};

    #[test] fn what_is_typed_goes_to_the_place_on_the_screen() {
        let o = child("screens::shown::window_tests::pressed_in_a_window", &crate::tmp::dir("shown-home")).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
    #[test]
    #[ignore = "run by what_is_typed_goes_to_the_place_on_the_screen, in a home of its own"]
    fn pressed_in_a_window() {
        gpui::enable_headless_windows(); gpui::audit::enable();
        let home = crate::tmp::dir("shown"); let token = home.join("unused");
        // what a window before this one kept
        std::fs::write(crate::screens::place::beside_credential(&token, "gpui-drafts.json"), r#"{"room:ra":"from before","":"1"}"#).unwrap();
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(1000.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token); (a.pair, a.usable) = (None, true); a
            })).unwrap();
            // what the hub says; the words then drawn, and which box has the keys: the message box ("message"), a room's ("rpost"), or none
            let show = |cx: &mut App, thread: Value, bot: Value| window.update(cx, |a, _, cx| a.receive(Event::Picture(json!({"shown": {"projects": [{"id": "h|p1", "name": "P", "threads": [{"id": "h|t1", "title": "one"}, {"id": "h|t2", "title": "two"}]}], "thread": thread, "bot": bot}}), Default::default()), cx)).unwrap();
            let thread = |id: &str| json!({"id": id, "title": format!("thread {id}"), "entries": []});
            let room = |id: &str| json!({"kind": "room", "id": id, "name": format!("hall {id}"), "title": format!("hall {id}"), "posts": []});
            let look = |cx: &mut App| -> (String, &'static str) {
                for _ in 0..2 { AnyWindowHandle::from(window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap(); }
                let f: Value = serde_json::from_str(&gpui::audit::take()).unwrap();
                let words = f["recs"].as_array().unwrap().iter().filter(|r| r["k"] == "t").filter_map(|r| r["s"].as_str()).collect::<Vec<_>>().join("\n");
                let has = window.update(cx, |a, w, cx| {
                    if a.input.focus_handle(cx).is_focused(w) { "message" } else if a.screens.fields.get("rpost").is_some_and(|s| s.input.focus_handle(cx).is_focused(w)) { "rpost" } else { "none" } }).unwrap();
                (words, has)
            };
            let set = |cx: &mut App, field: &str, text: &str| window.update(cx, |a, _, cx| { let i = if field.is_empty() { a.input.clone() } else { a.screens.fields[field].input.clone() }; i.update(cx, |i, cx| i.set(text.into(), cx)); }).unwrap();
            let post = |cx: &mut App| window.update(cx, |a: &mut Backplane, _, cx| a.screens.fields["rpost"].input.read(cx).content.to_string()).unwrap();
            let back = |cx: &mut App| window.update(cx, |a, _, cx| { a.want_focus = true; cx.notify(); }).unwrap();

            // the window starts in the room: its box, made with the same picture, has the words from before; no list of the hub's names them, and none takes them away
            show(cx, Value::Null, room("ra")); assert_eq!(look(cx).1, "rpost"); assert_eq!(post(cx), "from before");
            show(cx, thread("t1"), Value::Null); assert_eq!(look(cx).1, "message");
            show(cx, Value::Null, room("ra")); assert_eq!(post(cx), "from before"); let (words, has) = look(cx);
            assert!(words.contains("hall ra"), "the room is drawn: {words}"); assert_eq!(has, "rpost");
            set(cx, "rpost", "half a post");
            // the palette or Settings shut: the keys go back to the room's box, not to the thread's under it
            back(cx); assert_eq!(look(cx).1, "rpost");
            // the thread's box took them some other way: not kept
            window.update(cx, |a, w, cx| { let f = a.input.focus_handle(cx); f.focus(w); cx.notify(); }).unwrap(); assert_eq!(look(cx).1, "rpost");

            // a thread is pressed, and the hub says nothing yet: the thread is what is drawn, and its box has the keys and no words of the room's
            window.update(cx, |a, _, cx| a.select_id("h|t2".into(), cx)).unwrap(); let (words, has) = look(cx);
            assert!(!words.contains("hall ra"), "the room is still drawn: {words}"); assert_eq!(has, "message");
            window.update(cx, |a, _, cx| { assert_eq!(a.selected, "t2"); assert_eq!(a.input.read(cx).content.to_string(), ""); }).unwrap();
            set(cx, "", "half a message"); look(cx);

            // each room has its own words, and the thread its own
            show(cx, thread("t2"), Value::Null); assert_eq!(look(cx).1, "message");
            show(cx, Value::Null, room("rb")); assert_eq!(look(cx).1, "rpost"); assert_eq!(post(cx), "", "another room's words");
            set(cx, "rpost", "for b");
            show(cx, Value::Null, room("ra")); look(cx); assert_eq!(post(cx), "half a post");
            show(cx, Value::Null, room("rb")); look(cx); assert_eq!(post(cx), "for b");
            // Edit on a refused post of a room that is no longer open: after that room's own words, not in this box
            window.update(cx, |a, _, cx| { let msg = a.screens.unsent_rooms.push_room("ra", "refused", vec![], 1); a.edit_unsent(&msg, cx); }).unwrap(); look(cx); assert_eq!(post(cx), "for b");
            show(cx, Value::Null, room("ra")); look(cx); assert_eq!(post(cx), "half a post\n\nrefused"); set(cx, "rpost", "half a post"); look(cx);
            window.update(cx, |a, _, cx| a.select_id("h|t2".into(), cx)).unwrap(); look(cx);
            window.update(cx, |a, _, cx| assert_eq!(a.input.read(cx).content.to_string(), "half a message")).unwrap();

            // a project's page over a room has its own box; a bot's Memory has none
            show(cx, Value::Null, room("ra")); look(cx);
            window.update(cx, |a, _, cx| a.open_project("p1".into(), cx)).unwrap(); assert_eq!(look(cx).1, "message");
            window.update(cx, |a, _, cx| a.go("room", "rb".into(), cx)).unwrap(); assert_eq!(look(cx).1, "rpost", "the page is gone and the room under it is drawn");
            show(cx, thread("t9"), json!({"kind": "bot", "id": "b1", "name": "bot", "tab": "memory"})); back(cx); assert_eq!(look(cx).1, "none");
            std::process::exit(0);
        });
    }
}

/// What is drawn over the page has the keys, by whatever way they were handed out: nothing typed there reaches the message box under it.
#[cfg(all(test, target_os = "linux"))]
mod over_tests {
    use crate::{Backplane, art, hub::{Command, Event}, screens::{size_matrix::child, text_bounds::test_app}};
    use core::prelude::v1::test;
    use gpui::*;
    use serde_json::{Value, json};

    #[test] fn a_dialog_has_the_keys_and_gives_them_back() {
        let o = child("screens::shown::over_tests::dialogs_in_a_window", &crate::tmp::dir("over-home")).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
    #[test]
    #[ignore = "run by a_dialog_has_the_keys_and_gives_them_back, in a home of its own"]
    fn dialogs_in_a_window() {
        gpui::enable_headless_windows();
        let token = crate::tmp::dir("over").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            cx.bind_keys(crate::keys::bindings(&crate::local::Local::default()));
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(700.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token); (a.pair, a.usable, a.tx) = (None, true, tx); a.screens.unsent.live = true; a
            })).unwrap();
            let draw = |cx: &mut App| for _ in 0..3 { AnyWindowHandle::from(window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap(); };
            let show = |cx: &mut App, more: Value| {
                let mut v = json!({"projects": [{"id": "h|p1", "name": "P", "threads": [{"id": "h|t1", "title": "one"}]}], "thread": {"id": "t1", "title": "one", "entries": []}});
                for (k, x) in more.as_object().unwrap() { v[k] = x.clone(); }
                window.update(cx, |a, _, cx| a.receive(Event::Picture(json!({"shown": v}), Default::default()), cx)).unwrap(); draw(cx);
            };
            let key = |cx: &mut App, k: &str| {
                let keystroke = Keystroke::parse(k).unwrap();
                AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                    w.dispatch_event(PlatformInput::KeyDown(KeyDownEvent { keystroke: keystroke.clone(), is_held: false }), cx);
                    w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
                }).unwrap(); draw(cx);
            };
            let message = |cx: &mut App| window.update(cx, |a, w, cx| a.input.focus_handle(cx).is_focused(w)).unwrap();
            let text = |cx: &mut App| window.update(cx, |a, _, cx| (a.input.read(cx).content.to_string(), a.screens.unsent.items.len())).unwrap();
            let back = |cx: &mut App| { window.update(cx, |a, _, cx| { a.want_focus = true; cx.notify(); }).unwrap(); draw(cx); };
            let run = |cx: &mut App, f: fn(&mut Backplane, &mut Context<Backplane>)| { window.update(cx, |a, _, cx| { f(a, cx); cx.notify(); }).unwrap(); draw(cx); };
            let half = ("Half written".to_string(), 0);

            show(cx, json!({})); back(cx); assert!(message(cx));
            window.update(cx, |a, _, cx| a.input.update(cx, |i, cx| i.set("Half written".into(), cx))).unwrap(); draw(cx);

            // the shortcuts sheet: Enter and the arrows are not the message's under it, and the list moves
            key(cx, "f1"); assert!(!message(cx), "the sheet has the keys");
            let at = |cx: &mut App| window.update(cx, |a, _, _| -a.screens.keysheet_scroll.offset().y).unwrap();
            assert_eq!(at(cx), px(0.));
            key(cx, "enter"); key(cx, "down"); assert_eq!(text(cx), half, "Enter on the sheet sent the message under it, or Down took its words");
            let one = at(cx); assert!(one > px(0.), "Down moves the list");
            key(cx, "pagedown"); let two = at(cx); assert!(two > one + px(100.), "{one:?} {two:?}");
            key(cx, "end"); let end = at(cx); assert!(end > two); key(cx, "pagedown"); assert_eq!(at(cx), end, "not past its end");
            key(cx, "home"); assert_eq!(at(cx), px(0.)); key(cx, "up"); assert_eq!(at(cx), px(0.));
            while let Ok(c) = rx.try_recv() { if let Command::Action(a, v) = c { assert!(!(a == "view-kind" || a == "diff"), "{a} {v}"); } }
            key(cx, "d"); while let Ok(c) = rx.try_recv() { if let Command::Action(a, v) = c { assert!(a != "diff", "a letter opened a view under the sheet: {v}"); } }
            key(cx, "escape"); assert!(message(cx), "the message box has them again"); assert_eq!(text(cx), half);
            key(cx, "f1"); key(cx, "f1"); assert!(message(cx));

            // Settings, with Commands opened and shut over it
            run(cx, |a, cx| a.open_settings(cx)); assert!(!message(cx)); back(cx); assert!(!message(cx), "Commands shut over Settings: the keys went under it");
            key(cx, "enter"); assert_eq!(text(cx), half);
            run(cx, |a, cx| crate::screens::settings::close(a, cx)); assert!(message(cx), "shut before the hub answered");
            run(cx, |a, cx| a.open_settings(cx)); run(cx, |a, cx| a.open_settings(cx)); assert!(message(cx), "shut by the gear");
            show(cx, json!({"settings": {"rows": []}})); assert!(!message(cx)); show(cx, json!({"settings": null})); assert!(message(cx), "shut by the hub");

            // the forms: their first field, also when the message box was handed the keys after they opened (New room from Commands)
            for (form, data) in [("newRoom", json!({"name": "", "picks": []})), ("newBot", json!({"name": "", "persona": "", "provider": "claude", "providers": []}))] {
                show(cx, json!({form: data}));
                let first = crate::screens::bots::focus_target(&json!({form: {}}));
                let has = |cx: &mut App| window.update(cx, |a, w, cx| a.screens.fields[&first].input.focus_handle(cx).is_focused(w)).unwrap();
                back(cx); assert!(has(cx), "{form}: its field has the keys");
                window.update(cx, |a, w, cx| { let h = a.input.focus_handle(cx); h.focus(w); cx.notify(); }).unwrap(); draw(cx); assert!(has(cx), "{form}: not the message box under it");
                show(cx, json!({form: null})); assert!(message(cx), "{form} shut"); assert_eq!(text(cx), half);
            }

            // Commands' Find file: Files is asked for, and its search box has the keys once it is there
            run(cx, |a, cx| { a.want_focus = true; crate::screens::filesui::find_file(a, cx) });
            let mut asked = false; while let Ok(c) = rx.try_recv() { if let Command::Action(_, v) = c { asked |= v == "files"; } } assert!(asked, "Files was not asked for");
            show(cx, json!({"thread": {"id": "t1", "title": "one", "entries": [], "viewer": {"open": "files", "tabs": [], "files": {"rows": []}}}}));
            let filter = |cx: &mut App| window.update(cx, |a, w, cx| a.screens.files.filter.as_ref().is_some_and(|f| f.focus_handle(cx).is_focused(w))).unwrap();
            assert!(filter(cx), "the search box of Files has the keys");
            // with a file open there: back to the list, not the pane shut (then the next word went to the agent after all)
            show(cx, json!({"thread": {"id": "t1", "title": "one", "entries": [], "viewer": {"open": "text", "tabs": [{"value": "files", "label": "Files", "on": true}], "file": {"rel": "main.c"}}}}));
            while rx.try_recv().is_ok() {}
            run(cx, |a, cx| { a.want_focus = true; crate::screens::filesui::find_file(a, cx) });
            let mut asked = vec![]; while let Ok(c) = rx.try_recv() { if let Command::Action(a, v) = c { if a.starts_with("fm") || a.starts_with("view") { asked.push((a, v)); } } }
            assert_eq!(asked, [("fm".to_string(), String::new())]);
            show(cx, json!({"thread": {"id": "t1", "title": "one", "entries": [], "viewer": {"open": "files", "tabs": [], "files": {"rows": []}}}})); assert!(filter(cx), "its search box has the keys");
            let files = json!({"thread": {"id": "t1", "title": "one", "entries": [], "viewer": {"open": "files", "tabs": [], "files": {"rows": [
                {"label": "lamp.md", "value": "lamp.md", "action": "view", "kind": "text"}, {"label": "main.c", "value": "main.c", "action": "view", "kind": "text"}]}}}});
            back(cx); show(cx, files.clone()); assert!(message(cx), "only once");
            // in it: Down goes into the list, whose Enter opens the row; Enter opens the best match
            let hunt = |cx: &mut App, words: &str| { window.update(cx, |a, w, cx| { let f = a.screens.files.filter.clone().unwrap(); f.update(cx, |i, cx| i.set(words.into(), cx)); f.focus_handle(cx).focus(w); }).unwrap(); draw(cx); };
            let mut opened = || { let mut o = vec![]; while let Ok(c) = rx.try_recv() { if let Command::Action(a, v) = c { if a == "view" { o.push(v); } } } o };
            hunt(cx, "main"); opened(); key(cx, "down"); assert!(!filter(cx) && !message(cx));
            window.update(cx, |a, _, cx| a.screens.files.filter.clone().unwrap().update(cx, |_, cx| cx.notify())).unwrap(); draw(cx); // (its caret stops)
            assert_eq!(window.update(cx, |a, _, _| a.screens.files.sel).unwrap(), Some(0), "the first row is picked, and stays so");
            key(cx, "enter"); assert_eq!(opened(), ["main.c"]); assert!(message(cx), "not left on a list that has gone");
            hunt(cx, "main"); key(cx, "ctrl-k"); assert!(window.update(cx, |a, _, _| a.screens.palette.open).unwrap(), "Commands from the search"); key(cx, "escape"); assert!(message(cx));
            hunt(cx, ""); key(cx, "enter"); assert!(opened().is_empty() && filter(cx), "nothing typed, nothing opened");
            hunt(cx, "main"); key(cx, "enter"); assert_eq!(opened(), ["main.c"]); assert!(message(cx), "the list has gone: the message box has the keys"); assert_eq!(text(cx), half);
            show(cx, json!({}));

            // Improvements
            run(cx, |a, cx| { a.want_focus = true; crate::screens::improvements::toggle(a, cx) }); assert!(!message(cx), "its description box has the keys");
            key(cx, "escape"); assert!(message(cx)); assert_eq!(text(cx), half);
            std::process::exit(0);
        });
    }
}
