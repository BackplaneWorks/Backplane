//! A second connection beside one on which the hub has gone silent (silence.rs). After a cut an old connection may be dead (another network, another
//! address) or go on only seconds after the line is back; a new one works at once. The old one is not touched while the new one is tried: a byte on it, and
//! the try is dropped; the new one greeted by the hub first, and the session begins again on it, as after any lost connection. An open socket alone is not
//! enough: a proxy opens one with no hub behind it. Never to this computer's own hub.
use crate::{reconnect::{chance, Waits}, silence::{Heard, Line}};
use tokio::{task::JoinHandle, time::{Duration, Instant}};
use tokio_tungstenite::{tungstenite::Message, MaybeTlsStream, WebSocketStream};

/// An open connection that no session has yet, and the hub it goes to. `greeting`: the hub's first frame where it was read already; the session begins with it.
pub struct Open { pub hub: String, pub socket: WebSocketStream<MaybeTlsStream<Line>>, pub heard: Heard, pub greeting: Option<Message> }

/// This much silence with something unanswered, and a second connection is tried: a hub that ticks while it is busy (`busy` in its greeting) is never silent for so long.
pub const TICKS: Duration = Duration::from_secs(8);
/// The same for an older hub: it ticks every 15 s, and reads no ping while a request runs.
pub const OLDER: Duration = Duration::from_secs(20);
/// A change within this long after the last one waits twice as long as that did: a hub that is silent for another reason must not be changed over again and again.
const CALM: Duration = Duration::from_secs(120);

pub struct Second { /** open, and the next session begins on it */ pub next: Option<Open>, /** the wait all this is for, by when it began */ wait: Option<Instant>, pub trying: Option<JoinHandle<anyhow::Result<Open>>>, not_before: Option<Instant>, waits: Waits, changed: Option<(Instant, u32)> }
impl Second {
    pub fn new() -> Self { Self { next: None, wait: None, trying: None, not_before: None, waits: Waits::new(), changed: None } }
    /// When to try, for a wait that began at `owed`. None: nothing is waited for, or a try runs. Another wait than before: the hub was heard between the
    /// two, so a try made for the first is dropped (the window answers the hub's tick at once, and waits again). `after`: how much silence it takes. None:
    /// something unanswered would be lost with the old connection (a press), and that often goes on by itself and brings it: no try, and one that runs is dropped.
    pub fn due(&mut self, owed: Option<Instant>, after: Option<Duration>) -> Option<Instant> {
        if owed != self.wait || after.is_none() { self.stop(); self.wait = owed; }
        let (owed, after) = (owed?, after?);
        if self.trying.is_some() { return None }
        let twice = self.changed.filter(|(at, _)| owed.saturating_duration_since(*at) < CALM).map_or(0, |(_, n)| n.min(4));
        let at = owed + after * (1 << twice);
        Some(self.not_before.map_or(at, |t| t.max(at)))
    }
    /// Whether what a try was made for is still waited for.
    pub fn wanted(&self, owed: Option<Instant>) -> bool { owed.is_some() && owed == self.wait }
    /// The try failed: the next one after a growing pause.
    pub fn failed(&mut self, now: Instant) { self.trying = None; self.not_before = Some(now + self.waits.next(chance())); }
    /// The new connection takes over at `now`.
    pub fn takes_over(&mut self, now: Instant, new: Open) { self.next = Some(new); self.trying = None; self.changed(now); }
    fn changed(&mut self, now: Instant) { let n = self.changed.filter(|(at, _)| now - *at < 2 * CALM).map_or(0, |(_, n)| n); self.changed = Some((now, n + 1)); }
    /// The hub was heard on the connection there is, or that one ended: no try goes on.
    pub fn stop(&mut self) { if let Some(t) = self.trying.take() { t.abort(); } if self.not_before.take().is_some() { self.waits.reset(); } }
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    #[test] fn a_second_connection_is_tried_late_seldom_and_never_while_the_hub_is_heard() {
        let t = Instant::now(); let s = Duration::from_secs; let mut two = Second::new();
        assert_eq!(two.due(None, Some(TICKS)), None, "nothing is waited for");
        assert_eq!((two.due(Some(t), Some(TICKS)), two.due(Some(t), Some(OLDER))), (Some(t + s(8)), Some(t + s(20))), "an older hub may be busy for 15 s without a word");
        for least in [200, 400, 800] { two.failed(t + s(13)); assert!(two.due(Some(t), Some(TICKS)).unwrap() >= t + s(13) + Duration::from_millis(least)); }
        assert!(two.wanted(Some(t)) && !two.wanted(Some(t + s(14))) && !two.wanted(None));
        assert_eq!(two.due(Some(t + s(14)), Some(TICKS)), Some(t + s(22)), "heard, and waiting again: from the start");
        // changed over again and again: 8, 16, 32 s; after a calm while 8 again
        two.changed(t + s(10)); assert_eq!(two.due(Some(t + s(20)), Some(TICKS)), Some(t + s(36)));
        two.changed(t + s(40)); assert_eq!(two.due(Some(t + s(50)), Some(TICKS)), Some(t + s(82)));
        assert_eq!(two.due(Some(t + s(200)), Some(TICKS)), Some(t + s(208)));
    }
    #[test] fn no_second_connection_while_something_would_be_lost() {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
            let t = Instant::now(); let mut two = Second::new();
            assert_eq!(two.due(Some(t), None), None, "however long it is silent");
            // a press is made while a try runs: that one is dropped, and none is made until the press is answered
            assert!(two.due(Some(t), Some(TICKS)).is_some()); let runs = tokio::spawn(std::future::pending()); let end = runs.abort_handle(); two.trying = Some(runs);
            assert_eq!(two.due(Some(t), Some(TICKS)), None); assert!(two.trying.is_some(), "one at a time");
            assert_eq!(two.due(Some(t), None), None); assert!(two.trying.is_none());
            tokio::task::yield_now().await; assert!(end.is_finished(), "dropped");
            assert_eq!(two.due(Some(t), None), None);
        });
    }
}
