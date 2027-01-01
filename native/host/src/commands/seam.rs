//! What the thread requests ask of the agents module (agents/mod.rs `stop`, `interrupt`, `start_queued`, `steer`). A trait so tests inject a recorder:
//! `agents::handle()` is process-wide.
use crate::api::Fut;
use std::sync::{Arc, Mutex};

pub trait Seam: Send + Sync {
    fn stop<'a>(&'a self, th: &'a str) -> Fut<'a, ()>;
    /// `stop`, only while the thread's latest turn is `_turn` (`Agents::begun`). Whether it still is.
    fn stop_turn<'a>(&'a self, th: &'a str, _turn: u64) -> Fut<'a, bool> { Box::pin(async move { self.stop(th).await; true }) }
    fn interrupt<'a>(&'a self, th: &'a str) -> Fut<'a, ()>;
    /// (these three: an Err is why the agent did not get `text`; `agents::UNSURE`: it may have)
    fn start_queued<'a>(&'a self, th: &'a str, text: &'a str) -> Fut<'a, Result<(), String>>;
    /// `with` (the message leaves the queue) is logged when the agent takes it or not at all: an Err but `UNSURE` leaves it waiting. The same for `start_one`.
    fn steer<'a>(&'a self, th: &'a str, text: &'a str, with: Vec<serde_json::Value>) -> Fut<'a, Result<(), String>>;
    /// Queue.steer.k's idle branch: one queued message runs as a turn of its own (TurnChanged running, the run); nothing is stopped, no "Steered" note,
    /// the rest of the queue stays.
    fn start_one<'a>(&'a self, th: &'a str, text: &'a str, with: Vec<serde_json::Value>) -> Fut<'a, Result<(), String>>;
    /// A thread was settled: everything it owns stops (agents/settle.rs).
    fn settle_work<'a>(&'a self, _th: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    /// The permissions became tighter while a turn runs. true: the thread is told what that does to the turn; false: the caller says it.
    fn tighten<'a>(&'a self, _th: &'a str, _runtime: &'a str) -> Fut<'a, bool> { Box::pin(async { false }) }
    /// The person removes a project: its agents stop before that is logged, and what they own ends after.
    fn project_stop<'a>(&'a self, _project: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    fn project_end<'a>(&'a self, _project: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    /// A thread was deleted: what it owns stops; the threads it launched go on.
    fn delete_work<'a>(&'a self, _th: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
}
impl Seam for Arc<crate::agents::Agents> {
    fn stop<'a>(&'a self, th: &'a str) -> Fut<'a, ()> { Box::pin(async move { let _ = crate::agents::Agents::stop(self, th).await; }) }
    fn stop_turn<'a>(&'a self, th: &'a str, turn: u64) -> Fut<'a, bool> { Box::pin(async move { crate::agents::Agents::stop_turn(self, th, turn).await }) }
    fn interrupt<'a>(&'a self, th: &'a str) -> Fut<'a, ()> { Box::pin(async move { let _ = crate::agents::Agents::interrupt(self, th).await; }) }
    fn start_queued<'a>(&'a self, th: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { crate::agents::Agents::start_queued(self, th, text).await }) }
    fn steer<'a>(&'a self, th: &'a str, text: &'a str, with: Vec<serde_json::Value>) -> Fut<'a, Result<(), String>> { Box::pin(async move { crate::agents::Agents::steer(self, th, text, with).await }) }
    fn start_one<'a>(&'a self, th: &'a str, text: &'a str, with: Vec<serde_json::Value>) -> Fut<'a, Result<(), String>> { Box::pin(async move { crate::agents::Agents::start_one(self, th, text, with).await }) }
    fn settle_work<'a>(&'a self, th: &'a str) -> Fut<'a, ()> { Box::pin(async move { crate::agents::Agents::settle_work(self, th).await }) }
    fn tighten<'a>(&'a self, th: &'a str, runtime: &'a str) -> Fut<'a, bool> { Box::pin(async move { crate::agents::Agents::tighten(self, th, runtime).await }) }
    fn project_stop<'a>(&'a self, project: &'a str) -> Fut<'a, ()> { Box::pin(async move { crate::agents::Agents::project_stop(self, project).await }) }
    fn project_end<'a>(&'a self, project: &'a str) -> Fut<'a, ()> { Box::pin(async move { crate::agents::Agents::project_end(self, project).await }) }
    fn delete_work<'a>(&'a self, th: &'a str) -> Fut<'a, ()> { Box::pin(async move { crate::agents::Agents::delete_work(self, th).await }) }
}

static OVERRIDE: Mutex<Option<Arc<dyn Seam>>> = Mutex::new(None);
/// Tests: a recorder in place of the agents module.
#[cfg(test)]
pub fn inject(s: Option<Arc<dyn Seam>>) { *OVERRIDE.lock().unwrap() = s; }
/// The agents module of this process, once it has started.
pub fn current() -> Option<Arc<dyn Seam>> {
    if let Some(s) = OVERRIDE.lock().unwrap().clone() { return Some(s) }
    crate::agents::handle().map(|a| Arc::new(a) as Arc<dyn Seam>)
}
