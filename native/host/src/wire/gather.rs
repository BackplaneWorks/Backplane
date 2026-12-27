//! What a window that shows a room hears while bots are being woken. A post to a room of 30 wakes 30 bots, each with several lines in the log. Told of
//! every one of them, the window asked for its picture again every 50 ms until the last bot was awake. Now it is told of the waking every `GATHER`
//! at most. A post to a room is told at once, as ever, and brings all there is with it. The last change is always told: a time that is set runs out.
use serde_json::Value;
use std::{sync::{atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed}, Arc}, time::Duration};
use tokio::time::Instant;

/// The least time between two words of the waking.
pub const GATHER: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct News { waking: Arc<AtomicUsize>, posted: AtomicU64 }
/// While one of these lives, a bot is being woken.
pub struct Underway(Arc<AtomicUsize>);
impl Drop for Underway { fn drop(&mut self) { self.0.fetch_sub(1, Relaxed); } }
impl News {
    pub fn underway(&self) -> Underway { self.waking.fetch_add(1, Relaxed); Underway(self.waking.clone()) }
    /// The log grew to line `n`, with a post to a room in it: called right before the connections hear of it.
    pub fn post(&self, n: u64) { self.posted.store(n, Relaxed) }
    /// The line of the last post to a room.
    pub fn posted(&self) -> u64 { self.posted.load(Relaxed) }
    /// Whether a change can wait for `GATHER`: the window shows a room (`target`), bots are being woken, and no post came since the one it `heard`.
    pub fn waits(&self, target: &Value, heard: &mut u64) -> bool {
        let new = std::mem::replace(heard, self.posted()) != *heard;
        !new && target["kind"] == "room" && self.waking.load(Relaxed) > 0
    }
}
/// Whether `events` hold a post to a room.
pub fn posts(events: &[Value]) -> bool { events.iter().any(|e| e["$"] == "RoomPosted") }
/// When the window is told of a change that comes `now`. `was`: when it would be told anyway; that is never put off. `gap`: the time it is left in peace else.
pub fn due(was: Option<Instant>, now: Instant, gap: Duration, waits: bool) -> Instant {
    let at = now + if waits { gap.max(GATHER) } else { gap };
    was.map_or(at, |w| w.min(at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test] fn a_change_of_the_waking_waits_and_a_post_does_not() {
        let (n, room, thread) = (News::default(), json!({"kind":"room","id":"r"}), json!({"kind":"thread","id":"t"})); let mut heard = n.posted();
        assert!(!n.waits(&room, &mut heard), "nobody is woken");
        let (a, b) = (n.underway(), n.underway());
        assert!(n.waits(&room, &mut heard) && !n.waits(&thread, &mut heard), "a thread's news come as ever");
        assert!(!posts(&[json!({"$":"BotWoke"}), json!({"$":"TurnChanged"})]) && posts(&[json!({"$":"BotWoke"}), json!({"$":"RoomPosted"})]));
        n.post(9); assert!(!n.waits(&room, &mut heard), "a post, once");
        assert!(n.waits(&room, &mut heard)); drop(a); assert!(n.waits(&room, &mut heard)); drop(b); assert!(!n.waits(&room, &mut heard), "all are awake");
    }
    #[test] fn a_time_that_is_set_is_only_ever_brought_forward() {
        let (t, gap) = (Instant::now(), Duration::from_millis(50)); let ms = Duration::from_millis;
        assert_eq!(due(None, t, gap, false), t + gap); assert_eq!(due(None, t, gap, true), t + GATHER);
        assert_eq!(due(None, t, ms(400), true), t + ms(400), "a costly picture keeps its longer time");
        assert_eq!(due(Some(t + GATHER), t + ms(100), gap, true), t + GATHER, "more of the waking does not put it off");
        assert_eq!(due(Some(t + GATHER), t + ms(100), gap, false), t + ms(150), "a post brings it forward");
        assert_eq!(due(Some(t + gap), t + ms(30), gap, false), t + gap, "as before");
    }
}
