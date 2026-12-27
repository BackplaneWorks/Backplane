//! What was pressed and has not gone to the hub: while there is no line, and until the view of a new one is open. It waits here, in the order it
//! was pressed, over as many broken lines as it takes. A press leaves (`next`) to be written to the line and is never put back: the hub may have
//! run it, and a Delete or an Allow must not run twice.
use crate::hub::Command;
use std::collections::VecDeque;

/// More than a person presses while a hub is away.
pub const MOST: usize = 256;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /** goes on any line, whatever waits */ Free,
    /** another thread */ Place,
    /** kept in the session of the place it was made on; the next opening carries it */ Session,
    /** needs an open view */ View,
}
fn kind(c: &Command) -> Kind {
    match c {
        Command::Select(_) => Kind::Place,
        Command::Draft(_) | Command::DraftAt(..) | Command::Sub(_) | Command::History(_) => Kind::Session,
        // (the files above a box have a list of their own that knows when to tell them: screens/attach_ends.rs)
        Command::Action(a, _) if a == "attach-end" => Kind::Free,
        Command::Send(_) | Command::Fold { .. } | Command::Page(_) | Command::Action(..) => Kind::View,
        _ => Kind::Free,
    }
}
fn draft(c: &Command) -> bool { matches!(c, Command::Draft(_) | Command::DraftAt(..)) }
/// It changes only what this window shows: no loss when a full queue leaves it out.
fn only_shown(c: &Command) -> bool {
    match c {
        Command::Fold { .. } | Command::Page(_) | Command::History(_) | Command::Sub(_) | Command::PdfPage { .. } | Command::DockProbe { .. } => true,
        Command::Action(a, _) => matches!(a.as_str(), "view-show" | "view-sheet" | "view-probe" | "view-board" | "view-boards" | "view-layer" | "view-layer-pick" | "view-layer-mode" | "view-layer-cycle"
            | "view-layers-reset" | "pane-fold" | "pane-size" | "layout-focus" | "layout-resize" | "diff-mode" | "folder-fold" | "side-section" | "side-older" | "picker-open" | "picker-type" | "settings-page"
            | "flag" | "follow" | "thread-tree" | "look-again" | "ob-check" | "attach-up"),
        _ => draft(c),
    }
}
/// Few, and what they say of the files above a box is lost for good if they are.
fn never_refused(c: &Command) -> bool { matches!(c, Command::Went(_)) || matches!(c, Command::Action(a, _) if a == "attach-end") }
/// `b` makes `a` needless: the same fold (it says open or shut, never "the other way"), or the same page of the sidebar.
fn replaces(b: &Command, a: &Command) -> bool {
    match (a, b) {
        (Command::Fold { value: a, .. }, Command::Fold { value: b, .. }) => a.get(1..) == b.get(1..),
        (Command::Page(a), Command::Page(b)) => a == b,
        _ => false,
    }
}
/// The person did it to change something: they are told when it is lost.
pub fn a_change(c: &Command) -> bool { matches!(c, Command::Send(_) | Command::Action(..)) && !only_shown(c) && !never_refused(c) && !matches!(c, Command::Action(a, _) if a == "detach") }
fn same_request(a: &Command, b: &Command) -> bool { matches!((a, b), (Command::Rpc(m, p, t), Command::Rpc(n, q, u)) if (m, &p.0, t) == (n, &q.0, u)) }

/// `c` waits behind what does already. False: `MOST` others wait, and it was not taken; what waits longer keeps its place.
#[must_use]
pub fn hold(waiting: &mut VecDeque<Command>, c: Command) -> bool {
    // typed on: one draft is enough
    if draft(&c) && let Some(last) = waiting.back_mut() && draft(last) { *last = c; return true }
    // since the thread was last changed: a fold of another thread is another fold
    let from = waiting.iter().rposition(|w| kind(w) == Kind::Place).map_or(0, |i| i + 1);
    if let Some(i) = (from..waiting.len()).find(|i| replaces(&c, &waiting[*i])) { waiting.remove(i); }
    if waiting.len() >= MOST && !never_refused(&c) {
        let room = waiting.iter().position(draft).or_else(|| waiting.iter().position(only_shown))
            // a list asked for again and again while the hub is away
            .or_else(|| (0..waiting.len()).find(|i| waiting.iter().skip(i + 1).chain([&c]).any(|w| same_request(&waiting[*i], w))));
        match room { Some(i) => { waiting.remove(i); } None => return only_shown(&c) }
    }
    waiting.push_back(c);
    true
}
/// The line as `next` sees it. `open`: the view is open; `opening`: it was asked for; `telling`: the hub is being told of the files above the box.
#[derive(Clone, Copy)]
pub struct Line { pub open: bool, pub opening: bool, pub telling: bool }
/// The next one that may go, taken out. What needs the view waits for it, and nothing that would then act on another thread, or on another thread's
/// draft, overtakes it.
pub fn next(waiting: &mut VecDeque<Command>, line: Line) -> Option<Command> {
    let (mut press, mut place) = (false, false);
    let i = waiting.iter().position(|c| match kind(c) {
        Kind::Free => true,
        Kind::View => { let go = line.open && !line.telling && !press && !place; press |= !go; go }
        // (no view and none on its way: the hub refused it, and another thread is the way out)
        Kind::Place => { let go = !place && !(press && (line.open || line.opening)); place |= !go; go }
        Kind::Session => !place,
    })?;
    waiting.remove(i)
}

#[cfg(test)] mod tests {
    use super::*; use core::prelude::v1::test; use crate::screens::settings::Secret; use serde_json::json;
    const OPEN: Line = Line { open: true, opening: false, telling: false };
    const OPENING: Line = Line { open: false, opening: true, telling: false };
    fn press(n: usize) -> Command { Command::Action("delete".into(), n.to_string()) }
    fn fold(v: &str) -> Command { Command::Fold { value: v.into(), blocks: vec![], pages: vec![] } }
    fn rpc(n: usize) -> Command { Command::Rpc("accounts".into(), Secret(json!({"op": n})), "acct") }
    fn said(q: &VecDeque<Command>) -> Vec<String> { q.iter().map(name).collect() }
    fn name(c: &Command) -> String { match c { Command::Action(a, v) => format!("{a} {v}"), Command::Select(t) => format!("to {t}"), Command::Send(t) => format!("send {t}"), Command::Draft(t) => format!("draft {t}"), Command::Fold { value, .. } => format!("fold {value}"), Command::Page(p) => format!("page {p}"), Command::Rpc(_, p, _) => format!("rpc {}", p.0["op"]), c => format!("{c:?}") } } // i18n-ok: test
    fn all(q: &mut VecDeque<Command>, line: Line) -> Vec<String> { std::iter::from_fn(|| next(q, line)).map(|c| name(&c)).collect() }

    #[test] fn a_full_queue_keeps_the_presses_it_has_and_refuses_the_next() {
        let mut q = VecDeque::new();
        for n in 0..MOST - 2 { assert!(hold(&mut q, press(n))); }
        assert!(hold(&mut q, fold("1a")) && hold(&mut q, Command::Page("p2".into())));
        assert_eq!(q.len(), MOST);
        // what is only shown makes room, a press never does
        assert!(hold(&mut q, press(900)) && hold(&mut q, press(901)));
        assert!(!hold(&mut q, press(902)), "it is said that this one was not taken"); // i18n-ok: test
        assert!(hold(&mut q, fold("1b")), "a fold left out is no loss"); // i18n-ok: test
        assert!(hold(&mut q, Command::Went(vec![])), "never refused: its files would go twice"); // i18n-ok: test
        let have = said(&q); assert_eq!((have.len(), have[0].as_str(), have[MOST - 1].as_str()), (MOST + 1, "delete 0", "delete 901")); // i18n-ok: test
    }
    #[test] fn a_list_asked_for_again_and_again_does_not_push_a_press_out() {
        let mut q = VecDeque::new();
        assert!(hold(&mut q, press(1)));
        for _ in 0..3 * MOST { assert!(hold(&mut q, rpc(1))); }
        for n in 2..50 { assert!(hold(&mut q, press(n))); }
        assert_eq!(said(&q).iter().filter(|s| s.starts_with("delete")).count(), 49); assert_eq!(q.len(), MOST);
        let mut q = VecDeque::new();
        for n in 0..MOST { assert!(hold(&mut q, rpc(n))); }
        assert!(!hold(&mut q, press(1)), "requests that differ are kept: one can be a Save"); // i18n-ok: test
    }
    #[test] fn of_a_fold_the_newest_waits_and_another_threads_is_another_one() {
        let mut q = VecDeque::new();
        for c in [fold("1a"), fold("1b"), Command::Page("p2".into()), fold("0a"), Command::Page("p2".into()), Command::Select("t2".into()), fold("1a")] { assert!(hold(&mut q, c)); }
        assert_eq!(said(&q), ["fold 1b", "fold 0a", "page p2", "to t2", "fold 1a"]); // i18n-ok: test
    }
    #[test] fn what_waits_for_the_view_goes_in_the_order_it_was_pressed() {
        let mut q: VecDeque<Command> = [press(1), rpc(1), Command::Send("a".into()), Command::Select("t2".into()), Command::Draft("words for t2".into()), press(2)].into();
        assert_eq!(all(&mut q, OPENING), ["rpc 1"], "a press of the first thread is not run on the second, nor its draft written there"); // i18n-ok: test
        assert_eq!(all(&mut q, Line { telling: true, ..OPEN }), [""; 0], "a message waits for its files, and the rest behind it"); // i18n-ok: test
        assert_eq!(all(&mut q, OPEN), ["delete 1", "send a", "to t2", "draft words for t2", "delete 2"]); // i18n-ok: test
        // nothing before it: another thread is chosen at once
        let mut q: VecDeque<Command> = [Command::Select("t2".into()), press(1)].into(); assert_eq!(all(&mut q, OPENING), ["to t2"]); // i18n-ok: test
        // the hub refused the thread, and none is on its way: the choice is not held up
        let mut q: VecDeque<Command> = [press(1), Command::Select("t2".into())].into(); assert_eq!(all(&mut q, Line { opening: false, ..OPENING }), ["to t2"]); // i18n-ok: test
    }
}
