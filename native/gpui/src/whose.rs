//! Whose thread a press is for. The hub decides most presses (`view.action`) for the thread its view shows, and that can be another one by the
//! time the press arrives: it waits while the line is away or a view opens. A press that changes files, a turn or a thread's own settings
//! therefore names the thread its button was drawn for (`of`), and the hub refuses one that names another (present/screen.rs). On the way back from a
//! refused open the window drops it itself (hub.rs `strays`).
use crate::{hub::Command, string};
use serde_json::Value;
use std::cell::RefCell;

thread_local! { static DRAWN: RefCell<String> = const { RefCell::new(String::new()) }; }

/// The thread this frame draws, told by each window's root before it draws anything.
pub fn drawing(data: &Value) {
    let id = string(&data["thread"], "id");
    let id = id.rsplit('|').next().unwrap_or("");
    DRAWN.with(|d| if *d.borrow() != id { *d.borrow_mut() = id.to_string() });
}
/// The thread the last frame drew: while a button is made the one it stands for, at a press the one the person saw. "" with no thread.
pub fn drawn() -> String { DRAWN.with(|d| d.borrow().clone()) }
/// The presses that must not land in another thread. What only changes the picture (a tab, a scope, a Cancel) is not one.
pub fn tied(action: &str) -> bool {
    matches!(action, "git" | "revert" | "hunk" | "hunk-yes" | "dc" | "dc-send" | "model" | "effort" | "speed" | "provider")
        || action.starts_with("budget-") || action.starts_with("quota-")
}
/// The command for a press on a button drawn for `of`.
pub fn press(of: &str, action: &str, value: &str) -> Command {
    if of.is_empty() || !tied(action) { Command::Action(action.into(), value.into()) } else { Command::For(of.into(), action.into(), value.into()) }
}
/// The command for a press on what the last frame showed.
pub fn now(action: &str, value: &str) -> Command { press(&drawn(), action, value) }

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    #[test] fn a_press_that_changes_something_names_the_thread_it_was_drawn_for() {
        drawing(&json!({"thread": {"id": "hub|a"}}));
        let made = drawn(); // a button of A's Diff
        drawing(&json!({"thread": {"id": "link~b"}}));
        for a in ["git", "revert", "hunk", "hunk-yes", "dc", "dc-send", "budget-raise", "quota-stop", "model", "effort", "speed", "provider"] {
            assert!(matches!(press(&made, a, "v"), Command::For(of, n, v) if of == "a" && n == a && v == "v"), "{a}");
            assert!(matches!(now(a, ""), Command::For(of, ..) if of == "link~b"), "{a}");
        }
        for a in ["view", "diff-scope", "revert-no", "hunk-no", "select"] { assert!(matches!(now(a, "x"), Command::Action(n, v) if n == a && v == "x"), "{a}"); }
        drawing(&json!({"projects": []}));
        assert!(matches!(now("git", "push"), Command::Action(..)), "no thread drawn: nothing to name");
    }
}
