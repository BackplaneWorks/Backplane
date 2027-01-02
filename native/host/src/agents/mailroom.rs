//! The seam to the bots lane's mailroom: a message that is
//! not a person's goes through `Agents::inbound`, which may file it for the uberbot instead of delivering it. With no mailroom installed (a test hub) everything is delivered.
use super::Agents;
use crate::api::Fut;
use serde_json::{json, Value};
use super::now_s;
use std::sync::Arc;

/// What becomes of a message (Mail.funnel): delivered, filed instead (the result is the filing's), or delivered and filed
pub enum Funnel { Deliver, Filed(Result<(), String>), Tee }
pub type Origin = (String, String, String);

/// Compact visibility rules for a single `caller` snapshotted from the mailroom,
/// letting `thread_page` filter in one `model.read` pass without cloning all thread IDs.
#[derive(Default)]
pub struct VisibilityFilter {
    /// Mail run IDs explicitly visible to `caller` (e.g. live runs of `caller`'s own bot).
    pub allow_runs: std::collections::HashSet<String>,
    /// Shared read-only set of non-`is_mail_run_id` keys in `mail.runs` (overridden by `allow_runs`).
    pub deny_shared: Option<Arc<std::collections::HashSet<String>>>,
    /// Non-`is_mail_run_id` threads explicitly hidden from `caller` (e.g. private back-office or custom-named runs).
    pub deny_extra: std::collections::HashSet<String>,
}

impl VisibilityFilter {
    #[inline]
    pub fn is_visible(&self, id: &str) -> bool {
        if !self.allow_runs.is_empty() && self.allow_runs.contains(id) {
            return true;
        }
        if !self.deny_extra.is_empty() && self.deny_extra.contains(id) {
            return false;
        }
        if let Some(ref shared) = self.deny_shared {
            if !shared.is_empty() && shared.contains(id) {
                return false;
            }
        }
        !crate::state::is_mail_run_id(id)
    }

    #[inline]
    pub fn needs_private_check(&self, id: &str) -> bool {
        id.starts_with("mailcoord-")
            && !self.allow_runs.contains(id)
            && !self.deny_extra.contains(id)
            && !self.deny_shared.as_ref().is_some_and(|s| s.contains(id))
    }
}

pub trait Mailroom: Send + Sync {
    /// `extra`: the producer's acknowledgements, committed with the delivery or the header; `r`: the reference the mail is filed under
    fn funnel<'a>(&'a self, role: &'a str, to: &'a str, msg: &'a str, text: &'a str, origin: &'a Origin, r: &'a str, extra: &'a [Value]) -> Fut<'a, Funnel>;
    /// the mail a `Funnel::Tee` files once the message is delivered
    fn tee<'a>(&'a self, role: &'a str, to: &'a str, msg: &'a str, text: &'a str) -> Fut<'a, ()>;
    /// The person removes this project: its swarms stop
    fn project_gone<'a>(&'a self, _project: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    /// Lr.dest: the thread a report for `by` goes to
    fn dest<'a>(&'a self, by: &'a str) -> Fut<'a, String>;
    /// Ub.chat.is: one of the uberbot's threads
    fn chat_is<'a>(&'a self, thread: &'a str) -> Fut<'a, bool>;
    /// Mcp.same_project's part: false when `to` is a back office `from` does not own, true when `from` works as a bot (across projects), None to go by the projects
    fn reach<'a>(&'a self, from: &'a str, to: &'a str) -> Fut<'a, Option<bool>>;
    /// Mcp.run.visible: a mail run is listed only to its own bot's live runs
    fn hidden<'a>(&'a self, caller: &'a str, thread: &'a str) -> Fut<'a, bool>;
    /// Batched `hidden` check: filters `threads` in place (retaining visible ones) under a single lock acquisition.
    fn filter_visible<'a>(&'a self, caller: &'a str, threads: Vec<String>) -> Fut<'a, Vec<String>> {
        Box::pin(async move {
            let mut out = Vec::with_capacity(threads.len());
            for id in threads {
                if !self.hidden(caller, &id).await {
                    out.push(id);
                }
            }
            out
        })
    }
    /// Snapshot compact visibility rules for `caller` under a single mailroom read lock,
    /// avoiding cloning all model thread IDs. Returns `None` for test doubles that only implement `hidden`/`filter_visible`.
    fn visibility_for<'a>(&'a self, _caller: &'a str) -> Fut<'a, Option<VisibilityFilter>> {
        Box::pin(async { None })
    }
    /// the thread a launch from `thread` is made as (a back office launches as its owner)
    fn launcher<'a>(&'a self, thread: &'a str) -> Fut<'a, String>;
    /// The bot `thread` works for (its chat, a run, the back office): (id, name); None for a thread of no bot.
    fn bot_of<'a>(&'a self, _thread: &'a str) -> Fut<'a, Option<(String, String)>> { Box::pin(async { None }) }
    /// Closed loops (bots/mail/loops.rs): what a launch from `caller` writes with its own events, when the person's message started it. `held`: `child` is the
    /// launch's id, of a launch on another machine that has no thread yet.
    fn loop_open<'a>(&'a self, _caller: &'a str, _child: &'a str, _title: &'a str, _held: bool) -> Fut<'a, Vec<Value>> { Box::pin(async { vec![] }) }
    /// that launch did not start
    fn loop_drop<'a>(&'a self, _child: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    /// that launch has its thread
    fn loop_started<'a>(&'a self, _launch: &'a str, _thread: &'a str, _title: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    /// `caller` read, waited for or wrote to `thread`
    fn loop_touched<'a>(&'a self, _caller: &'a str, _tool: &'a str, _thread: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    /// Run.queue.hold: the person or an agent stopped `thread`
    fn stopping<'a>(&'a self, thread: &'a str) -> Fut<'a, ()>;
    /// Bots.prompt: the bot part of a thread's system prompt ("" for a thread that works for no bot)
    fn prompt<'a>(&'a self, thread: &'a str) -> Fut<'a, String>;
    /// Bots.prompt with model-tier awareness (defaults to `prompt` for test doubles).
    fn prompt_tiered<'a>(&'a self, thread: &'a str, _tier: super::tier::ModelTier) -> Fut<'a, String> {
        self.prompt(thread)
    }
    /// Bots.turn's block: what a turn of a bot's thread starts with (its memory), "" for none
    fn turn_block<'a>(&'a self, thread: &'a str, text: &'a str) -> Fut<'a, String>;
    /// Bots.mentions: a person's message in `thread` names these bots
    fn mentions<'a>(&'a self, thread: &'a str, bots: Vec<String>, text: &'a str) -> Fut<'a, ()>;
    /// Bots.mention.room: a person's message in `thread` names these rooms (ids): it is posted to each, as the person, with where it was said
    fn room_mentions<'a>(&'a self, thread: &'a str, rooms: Vec<String>, text: &'a str, targets: Value) -> Fut<'a, ()>;
    /// Perm.run: a mail run's verdict on a tool, with no ask (None: not a run)
    fn permit<'a>(&'a self, thread: &'a str, tool: &'a str, input: &'a Value) -> Fut<'a, Option<Value>>;
    /// Hub.mcp.charter: a run's risky direct tool: Some is the refusal, None lets the call go on
    fn gate<'a>(&'a self, thread: &'a str, tool: &'a str, args: &'a Value) -> Fut<'a, Option<(bool, Value)>>;
}

impl Agents {
    pub fn set_mailroom(&self, m: Arc<dyn Mailroom>) { let _ = self.mailroom.set(m); }
    pub fn mailroom(&self) -> Option<Arc<dyn Mailroom>> { self.mailroom.get().cloned() }
    /// The threads the start's recovery cut, once (Run.recover answers for those that were runs)
    pub fn cut_at_start(&self) -> Vec<String> { std::mem::take(&mut *self.cut.lock().unwrap()) }
    /// Mail.inbound: a message that is no person's: through the funnel, filed under the origin's own reference
    pub async fn inbound(self: &Arc<Self>, role: &str, thread: &str, msg: &str, text: &str, origin: Origin, extra: Vec<Value>) -> Result<(), String> {
        let r = origin.2.clone(); self.inbound_ref(role, thread, msg, text, origin, &r, extra).await
    }
    /// the same, filed under `r` (a wake's reference is not the one its delivery carries)
    #[allow(clippy::too_many_arguments)]
    pub async fn inbound_ref(self: &Arc<Self>, role: &str, thread: &str, msg: &str, text: &str, origin: Origin, r: &str, extra: Vec<Value>) -> Result<(), String> {
        // a settled thread is not started again by what the hub sends it on its own (a work or lock end, a task result, a wake, a launched thread's report):
        // the message is filed and the thread stays as it is; a person's message, or one from another thread, still reaches it
        // The uberbot's chat is the exception: what it is sent always goes to the funnel, which files it for the mailroom (a launched thread's finish for the done
        // digest) and starts no turn there either. Its chat auto-settles, so before Nov 11 every report to it was posted here as a bare system line the mailroom
        // never saw, and the person heard of no finished work.
        // Nor is one that was there when the person removed its project, whoever writes, until the person writes to it again (`T.off`).
        let off = { let w = self.world().await; w.threads.get(thread).is_some_and(|t| t.off || self.removing.lock().unwrap().contains(&t.project)) };
        let uber_chat = match self.mailroom() { Some(m) => m.chat_is(thread).await, None => false };
        // A bot's thread is the exception for a launched thread's report (#1239): a bot launches with no parent, so nothing holds its thread open while the child works; it
        // settles when idle, and the report it waits for must still start its turn.
        let bot_waits = origin.1 == "launch" && !uber_chat && match self.mailroom() { Some(m) => m.reach(thread, "").await == Some(true), None => false };
        if off || !uber_chat && !bot_waits && origin.2 != "provider_unavailable" && matches!(origin.1.as_str(), "system" | "task" | "wake" | "launch") && self.world().await.threads.get(thread).map_or(false, |t| t.settled) {
            let mut ev = extra; ev.push(json!({"$":"MessagePosted","thread":thread,"msg":msg,"role":"system","text":text,"at":now_s()}));
            self.commit_events(ev).await; return Ok(())
        }
        let Some(m) = self.mailroom() else { return self.deliver_as(role, thread, msg, text, Some(origin), extra).await };
        match m.funnel(role, thread, msg, text, &origin, r, &extra).await {
            Funnel::Deliver => self.deliver_as(role, thread, msg, text, Some(origin), extra).await,
            Funnel::Filed(res) => res,
            Funnel::Tee => { let res = self.deliver_as(role, thread, msg, text, Some(origin), extra).await; m.tee(role, thread, msg, text).await; res }
        }
    }
}
