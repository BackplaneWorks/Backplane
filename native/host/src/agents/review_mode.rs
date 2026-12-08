//! Review mode as a thread shows it (#1305): the setting that holds it and the bar over the message box. Pure, so the presenter and the
//! screen audit draw it without the hub's agents (snapguard.rs decides and enforces it).
use serde_json::{json, Value};

/// The setting that says a thread's turns are reviews (read-only): "1" while they are; "pin" when the thread was explicitly started read-only
/// (stays read-only across prompts until the person switches it off); "0" the person switched it off (the bar stays, to switch it
/// back on, until their next message); "" not a review.
pub fn review_key(th: &str) -> String { format!("review.ro.{th}") }
/// Stored setting value for a thread explicitly started read-only (e.g. `delegate_task` / `thread_launch` / swarm member with `read_only: true`).
pub const PINNED: &str = "pin";
/// Whether a `review.ro.<thread>` value means read-only mode is active.
pub fn is_on(value: &str) -> bool { matches!(value, "1" | "pin") }
/// Whether a `review.ro.<thread>` value was explicitly pinned read-only at creation.
pub fn is_pinned(value: &str) -> bool { value == PINNED }
/// Why a thread is read-only, as the thread shows it.
pub const REVIEW_WHY: &str = "Read-only: this request looked like a review, so Backplane refuses changes to the design files.";
/// Why a thread explicitly started read-only is read-only, as the thread shows it.
pub const PINNED_WHY: &str = "Read-only: this thread was started read-only, so Backplane refuses changes to the design files.";
/// The bar over the message box for the setting's value: what it says, its one button and the value that button sends (`thread.review {on}`); null
/// when the thread is no review and the person did not just switch one off.
pub fn bar(value: &str) -> Value {
    match value {
        "1" => json!({"on": true, "text": REVIEW_WHY, "button": "Allow edits", "tip": "Switch review mode off: the agent may change the design files", "value": false}),
        "pin" => json!({"on": true, "text": PINNED_WHY, "button": "Allow edits", "tip": "Switch review mode off: the agent may change the design files", "value": false}),
        "0" => json!({"on": false, "text": "Edits allowed: you switched review mode off for this thread.", "button": "Read-only again", "tip": "Switch review mode back on: the design files are read-only again", "value": true}),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_readonly_is_active_and_draws_review_bar() {
        assert!(is_on("1") && is_on(PINNED) && !is_on("0") && !is_on(""));
        assert!(is_pinned(PINNED) && !is_pinned("1") && !is_pinned("0"));
        let b = bar(PINNED);
        assert_eq!(b["on"], true);
        assert_eq!(b["value"], false);
        assert_eq!(b["text"], PINNED_WHY);
    }
}
