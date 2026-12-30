//! The queue above the composer (0.14's Qu.*): the messages waiting for the agent, as the hub words them (thread `queue` rows `{msg, tag, text, buttons}`
//! and `queued`, the rows not shown). A button is a composer action the hub turns into its queue request (session/composer.rs `act`): Steer or Send,
//! Up, Remove, and Resume on the first row of a held queue. Edit (back into the draft) is asked by the window itself (`edit`).
use crate::{hub::Command, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub struct Row { pub msg: String, pub tag: String, pub text: String, pub buttons: Vec<(String, String, String)>, pub delivery: Option<Value> }
pub fn rows(thread: &Value) -> Vec<Row> {
    thread["queue"].as_array().into_iter().flatten().filter(|r| r["msg"].is_string()).map(|r| Row { msg: string(r, "msg"), tag: string(r, "tag"), text: string(r, "text"),
        buttons: r["buttons"].as_array().into_iter().flatten().map(|b| (string(b, "label"), string(b, "action"), string(b, "value"))).filter(|b| !b.1.is_empty()).collect(),
        delivery: r.get("delivery").filter(|v| v.is_object()).cloned() }).collect()
}

/// A message on its way back into the draft: its thread, its words, and the requests that take it out.
pub struct Back { thread: String, msg: String, text: String, asked: Vec<u64> }
/// These requests' numbers: an answer is told from any other's by them.
const ASK: u64 = 1 << 52;
/// Edit on a message that waits for the agent (`q-edit`) or for its thread's machine (`o-edit`): the hub takes it out, and its words go into the box of the
/// thread they came from, whatever is on show by then. Asked as a view's action they went into the hub's draft of the thread, in an answer the window
/// drops once another thread is open.
pub fn edit(this: &mut Backplane, thread: &str, action: &str, value: &str, cx: &mut Context<Backplane>) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(ASK);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (thread, (msg, text)) = (super::attach::raw_id(thread), value.split_once('\u{1f}').unwrap_or((value, "")));
    let (m, p) = if action == "o-edit" { ("outbox.remove", json!({"of": thread, "msg": msg})) } else { ("queue.remove", json!({"thread": thread, "msg": msg})) };
    if this.tx.try_send(Command::Ask(m.into(), p, id)).is_err() { this.note = crate::i18n::trs("The hub is not reachable. Try again."); return cx.notify() }
    let backs = &mut this.screens.queue_backs;
    // pressed again before the answer: still one message
    if let Some(b) = backs.iter_mut().find(|b| b.msg == msg && b.thread == thread) { b.asked.push(id) } else { backs.push(Back { thread: thread.into(), msg: msg.into(), text: text.into(), asked: vec![id] }) }
    this.want_focus = true;
    cx.notify();
}
/// Words that came back to a draft, after what is there.
pub fn joined(held: &str, text: &str) -> String { if held.trim().is_empty() { text.to_string() } else { format!("{held}\n\n{text}") } }
/// Words go back to the thread they were for: its box when it is on show, else its draft. Never another thread's.
pub fn words_back(this: &mut Backplane, thread: String, text: &str, cx: &mut Context<Backplane>) {
    if text.is_empty() { return }
    if thread == super::glue::box_thread(&this.selected, this.project_page.is_some()) { return this.unsent_to_draft(text, cx) }
    let all = joined(this.drafts.get(&thread).map_or("", |d| d.as_str()), text);
    this.screens.drafts.set(&thread, &all);
    this.drafts.insert(thread, all);
}
/// The hub's answer to `edit`. True when it was one of ours.
pub fn answered(this: &mut Backplane, id: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    if id >> 48 != ASK >> 48 { return false }
    let Some(i) = this.screens.queue_backs.iter().position(|b| b.asked.contains(&id)) else { return true };
    if reply["ok"] == true {
        let Back { thread, text, .. } = this.screens.queue_backs.remove(i);
        words_back(this, thread, &text, cx);
    } else {
        let b = &mut this.screens.queue_backs[i];
        b.asked.retain(|a| *a != id);
        if b.asked.is_empty() { this.screens.queue_backs.remove(i); }
        this.note = crate::i18n::trs(&crate::hub::rpc_error(reply));
    }
    cx.notify();
    true
}

pub fn strip(cx: &mut Context<Backplane>, light: bool, thread: &Value, unsent: &[Value]) -> Option<AnyElement> {
    // this window's own unsent messages (unsent.rs) first: they were written before anything the hub holds
    let mut rs = rows(&json!({"queue": unsent})); rs.extend(rows(thread));
    if rs.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let more = string(thread, "queued"); let of = string(thread, "id");
    Some(div().id("queue-strip").border_1().border_color(c("line")).bg(c("panel")).flex().flex_col().text_size(crate::scale::tpx(12.))
        .children(rs.into_iter().enumerate().map(|(i, r)| {
            let edit_val = r.buttons.iter().find(|b| b.1 == "o-edit").map(|b| b.2.clone()).unwrap_or_else(|| format!("{}\u{1f}{}", r.msg, r.text));
            let remove_val = r.msg.clone();
            let delivery_el = r.delivery.as_ref().and_then(|d| super::delivery_ladder::row_el(cx, light, i, d, edit_val, remove_val));
            let line = crate::ui::action_row().id(("queue-row", i)).gap_2().px_2().py(px(3.)).when(i > 0, |d| d.border_t_1().border_color(c("line")))
                .child(crate::ui::compact_action().min_w(crate::scale::tpx(56.)).text_size(crate::scale::tpx(10.)).text_color(c("faint")).child(crate::i18n::trs(&r.tag).to_uppercase()))
                // w_0: a long line must not size the composer's column by its unwrapped width (the draft box then stopped growing and its text ran under the chips)
                .child(div().flex_1().w_0().min_w(crate::scale::tpx(56.)).truncate().child(r.text))
                .children(r.buttons.into_iter().map(|(label, action, value)| {
                    let of = of.clone();
                    crate::ui::compact_action().id(SharedString::from(format!("q-{i}-{action}"))).px_2().border_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer()
                        .hover(|s| s.bg(c("raise")).text_color(c("text"))).child(crate::i18n::trs(&label))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // the window's own (unsent.rs): Retry resends with the same id; Edit puts the text back after the draft; Remove drops it
                            if action == "u-retry" {
                                this.retry_unsent(&value, cx);
                                return;
                            }
                            if action == "u-edit" || action == "u-remove" {
                                if action == "u-edit" { this.edit_unsent(&value, cx); } else { this.dismiss_unsent(&value, cx); }
                                return;
                            }
                            if action == "q-edit" || action == "o-edit" { return edit(this, &of, &action, &value, cx) }
                            let _ = this.tx.try_send(Command::Action(action.clone(), value.clone())); cx.notify();
                        }))
                }));
            div().flex().flex_col().child(line).children(delivery_el).into_any_element()
        }).collect::<Vec<_>>())
        .when(!more.is_empty(), |d| d.child(div().px_2().py(px(2.)).border_t_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(more)))
        .into_any_element())
}


#[cfg(target_os = "linux")] // windows that draw nowhere are the Linux client's
#[cfg(test)]
mod window_tests {
    use crate::{art, hub::{Command, Event}, screens::{size_matrix::child, text_bounds::test_app}, Backplane};
    use core::prelude::v1::test;
    use gpui::*;
    use serde_json::{json, Value};
    use tokio::sync::mpsc::{channel, Receiver};

    #[test] fn a_message_taken_back_keeps_its_words_and_its_thread() {
        let o = child("screens::queue::window_tests::edits_in_a_window", &crate::tmp::dir("queue-home")).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
    /// What the hub gets when Edit is pressed, and how it is answered. A `view.action` (None) is answered with the session of the thread it was pressed in,
    /// and the window drops that once another thread is open.
    fn asked(rx: &mut Receiver<Command>) -> Vec<(String, Option<u64>)> {
        std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|c| match c {
            Command::Ask(m, p, id) if m == "queue.remove" || m == "outbox.remove" => Some((format!("{m} {} {}", p["thread"].as_str().or(p["of"].as_str()).unwrap(), p["msg"].as_str().unwrap()), Some(id))),
            Command::Action(a, v) if a == "q-edit" || a == "o-edit" => Some((format!("{a} {v}"), None)),
            _ => None }).collect()
    }
    /// Every fault is told, not only the first.
    #[test]
    #[ignore = "opens a window: a_message_taken_back_keeps_its_words_and_its_thread runs it in a home of its own"]
    fn edits_in_a_window() {
        gpui::enable_headless_windows(); gpui::audit::enable();
        let token = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("token");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(1000.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = test_app(w, cx, token); (a.pair, a.usable) = (None, true); a
            })).unwrap();
            let (tx, mut rx) = channel(256); window.update(cx, |a, _, _| a.tx = tx).unwrap();
            let mut bad: Vec<String> = vec![];
            let mut is = |what: &str, got: String, want: &str| if got != want { bad.push(format!("{what}: {got:?}, not {want:?}")) };
            // the hub's picture: this thread, with these messages waiting
            let show = |cx: &mut App, id: &str, waits: &[(&str, &str, &str)]| {
                let queue: Vec<Value> = waits.iter().map(|(msg, action, text)| json!({"msg": msg, "tag": "Queued", "text": text, "buttons": [{"label": "Edit", "action": action, "value": format!("{msg}\u{1f}{text}")}]})).collect();
                window.update(cx, |a, _, cx| a.receive(Event::Picture(json!({"shown": {"projects": [{"id": "h|p1", "name": "P", "threads": [{"id": "h|ta", "title": "one"}, {"id": "h|tb", "title": "two"}]}], "thread": {"id": format!("h|{id}"), "title": id, "entries": [], "queue": queue}}}), Default::default()), cx)).unwrap();
            };
            // the pointer on this row's Edit
            let press = |cx: &mut App, row: usize, action: &str| {
                for _ in 0..2 { AnyWindowHandle::from(window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap(); }
                let f: Value = serde_json::from_str(&gpui::audit::take()).unwrap(); let id = format!("q-{row}-{action}");
                let b = f["recs"].as_array().unwrap().iter().rfind(|r| r["id"] == id.as_str()).unwrap_or_else(|| panic!("no {id}"))["b"].clone(); // i18n-ok: test
                let n = |i: usize| b[i].as_f64().unwrap() as f32; let spot = point(px(n(0) + n(2) / 2.), px(n(1) + n(3) / 2.));
                AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: spot, pressed_button: None, modifiers: Default::default() }), cx);
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: spot, modifiers: Default::default(), click_count: 1, first_mouse: false }), cx);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: spot, modifiers: Default::default(), click_count: 1 }), cx);
                }).unwrap();
            };
            let open = |cx: &mut App, id: &str| window.update(cx, |a, _, cx| a.select_id(format!("h|{id}"), cx)).unwrap();
            let typed = |cx: &mut App, t: &str| window.update(cx, |a, _, cx| { let i = a.input.clone(); i.update(cx, |i, cx| i.set(t.into(), cx)); }).unwrap();
            let words = |cx: &mut App| window.update(cx, |a: &mut Backplane, _, cx| a.input.read(cx).content.to_string()).unwrap();
            let answer = |cx: &mut App, to: Option<u64>, r: Value| if let Some(id) = to { window.update(cx, |a, _, cx| a.receive(Event::Answer(id, r), cx)).unwrap() };
            let ok = || json!({"ok": true, "result": {}});

            // pressed in A, and B is open before the answer: behind what stands in A's box, and B's is as it was
            show(cx, "ta", &[("m1", "q-edit", "waited in A")]); typed(cx, "half of A"); press(cx, 0, "q-edit"); let mut on = asked(&mut rx); assert_eq!(on.len(), 1, "Edit was not pressed: {on:?}");
            is("asked", on[0].0.clone(), "queue.remove ta m1");
            open(cx, "tb"); show(cx, "tb", &[]); typed(cx, "half of B"); answer(cx, on.remove(0).1, ok());
            is("B's box", words(cx), "half of B"); open(cx, "ta"); is("A's box", words(cx), "half of A\n\nwaited in A");
            // the thread is on show: into the box
            show(cx, "ta", &[("m2", "o-edit", "never left")]); typed(cx, ""); press(cx, 0, "o-edit"); let mut on = asked(&mut rx); is("asked, for another machine", on[0].0.clone(), "outbox.remove ta m2"); answer(cx, on.remove(0).1, ok()); is("its own box", words(cx), "never left");
            // one of each thread, and the answers come the other way round: each in its own
            typed(cx, ""); show(cx, "ta", &[("m3", "q-edit", "third")]); press(cx, 0, "q-edit"); open(cx, "tb"); typed(cx, ""); show(cx, "tb", &[("m4", "q-edit", "fourth")]); press(cx, 0, "q-edit"); let mut on = asked(&mut rx); assert_eq!(on.len(), 2);
            answer(cx, on.remove(1).1, ok()); answer(cx, on.remove(0).1, ok()); is("the fourth", words(cx), "fourth"); open(cx, "ta"); is("the third", words(cx), "third");
            // pressed twice before the answer: the words once
            typed(cx, ""); show(cx, "ta", &[("m5", "q-edit", "fifth")]); press(cx, 0, "q-edit"); press(cx, 0, "q-edit"); for (_, id) in asked(&mut rx) { answer(cx, id, ok()); } is("pressed twice", words(cx), "fifth");
            // refused: it is where it was, and the window says why
            typed(cx, "mine"); show(cx, "ta", &[("m6", "o-edit", "sixth")]); press(cx, 0, "o-edit"); open(cx, "tb"); typed(cx, "b"); for (_, id) in asked(&mut rx) { answer(cx, id, json!({"ok": false, "error": "it reached its machine already"})); }
            is("why", window.update(cx, |a, _, _| a.note.clone()).unwrap(), "it reached its machine already"); is("B after a refusal", words(cx), "b"); open(cx, "ta"); is("A after a refusal", words(cx), "mine");
            assert!(bad.is_empty(), "\n{}", bad.join("\n"));
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
}
