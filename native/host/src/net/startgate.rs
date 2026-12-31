//! While this hub starts, its linked machines reach it before its agents and bots are there: the connection to them is made early. What such a machine
//! asks then of a thread or of the uberbot's home would get the answer of a hub without agents: a message was kept and no turn ever started for it, and
//! a machine asked to give up its old copy of the uberbot found none and said it was done. Such a request waits here until the start is over, and when
//! that takes longer it is told "not ready" (503), which every sender knows from a machine that is off. At the other end, once this hub has closed its
//! agents to end, a person's message gets the same answer at once (`ending`): "busy" was final for the sender, and the message was never sent again.
use std::{sync::atomic::{AtomicBool, Ordering::SeqCst}, time::Duration};
use tokio::sync::watch;

/// How long one request waits for the start: well under the 20 s after which the asking hub takes the line for broken.
const HOLD: Duration = Duration::from_secs(10);
/// The start is over by then, whatever became of it: as long as the guard gives a whole start (`BACKPLANE_GUARD_BOOT`).
const MOST: Duration = Duration::from_secs(900);

/// Open unless a start closed it: only the program's own start does (main.rs).
pub struct Gate(watch::Sender<bool>, AtomicBool);
impl Default for Gate { fn default() -> Gate { Gate(watch::channel(true).0, AtomicBool::new(false)) } }
/// Held by the start. Dropped, the gate is open: at the end of the start, and also when a part of it fails, panics or never gives it on.
pub struct Starting(watch::Sender<bool>);
impl Drop for Starting { fn drop(&mut self) { self.0.send_replace(true); } }
impl Gate {
    pub fn close(&self) -> Starting { self.close_for(MOST) }
    fn close_for(&self, most: Duration) -> Starting {
        self.0.send_replace(false);
        let tx = self.0.clone(); tokio::spawn(async move { tokio::time::sleep(most).await; tx.send_replace(true); }); // (a part that hangs holds `Starting` for ever)
        Starting(self.0.clone())
    }
    /// This hub's agents are closed for good: it ends (`Agents::shutdown`).
    pub fn end(&self) { self.1.store(true, SeqCst) }
    pub fn ending(&self) -> bool { self.1.load(SeqCst) }
    /// Whether the start is over, waited for as long as a request may.
    pub async fn passed(&self) -> bool { let mut rx = self.0.subscribe(); let r = tokio::time::timeout(HOLD, rx.wait_for(|open| *open)).await; matches!(r, Ok(Ok(_))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)] async fn the_gate_is_open_without_a_start_and_after_one() {
        let g = Gate::default(); assert!(g.passed().await);
        let start = g.close(); assert!(!g.passed().await, "it waits its time and says no");
        let (ok, _) = tokio::join!(g.passed(), async { tokio::time::sleep(HOLD / 2).await; drop(start) }); assert!(ok, "one that waits goes on when the start ends");
        assert!(g.passed().await);
    }
    /// However a part of the start ends, the gate opens: it panics, its late end is never called, it is given up, or it hangs with the gate in its hands.
    #[tokio::test(start_paused = true)] async fn the_gate_opens_whatever_becomes_of_the_start() {
        let g = Gate::default();
        let start = g.close(); let r = tokio::spawn(async move { let _held = start; panic!("a part of the start") }).await; assert!(r.is_err() && g.passed().await, "a panic");
        let start = g.close(); let late = move |_: ()| drop(start); drop(late); assert!(g.passed().await, "the end that was never called");
        let start = g.close(); let hung = tokio::spawn(async move { let _held = start; std::future::pending::<()>().await });
        assert!(!g.passed().await); tokio::time::sleep(MOST).await; assert!(g.passed().await && !hung.is_finished(), "a part that hangs");
    }
}
