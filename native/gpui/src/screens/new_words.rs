//! New thread is pressed and the person types on at once. Until the hub has made the thread (its disk may be slow) the thread that was open is still
//! on show, and its box takes the letters. They are meant for the new thread: they go into its box when it opens, and Enter pressed meanwhile sends
//! them to it; so do the files dropped. The thread that was open gets back the draft it had.
use super::{attach::raw_id, composer::ComposerEvent};
use crate::{hub::Command, Backplane};
use gpui::Context;

/// What the box held when the thread was asked for.
pub struct NewWords { thread: String, page: Option<String>, before: String, /** Enter was pressed on these words: they go as the new thread's first message */ sent: Option<String>, /** pasted or dropped meanwhile: uploaded once it is known to which thread */ files: Vec<ComposerEvent> }

/// What was typed into a box that held `before`, at one place (the start, the end or between). None when nothing was added or `before` itself was changed.
pub fn typed<'a>(before: &str, now: &'a str) -> Option<&'a str> {
    let head: usize = before.chars().zip(now.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    // (a pasted picture belongs to the thread it was pasted in, so words with its mark stay there)
    now[head..].strip_suffix(&before[head..]).filter(|t| !t.trim().is_empty() && !t.contains("[Image "))
}

impl Backplane {
    /// A thread (or a project with its first thread) is being made on the person's say: the first new thread row to appear is opened.
    pub fn arm_new(&mut self, cx: &mut Context<Self>) {
        // (pressed twice: what was typed since the first press is for the new thread too)
        if self.arm_new.is_none() || !self.new_words_here() {
            self.end_new_words(cx);
            let before = self.input.read(cx).content.to_string();
            self.screens.new_words = Some(NewWords { thread: raw_id(&self.selected).to_string(), page: self.project_page.clone(), before, sent: None, files: vec![] });
        }
        self.arm_new = Some((std::time::Instant::now(), self.thread_ids().into_iter().collect()));
    }
    fn new_words_here(&self) -> bool { self.screens.new_words.as_ref().is_some_and(|w| w.thread == raw_id(&self.selected) && w.page == self.project_page) }
    /// Enter was pressed on words for a thread the hub has not named yet: only its answer opens that thread, not a new row in the lists (which can be another's).
    pub(crate) fn new_words_sent(&self) -> bool { self.new_words_here() && self.screens.new_words.as_ref().is_some_and(|w| w.sent.is_some()) }
    /// Enter while the new thread is being made. True: the words are for it and wait in the box (a command waits too, and is not run by itself).
    pub(crate) fn hold_for_new(&mut self, text: &str) -> bool {
        if !self.new_words_open() { return false }
        let Some(w) = self.screens.new_words.as_mut() else { return false };
        let Some(t) = typed(&w.before, text) else { return false };
        // (with a file: as in any thread, a message does not go before its files are up)
        if !t.trim_start().starts_with('/') && w.files.is_empty() { w.sent = Some(t.to_string()); self.note = crate::i18n::trs("Sending…"); }
        true
    }
    /// A file pasted or dropped while the new thread is being made. True: it waits for that thread.
    pub(crate) fn hold_file(&mut self, event: &ComposerEvent) -> bool {
        if !matches!(event, ComposerEvent::Image { .. } | ComposerEvent::Drawing(_) | ComposerEvent::Files(_)) || !self.new_words_open() { return false }
        let Some(w) = self.screens.new_words.as_mut() else { return false };
        w.files.push(event.clone());
        true
    }
    fn new_words_open(&self) -> bool { self.arm_new.is_some() && self.status == "Connected" && self.screens.projects.first_send.is_none() && self.new_words_here() }
    /// No thread comes, or the person went elsewhere: the words stay where they were typed, and the files go up to that thread.
    pub(crate) fn end_new_words(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.screens.new_words.take() else { return };
        if w.sent.is_some() { self.note.clear(); }
        let to = if w.page.is_some() { "" } else { &w.thread };
        for f in &w.files { self.attach_to(to, f, cx); }
    }
    /// The new thread opens, with the words typed since it was asked for.
    pub(crate) fn open_new(&mut self, id: String, cx: &mut Context<Self>) {
        let words = if self.arm_new.take().is_some() && self.new_words_here() { self.screens.new_words.take() } else { None };
        let now = self.input.read(cx).content.to_string();
        let Some(mut w) = words else { return self.select_id(id, cx) };
        let to = raw_id(&id).to_string();
        let files = std::mem::take(&mut w.files);
        if let Some(text) = typed(&w.before, &now) { self.open_with(id, w, text, cx); } else { self.select_id(id, cx); }
        for f in &files { self.attach_to(&to, f, cx); }
    }
    fn open_with(&mut self, id: String, w: NewWords, text: &str, cx: &mut Context<Self>) {
        self.screens.pending_draft = None;
        self.screens.popup_fast = None;
        if w.page.is_none() && !w.thread.is_empty() {
            self.screens.drafts.set(&w.thread, &w.before);
            let _ = self.tx.try_send(Command::Draft(w.before.clone()));
        }
        self.input.update(cx, |i, cx| i.set(w.before, cx));
        let to = raw_id(&id).to_string();
        self.select_id(id, cx);
        let rest = match w.sent.as_deref().and_then(|s| text.strip_prefix(s).map(|rest| (s, rest))) {
            Some((first, rest)) => {
                self.note.clear();
                let first = super::projects::first_item(&to, first);
                let _ = self.tx.try_send(super::projects::first_message(&first));
                self.screens.projects.sending.push(first);
                rest
            }
            None => text,
        };
        if !rest.trim().is_empty() { let rest = rest.to_string(); self.input.update(cx, |i, cx| i.set(rest, cx)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn only_what_was_added_at_one_place_is_the_new_threads() {
        assert_eq!(typed("", "hello"), Some("hello")); // i18n-ok: test
        assert_eq!(typed("a draft", "a draft, more"), Some(", more")); // i18n-ok: test
        assert_eq!(typed("a draft", "my a draft"), Some("my ")); // i18n-ok: test
        assert_eq!(typed("é😀", "éx😀"), Some("x")); // i18n-ok: test
        for (before, now) in [("a draft", "a draft"), ("a draft", ""), ("a draft", "a dra"), ("a draft", "another text"), ("", "  \n"), ("", "[Image 1] look")] { assert_eq!(typed(before, now), None, "{before:?} {now:?}"); } // i18n-ok: test
    }
    #[cfg(target_os = "linux")]
    #[test] fn words_typed_after_new_thread_go_to_the_new_thread() {
        let home = crate::tmp::dir("new-words-home");
        let o = crate::screens::size_matrix::child("screens::new_words::tests::typed_on_in_a_window", &home).env("BACKPLANE_GPUI_LOCAL", home.join("picker/local.json")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[cfg(target_os = "linux")]
    #[test] #[ignore = "opens a window: words_typed_after_new_thread_go_to_the_new_thread runs it in a home of its own"]
    fn typed_on_in_a_window() {
        use crate::hub::Event;
        use gpui::AppContext as _;
        type Cx<'a, 'b> = &'a mut gpui::Context<'b, Backplane>;
        gpui::enable_headless_windows();
        let folder = crate::tmp::dir("new-words");
        let token = folder.join("token");
        std::fs::write(&token, "standin").unwrap();
        gpui::Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            let window = cx.open_window(Default::default(), move |w, cx| cx.new(|cx| { let mut a = crate::screens::text_bounds::test_app(w, cx, token); (a.pair, a.usable) = (None, true); a })).unwrap();
            window.update(cx, |a, _, cx| {
                let (tx, mut out) = tokio::sync::mpsc::channel(256);
                a.tx = tx;
                let field = |a: &Backplane, cx: Cx| a.input.read(cx).content.to_string();
                let write = |a: &mut Backplane, t: &str, cx: Cx| a.input.update(cx, |i, cx| i.set(t.into(), cx));
                // the old thread is open with this draft, then New thread is pressed
                let press = |a: &mut Backplane, draft: &str, cx: Cx| {
                    a.status = "Connected".into(); // i18n-ok: test
                    a.data = serde_json::json!({"projects": [{"id": "p1", "threads": [{"id": "old"}, {"id": "other"}]}]});
                    a.select_id("old".into(), cx);
                    a.input.update(cx, |i, cx| i.set(draft.into(), cx));
                    a.new_chat(cx);
                };
                let made = |a: &mut Backplane, id: &str, cx: Cx| a.receive(Event::Data("created", serde_json::json!(id)), cx);
                // every message on its way: (thread, text); one for the thread on show has no name
                let mut sent = |a: &mut Backplane| {
                    let mut v: Vec<(String, String)> = vec![];
                    while let Ok(c) = out.try_recv() { match c {
                        Command::Rpc(m, p, _) if m == "turn.start" => v.push((p.0["thread"].as_str().unwrap().into(), p.0["text"].as_str().unwrap().into())),
                        Command::Send(t) => v.push((String::new(), t)),
                        _ => {}
                    } }
                    for i in a.screens.unsent.items.iter() { v.push((i.thread.clone(), i.text.clone())); }
                    v
                };
                let none: Vec<(String, String)> = vec![];

                // typed on: the words are in the new thread's box, and the old thread has the draft it had
                for (n, (draft, now, words)) in [("", "hello wide", "hello wide"), ("half a thought", "half a thoughthello", "hello")].into_iter().enumerate() { // i18n-ok: test
                    let id = format!("new{n}");
                    press(a, draft, cx); write(a, now, cx); made(a, &id, cx);
                    assert_eq!((a.selected.as_str(), field(a, cx).as_str()), (id.as_str(), words));
                    assert_eq!(a.drafts.get("old").map(String::as_str).unwrap_or(""), draft);
                    assert_eq!(sent(a), none);
                }
                // Enter before the thread is there: nothing goes to the old one, all of it to the new one; what is typed after Enter stays in the box
                press(a, "", cx); write(a, "hello wide", cx); a.do_send(cx); // i18n-ok: test
                assert_eq!((sent(a), field(a, cx).as_str()), (none.clone(), "hello wide"));
                write(a, "hello wide and more", cx); // i18n-ok: test
                // (another thread's row that comes meanwhile is not the one)
                a.data["projects"][0]["threads"].as_array_mut().unwrap().push(serde_json::json!({"id": "stranger"}));
                a.adopt_new(cx); assert_eq!(a.selected, "old");
                made(a, "new3", cx);
                assert_eq!(sent(a), [("new3".to_string(), "hello wide".to_string())]);
                assert_eq!((a.selected.as_str(), field(a, cx).as_str()), ("new3", " and more"));
                assert!(!a.drafts.contains_key("old"));
                // pressed twice: the words typed between are the new thread's too
                press(a, "", cx); write(a, "one", cx); a.new_chat(cx); write(a, "one two", cx); made(a, "new4", cx); // i18n-ok: test
                assert_eq!(field(a, cx), "one two"); // i18n-ok: test
                // a command is not run in the old thread; it waits in the new thread's box
                press(a, "", cx); write(a, "/help", cx); assert!(a.hold_for_new("/help")); made(a, "new5", cx);
                assert_eq!((sent(a), field(a, cx).as_str()), (none.clone(), "/help"));
                // a file dropped meanwhile goes to the new thread, and Enter does not send the words without it
                a.screens.attacher.target = Some(crate::screens::attach::Target { addr: "127.0.0.1:1".into(), tls: false, token: "standin".into() });
                let file = |a: &mut Backplane, cx: Cx| a.attach_event(&ComposerEvent::Files(vec!["/nowhere/a.png".into()]), cx);
                let went = |a: &mut Backplane| std::mem::take(&mut a.screens.attacher.batches).into_iter().map(|b| b.thread).collect::<Vec<_>>();
                press(a, "", cx); write(a, "see this", cx); file(a, cx); assert!(went(a).is_empty()); a.do_send(cx); made(a, "new7", cx); // i18n-ok: test
                assert_eq!((went(a), sent(a), field(a, cx).as_str()), (vec!["new7".to_string()], none.clone(), "see this")); // i18n-ok: test
                press(a, "", cx); file(a, cx); a.receive(Event::Data("make-refused", serde_json::json!("no")), cx); // i18n-ok: test
                assert_eq!(went(a), ["old"]);
                press(a, "", cx); file(a, cx); a.select_id("other".into(), cx);
                assert_eq!(went(a), ["old"]);
                // refused: the words stay in the box, nothing is sent, and Enter is the old thread's again
                press(a, "", cx); write(a, "stay", cx); a.do_send(cx); // i18n-ok: test
                a.receive(Event::Data("make-refused", serde_json::json!("no")), cx); // i18n-ok: test
                assert_eq!((sent(a), field(a, cx).as_str()), (none.clone(), "stay"));
                assert!(!a.hold_for_new("stay")); // i18n-ok: test
                // another thread was pressed meanwhile: what was typed is the draft of the thread it was typed in
                press(a, "", cx); write(a, "for old", cx); a.select_id("other".into(), cx); made(a, "new6", cx); // i18n-ok: test
                assert_eq!(a.drafts.get("old").map(String::as_str), Some("for old")); // i18n-ok: test
                assert_eq!(sent(a), none);
            }).unwrap();
            std::process::exit(0);
        });
    }
}
