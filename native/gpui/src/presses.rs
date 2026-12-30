//! What becomes of a press while no view of the hub is open: it waits, in the order it was pressed. When the queue is full, when another line breaks
//! before the view is there, or when the window goes to another hub, one may have to be given up: that is always said.
use crate::{hub::{Command, Event}, i18n::t};
use std::collections::VecDeque;

/// So many wait without a line, and so many for the view. More than a person presses while a hub is away.
pub const MOST: usize = 256;

/// It outlives a line that breaks before the view was there: it says what is to be, not "the other way", and names its own thread or question, so it is
/// right whatever is on show by then. Everything else is for that moment (a Stop, a revert) or for the thread on show, and is given up (`counts`: said).
pub fn keeps(c: &Command) -> bool {
    matches!(c, Command::Action(a, _) if matches!(a.as_str(), "setting" | "answer" | "row-pin" | "row-unpin" | "row-settle" | "row-unsettle" | "row-archive" | "row-unarchive" | "row-snooze"))
}
/// The person is told when it is given up. Not what changes only this window's picture, nor what the window asks for by itself. An action not named here is said.
pub fn counts(c: &Command) -> bool {
    match c {
        Command::Send(_) | Command::For(..) => true,
        Command::Action(a, _) => !shown(a),
        Command::Rpc(m, ..) | Command::Ask(m, ..) => matches!(m.as_str(), "setting.set" | "files.op" | "queue.remove" | "outbox.remove" | "thread.restore" | "thread.modes" | "message.delete" | "project.push" | "order.cancel" | "home.move" | "accounts.move_all"
            | "accounts.select" | "accounts.default" | "approval.cards.act" | "bots.edit" | "mgmt.bom.edit" | "kicad.checks.fix" | "kicad.comment.post" | "models.favorite"),
        _ => false,
    }
}
fn shown(a: &str) -> bool {
    ["view", "layout-", "diff", "fm", "picker-", "side-", "proj-find", "attach-"].iter().any(|p| a.starts_with(p) && a != "side-bot-delete") || a.ends_with("-no") || a.ends_with("-shut") || a.ends_with("-close")
        || matches!(a, "flag" | "fold" | "panel" | "select" | "settings-page" | "bot-tab" | "row-menu" | "row-rename" | "follow" | "thread-tree" | "mech-part" | "mech-refresh" | "detach" | "link-open")
}
fn draft(c: &Command) -> bool { matches!(c, Command::Draft(_) | Command::DraftAt(..)) }
/// The window's own bookkeeping, few of each: without them a file goes twice or the window does not close.
fn always(c: &Command) -> bool { matches!(c, Command::Went(_) | Command::Bye(_) | Command::Moved | Command::Select(_)) || matches!(c, Command::Action(a, _) if a == "attach-end") }

/// One line for the person, over the message box or in Settings.
pub async fn say(events: &async_channel::Sender<Event>, key: &str) { let _ = events.send(Event::Data("press-lost", serde_json::json!(t(key)))).await; }
/// `c` is not done and will not be. Whoever asked is answered, so that nothing on the screen goes on waiting; a message's text goes back to its box.
async fn refuse(events: &async_channel::Sender<Event>, c: Command) {
    let why = t("gpui.press.away");
    let _ = match c {
        Command::Rpc(_, _, tag) => events.send(Event::Rpc(tag, false, why)).await,
        Command::Ask(_, _, tag) => events.send(Event::Answer(tag, serde_json::json!({"ok": false, "error": why}))).await,
        Command::Send(_) => events.send(Event::Refused(why)).await,
        c if counts(&c) => return say(events, "gpui.press.away").await,
        _ => return,
    };
}
/// A line is there, its view not yet.
pub async fn wait(waits: &mut VecDeque<Command>, events: &async_channel::Sender<Event>, c: Command) {
    if waits.len() < MOST { waits.push_back(c); } else if !always(&c) { refuse(events, c).await }
}
/// No line. Full: a draft, or else what nobody would miss, makes room; a press never does.
pub async fn away(queued: &mut VecDeque<Command>, events: &async_channel::Sender<Event>, c: Command) {
    if draft(&c) && let Some(last) = queued.back_mut() && draft(last) { *last = c; return }
    if queued.len() >= MOST && !always(&c) {
        match queued.iter().position(draft).or_else(|| queued.iter().position(|w| !counts(w) && !always(w) && !matches!(w, Command::Ask(..)))) { Some(i) => { queued.remove(i); } None => return refuse(events, c).await }
    }
    queued.push_back(c);
}
/// What waited for the view of a line that broke: only what `keeps` stays. True: a press was given up, to be said.
pub fn broke(waits: &mut VecDeque<Command>) -> bool {
    let mut lost = false; waits.retain(|c| keeps(c) || { lost |= counts(c); false }); lost
}

#[cfg(test)] mod tests {
    use super::*; use core::prelude::v1::test; use crate::screens::settings::Secret; use serde_json::json;
    fn press(n: usize) -> Command { Command::Action("setting".into(), format!("k{n}=1")) }
    fn rpc(m: &str) -> Command { Command::Rpc(m.into(), Secret(json!({})), "tag") }
    fn after(cs: Vec<Command>) -> (VecDeque<Command>, Vec<Event>) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap(); let (tx, rx) = async_channel::unbounded(); let mut q = VecDeque::new();
        rt.block_on(async { for c in cs { away(&mut q, &tx, c).await } });
        (q, std::iter::from_fn(|| rx.try_recv().ok()).collect())
    }
    #[test] fn a_full_queue_gives_up_no_press_it_has_and_answers_the_one_it_refuses() {
        let (q, said) = after((0..MOST).map(press).chain([press(900), rpc("files.op"), Command::Ask("project.push".into(), json!({}), 7), Command::Send("hi".into()), Command::Went(vec![])]).collect());
        assert!(q.len() == MOST + 1 && matches!(&q[0], Command::Action(_, v) if v == "k0=1") && matches!(&q[MOST], Command::Went(_)), "the files that went are always kept"); // i18n-ok: test
        assert!(matches!(&said[..], [Event::Data("press-lost", _), Event::Rpc("tag", false, _), Event::Answer(7, r), Event::Refused(_)] if r["ok"] == false));
    }
    #[test] fn a_draft_and_what_the_window_asks_by_itself_make_room_for_a_press() {
        let (q, said) = after([Command::Page("p".into()), Command::Draft("d".into()), rpc("models.list")].into_iter().chain((0..MOST).map(press)).collect());
        assert!(said.is_empty() && q.len() == MOST && q.iter().all(keeps));
    }
}
