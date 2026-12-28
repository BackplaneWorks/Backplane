//! Provider clients impose their own per-call deadlines. Hand a live agent a
//! pending receipt as soon as a tool actually parks, and send the masked result
//! back through the thread's normal wake path. No timer, retry or second dispatch.
//! Direct callers without an agent generation have no wake channel and await
//! the original response. Claude's permission protocol has a dedicated channel.
use super::{fail, hub_id, now_s, shaped, Agents, Parked, MAX_PARKED_PER_THREAD};
use serde_json::{json, Value};
use std::{
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Weak,
    },
};
use tokio::sync::{mpsc, oneshot};

use super::super::{Cmd, HistEnds, RideMode};

/// Capture before any asynchronous setup, including authentication or a screenshot.
#[derive(Clone)]
pub(crate) struct Prompt {
    ag: Weak<Agents>,
    stop: Arc<HistEnds>,
    epoch: u64,
}
impl Prompt {
    pub(crate) fn new(ag: &Arc<Agents>, thread: &str) -> Self {
        let stop = ag.ends_of(thread);
        Self {
            ag: Arc::downgrade(ag),
            epoch: stop.stop_gen(),
            stop,
        }
    }
    pub(crate) fn cancelled(&self) -> bool {
        self.stop.stop_gen() != self.epoch
            || self
                .ag
                .upgrade()
                .is_none_or(|a| a.stopped.load(Ordering::SeqCst))
    }
    pub(crate) async fn publishing(&self) -> Result<tokio::sync::OwnedMutexGuard<()>, String> {
        let guard = self.stop.prompts.clone().lock_owned().await;
        if self.cancelled() {
            return Err("The thread stopped".into());
        }
        Ok(guard)
    }
    pub(crate) fn hold(&self) -> PendingResult {
        self.stop.pending_results.fetch_add(1, Ordering::SeqCst);
        PendingResult(self.clone())
    }
}

/// Kept through the answer-to-wake gap, even if the provider process has exited.
pub(crate) struct PendingResult(Prompt);
impl Drop for PendingResult {
    fn drop(&mut self) {
        self.0.stop.pending_results.fetch_sub(1, Ordering::SeqCst);
    }
}
impl PendingResult {
    pub(crate) async fn deliver(self, thread: &str, id: String, text: String) {
        let Some(ag) = self.0.ag.upgrade() else {
            return;
        };
        if self.0.cancelled() {
            return;
        }
        let (reply, rx) = oneshot::channel();
        let cmd = Cmd::WakeRide {
            id,
            text,
            mode: RideMode::Defer,
            epoch: Some(self.0.epoch),
            closes: None,
            reply,
        };
        if ag.actor(thread).send(cmd).await.is_ok() {
            if let Ok(Err(e)) = rx.await {
                eprintln!("agents: could not deliver prompt result: {e}");
            }
        }
    }
}

struct Call {
    opened: mpsc::Sender<String>,
    prompt: Prompt,
    dismissed: Arc<AtomicBool>,
}
tokio::task_local! { static OPENED: Call; }

/// Called after the card is visible. The signal belongs only to this invocation.
pub(crate) fn waiting_for_person(id: &str) {
    let _ = OPENED.try_with(|c| c.opened.try_send(id.to_owned()));
}
pub(crate) fn dismissed() {
    let _ = OPENED.try_with(|c| c.dismissed.store(true, Ordering::SeqCst));
}
pub(crate) async fn publishing() -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, String> {
    match OPENED.try_with(|c| c.prompt.clone()) {
        Ok(p) => p.publishing().await.map(Some),
        Err(_) => Ok(None),
    }
}

pub(super) async fn interactive(
    ag: &Arc<Agents>,
    thread: &str,
    gen: &str,
    tool: &str,
    call: impl Future<Output = (bool, Value)> + Send + 'static,
) -> (bool, Value) {
    if gen.is_empty() {
        return call.await;
    }
    let prompt = Prompt::new(ag, thread);
    let (opened, mut rx) = mpsc::channel(1);
    let dismissed = Arc::new(AtomicBool::new(false));
    let scope = Call {
        opened,
        prompt: prompt.clone(),
        dismissed: dismissed.clone(),
    };
    let mut call = Box::pin(OPENED.scope(scope, call));
    let id = tokio::select! {
        biased;
        result = &mut call => return result,
        Some(id) = rx.recv() => id,
    };
    if prompt.cancelled() {
        return fail("The thread stopped");
    }
    let pending = prompt.hold();
    let (ag, thread, tool) = (ag.clone(), thread.to_owned(), tool.to_owned());
    let receipt = receipt(&id);
    tokio::spawn(async move {
        let (ok, body) = tokio::select! {
            biased;
            _ = prompt.stop.stopped_since(prompt.epoch) => return,
            result = call => result,
        };
        if prompt.cancelled() {
            return;
        }
        if dismissed.load(Ordering::SeqCst) {
            drop(pending);
            ag.task_end(&thread, "completed").await;
            return;
        }
        let result = shaped(ok, &body);
        let text = format!("Result of {tool} (request {id}): {result}");
        let key = hub_id("answer", now_s(), ag.seq_n());
        pending.deliver(&thread, key, text).await;
    });
    (true, receipt)
}

fn receipt(id: &str) -> Value {
    json!({"status":"awaiting person","request":id,
        "note":"End your turn now. The card stays open and the result will wake this thread. Do not retry or assume approval."})
}

/// The person's last answer to this thread's `ask_user`, or a restart's note on lost requests (`ask.last.<thread>`), unless it still waits in the ride: a turn that a restart cut may not have read it.
pub(crate) fn answer_unread(w: &super::super::world::World, th: &str) -> String {
    let last = w.setting(&format!("ask.last.{th}")).to_string();
    if super::super::codex::ride_read(&w.setting(&format!("ride.{th}"))).iter().any(|(_, t)| *t == last) { String::new() } else { last }
}

struct Registration<'a>(&'a Agents, &'a str);
impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.0.parked.lock().unwrap().remove(self.1);
    }
}

impl Agents {
    pub(crate) fn pending_result(&self, thread: &str) -> bool {
        self.hist_ends
            .lock()
            .unwrap()
            .get(thread)
            .is_some_and(|s| s.pending_results.load(Ordering::SeqCst) > 0)
    }
    /// An `ask_user` card of an agent. All of it is in the log (`wake`), nothing in memory: a restart keeps it (`recover`), and its answer closes it
    /// and wakes the thread in one commit (`Cmd::WakeRide`). A card of the thread that asks the very same is closed: the agent asked again.
    pub(super) async fn open_card(self: &Arc<Self>, mut event: Value) -> (bool, Value) {
        let (thread, ask, now) = (super::sv(&event, "thread").to_owned(), super::sv(&event, "id").to_owned(), now_s());
        let _publishing = match Prompt::new(self, &thread).publishing().await { Ok(g) => g, Err(e) => return fail(&e) };
        event["wake"] = json!(true);
        let mut events = vec![];
        let open = {
            let w = self.world().await;
            let mut open = 0;
            for (id, a) in w.asks.iter().filter(|(_, a)| a.thread == thread) {
                if a.wake && a.detail == super::sv(&event, "detail") && a.options == super::sv(&event, "options") {
                    events.push(json!({"$":"AskClosed","id":id,"answer":"","at":now}));
                    let sel = super::super::ask::sel_key(id);
                    if !w.setting(&sel).is_empty() { events.push(json!({"$":"SettingSet","key":sel,"value":"","at":now})) }
                } else { open += 1 }
            }
            open
        };
        if open >= MAX_PARKED_PER_THREAD { return fail("too many questions are waiting for the person") }
        events.extend([event, json!({"$":"PendingChanged","thread":thread,"count":open + 1,"at":now})]);
        match self.hub.commit_many(&events).await { Ok(_) => (true, receipt(&ask)), Err(e) => fail(&e.to_string()) }
    }

    /// Register before publishing so even an immediate answer finds its sender.
    /// No mutex or log guard is held across the human wait.
    pub(crate) async fn wait_for_answer(
        &self,
        event: Value,
        input: Value,
        id: Value,
    ) -> Result<String, String> {
        let thread = super::sv(&event, "thread").to_owned();
        let ask = super::sv(&event, "id").to_owned();
        let tool = super::sv(&event, "tool").to_owned();
        let approval = event["kind"] == "approval";
        let stop = self.ends_of(&thread);
        let epoch = OPENED
            .try_with(|c| c.prompt.epoch)
            .unwrap_or_else(|_| stop.stop_gen());
        let publishing = stop.prompts.lock().await;
        if stop.stop_gen() != epoch {
            return Err("The thread stopped".into());
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut m = self.parked.lock().unwrap();
            if self.stopped.load(Ordering::SeqCst) {
                return Err("The hub stopped".into());
            }
            if m.values().filter(|p| p.thread == thread).count() >= MAX_PARKED_PER_THREAD {
                return Err("too many questions are waiting for the person".into());
            }
            m.insert(
                ask.clone(),
                Parked {
                    thread: thread.clone(),
                    tool,
                    input,
                    id,
                    tx,
                },
            );
        }
        let _registration = Registration(self, &ask);
        let pend = self.pending_ev(&thread, 1, "", now_s()).await;
        self.hub
            .commit_many(&[event, pend])
            .await
            .map_err(|e| e.to_string())?;
        drop(publishing);
        waiting_for_person(&ask);
        let answer = rx
            .await
            .map_err(|_| "The question was cancelled".to_string())?;
        if answer.trim().is_empty()
            || (approval && !matches!(answer.as_str(), "accept" | "session"))
        {
            dismissed();
        }
        Ok(answer)
    }

    pub(crate) async fn cancel_questions(self: &Arc<Self>, thread: &str) {
        let stop = self.ends_of(thread);
        let _publishing = stop.prompts.lock().await;
        self.parked
            .lock()
            .unwrap()
            .retain(|_, p| p.thread != thread);
        self.driver_asks.lock().unwrap().retain(|_, t| t != thread);
        if let Some(d) = crate::term::driver::get(&self.hub) {
            d.cancel_pauses(Some(thread));
        }
        if let Some(m) = crate::mcpx::svc::get().filter(|m| Arc::ptr_eq(&self.hub, &m.hub)) {
            m.cancel_auth_waits(Some(thread));
        }
        let open: Vec<_> = self
            .world()
            .await
            .asks
            .iter()
            .filter(|(_, a)| a.thread == thread)
            .map(|(id, a)| (id.clone(), a.tool.clone()))
            .collect();
        let now = now_s();
        let mut events = Vec::new();
        // Secrets use independent, durable settings instead of AskOpened.
        let secret_keys: Vec<String> = match crate::statehost::with_state_of(&self.hub, |st| {
            if !st.pebble.has_secret_ask(thread) {
                return Vec::new();
            }
            st.settings_prefix("secret.ask.")
                .filter(|(_, value)| !value.is_empty() && serde_json::from_str::<Value>(value).is_ok_and(|v| v["thread"] == thread))
                .map(|(key, _)| key.clone())
                .collect()
        }) {
            Some(keys) => keys,
            None => self.hub.settings_with_prefix("secret.ask.").await
                .into_iter()
                .filter(|(_, value)| serde_json::from_str::<Value>(value).is_ok_and(|v| v["thread"] == thread))
                .map(|(key, _)| key)
                .collect(),
        };
        for key in secret_keys {
            events.push(json!({"$":"SettingSet","key":key,"value":"","at":now}));
        }
        if open.is_empty() {
            if !events.is_empty() {
                self.commit_events(events).await;
            }
            return;
        }
        if self.world().await.delegate_waiting(thread) {
            events.push(json!({"$":"TurnChanged","thread":thread,"state":"interrupted","at":now}));
        }
        for (id, tool) in open {
            if tool.starts_with("mcp_oauth:") {
                continue;
            } // the OAuth owner closes its own card
            if tool == "order_quote" {
                crate::settings::order::answered(self, &id, thread, "");
            }
            for key in [
                super::super::ask::sel_key(&id),
                format!("plan.ask.once.{id}"),
                crate::settings::order::pick_key(&id),
            ] {
                if self.hub.setting(&key).await.is_some_and(|s| !s.is_empty()) {
                    events.push(json!({"$":"SettingSet","key":key,"value":"","at":now}));
                }
            }
            events.push(json!({"$":"AskClosed","id":id,"answer":"","at":now}));
        }
        events.push(json!({"$":"PendingChanged","thread":thread,"count":0,"at":now}));
        self.commit_events(events).await;
    }
}
