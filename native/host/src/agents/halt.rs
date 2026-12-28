//! Halt cards: a turn that ended because the agent ran out of memory (the kernel killed it: its scope's cap, the cap every agent shares, or the
//! whole machine out of memory; memscope.rs) or out of context (the model's window full, or its compaction failed). The error row says it in
//! plain words, so every reader of the row gets the cause as it is: the sidebar's why, a launched thread's report to its parent or bot, the
//! phones. The card's facts ride beside it in the setting `halt.<thread>.<act>` (JSON), which the presenter turns into a card with its actions
//! (`entry`, present/thread.rs); the actions are the hub's `thread.halt` (resume, fresh, compact, raise) and the composer's Retry.
//! Each provider's wording for a full context is matched here (`context_full`, tests below); a provider's raw text goes only under Details.
use serde_json::{json, Value};
pub use super::halt_view::*;

/// The plain sentence for a full context (the error row's text: what every reader of the thread hears).
pub fn context_say(provider: &str, c: &Ctx) -> String {
    let who = crate::settings::fallback::provider_name(provider);
    let how = if c.used > 0 && c.limit > 0 { format!(" ({} of {} tokens)", group(c.used), group(c.limit)) } else if c.limit > 0 { format!(" (its window is {} tokens)", group(c.limit)) } else { String::new() };
    if c.compact_failed { format!("{who} could not compact the conversation to fit the model's context{how}, so the turn stopped. Nothing was lost; start fresh with a summary or retry.") }
    else { format!("The conversation no longer fits in the model's context{how}, so {who} stopped the turn. Nothing was lost; compact it or start fresh with a summary.") }
}
/// The plain sentence for an agent killed for memory: what was killed, how big it was, the limit it hit (or that the machine ran out), and that
/// nothing else was. `kill` None: it died of SIGKILL with no scope to say why (scopes off: macOS, no user systemd).
pub fn memory_say(provider: &str, kill: Option<&crate::memscope::Kill>) -> String {
    let who = crate::settings::fallback::provider_name(provider);
    let Some(k) = kill else { return format!("{who} was killed (signal 9) before the turn ended. That most often means the computer ran out of memory. The session is kept: resume it or retry.") };
    let what = match &k.big { Some(b) => format!("{} was using about {}", b.name, crate::memscope::human(b.mb << 20)), None => "it".to_string() };
    let why = match k.why {
        crate::memscope::Why::Cap => format!("and reached this thread's memory limit ({})", k.cap),
        crate::memscope::Why::Shared => "and the agents together reached the memory limit they share".to_string(),
        crate::memscope::Why::Machine => "when the computer ran out of memory".to_string(),
    };
    format!("{who} was stopped for memory: {what} {why}. Only this thread's agent was stopped; the session is kept, so it can resume.")
}

/// The plain sentence for an agent systemd-oomd ended: the memory every agent shares was full. `waits`: the hub resumes it (halt_wait.rs).
pub fn full_say(provider: &str, waits: bool) -> String {
    let who = crate::settings::fallback::provider_name(provider);
    let next = if waits { "it goes on by itself once there is room, or stays stopped if there is none within 30 minutes." } else { "press Resume or send a message to go on." };
    format!("{who} was stopped because the memory all agents share was full. The session is kept: {next}")
}

/// The card's facts for a memory kill (the setting `halt.<act>`): `raise` is the next cap when the cap was the cause and one is left.
pub fn memory_card(provider: &str, kill: Option<&crate::memscope::Kill>, raise: Option<(String, u64)>, detail: &str) -> Value {
    let mut c = json!({"cause": "memory", "provider": provider, "why": kill.map_or("unknown", |k| k.why.key()), "detail": detail});
    if let Some(k) = kill {
        if let Some(b) = &k.big { c["proc"] = json!(b.name); c["mb"] = json!(b.mb); }
        c["cap"] = json!(k.cap); c["capBytes"] = json!(k.cap_bytes);
    }
    if let Some((to, bytes)) = raise { c["raise"] = json!(to); c["raiseShown"] = json!(crate::memscope::human(bytes)); }
    c
}
/// The card's facts for a full context. `compact`: the provider takes a compaction the card can ask for (Claude's `/compact`).
pub fn context_card(provider: &str, c: &Ctx, compact: bool, detail: &str) -> Value {
    json!({"cause": "context", "provider": provider, "used": c.used, "window": c.limit, "compactFailed": c.compact_failed, "compact": compact && !c.compact_failed, "detail": detail})
}
/// Halt.enrich: a turn that ends (the batch has its TurnChanged failed) on an error that says the context is full: the error row becomes a halt
/// row (kind "halt") in plain words, and the card's facts go beside it. `usage`: the thread's last reading (used, window), for a provider that
/// does not say the counts.
pub fn enrich(ev: &mut Vec<Value>, provider: &str, usage: (u64, u64), at: u64) {
    if !ev.iter().any(|e| e["$"] == "TurnChanged" && e["state"] == "failed") { return }
    let mut add = vec![];
    // one card a turn: the last error row that says the context is full (Claude says it twice, its API error reply's row and the result's)
    let last = ev.iter().rposition(|e| e["$"] == "ActivityLogged" && e["tone"] == "error" && e["kind"] != "halt" && context_full(provider, e["summary"].as_str().unwrap_or("")).is_some());
    for (i, e) in ev.iter_mut().enumerate() {
        if Some(i) != last { continue }
        let raw = e["summary"].as_str().unwrap_or("").to_string();
        let Some(mut c) = context_full(provider, &raw) else { continue };
        if c.used == 0 && c.limit == 0 { (c.used, c.limit) = usage } else if c.limit == 0 && usage.1 > 0 { c.limit = usage.1 }
        let act = e["act"].as_str().unwrap_or("").to_string(); if act.is_empty() { continue }
        e["kind"] = json!("halt"); e["summary"] = json!(context_say(provider, &c));
        let th = e["thread"].as_str().unwrap_or("").to_string();
        let detail: String = raw.chars().take(1500).collect();
        add.push(json!({"$":"SettingSet","key":key(&th, &act),"value":context_card(provider, &c, can_compact(provider), &detail).to_string(),"at":at}));
    }
    ev.extend(add);
}

impl super::Agents {
    /// `thread.halt {thread, act, do}`: a halt card's action. resume: the session goes on with a note of what happened; raise: the cap of this
    /// thread's agent and commands goes up a step (`memory.agent.max`, for every thread from its next process), then resume; compact: Claude's
    /// `/compact`; fresh: a new session with the recent conversation handed over, and the person's last message run again. The card then says
    /// what was done in place of its buttons. stop: it does not go on by itself (halt_wait.rs).
    pub async fn halt_act(self: &std::sync::Arc<Self>, th: &str, act: &str, what: &str) -> Result<(), String> {
        if what == "stop" { return self.interrupt(th).await } // Stop while it waits to go on by itself; had it just begun, its turn is stopped
        let (card, running) = { let w = self.world().await; (w.setting(&key(th, act)).to_string(), w.running(th)) };
        if card.is_empty() { return Err("no such card".into()) }
        if running { return Err("the thread is working now; stop it first".into()) }
        // Resume and Raise limit go on once per card, however often they are pressed: one id for its message (a message is taken once, `Actor::user`)
        let now = super::now_s(); let id = if matches!(what, "resume" | "raise") { resume_id(act) } else { format!("t:backplane:{}", super::hub_id("hl", now, self.seq())) };
        let origin = Some(("backplane".to_string(), "halt".to_string(), String::new()));
        let set = |k: String, v: String| json!({"$":"SettingSet","key":k,"value":v,"at":now});
        // the message whose turn the kill ended is not "Failed" any more: its turn goes on
        let last = { let w = self.world().await; w.threads.get(th).map(|t| t.last_user.clone()).unwrap_or_default() };
        if !last.is_empty() && matches!(what, "resume" | "raise") { self.commit_events(vec![set(format!("failed.{last}"), String::new())]).await }
        match what {
            "resume" => self.deliver(th, &id, RESUME_TEXT, origin, vec![]).await?,
            "raise" => {
                let t = crate::memscope::total_ram().unwrap_or(0);
                let to = crate::memscope::raised(&crate::memscope::scope_max(), &crate::memscope::slice_max(), t).ok_or("the limit is already as high as the agents' shared limit")?;
                crate::memscope::set_agent_cap(&to);
                self.commit_events(vec![set("memory.agent.max".into(), to)]).await;
                self.deliver(th, &id, RESUME_TEXT, origin, vec![]).await?
            }
            "compact" => self.deliver(th, &id, "/compact", origin, vec![]).await?,
            "fresh" => {
                let (ctx, last) = crate::commands::fresh_context(&self.hub, th, &FRESH_HEAD.replace("{th}", th)).await;
                // (said as well as folded: the linked machines hear of no session, present/suggest.rs)
                let mut ev = vec![json!({"$":"SessionSet","id":th,"session":"","at":now}), json!({"$":"SettingSet","key":crate::present::suggest::key(th),"value":"","at":now})];
                if !ctx.is_empty() { ev.push(json!({"$":"TurnQueued","thread":th,"msg":format!("handoff:fresh:{now}"),"text":ctx,"at":now})) }
                self.commit_events(ev).await;
                let text = if last.is_empty() { "[Backplane] Carry on from the conversation handed over above.".to_string() } else { last };
                self.deliver(th, &id, &text, None, vec![]).await?
            }
            _ => return Err("unknown action".into()),
        }
        self.commit_events(vec![set(key(th, act), took(&card, what))]).await;
        Ok(())
    }
}

