//! The provider-limit driver: what happens when a running turn's agent line says its account ran out of allowance or its login failed. The agents' actor calls it at three
//! points: `on_line` for each line right after the line's events are built, `on_exit` when a process ended a running turn, and `spawn_act` after the batch is committed.
//! The decisions are the pure planner's in fallback.rs and `next` below.
//!
//! * A limit seen in a turn that has not ended is only remembered (`seen`, kept by the actor, and `fallback.pending.<thread>` or `account.failover.pending.<thread>`): since Claude
//!   Code 2.1.286 a turn ends on its command's lifecycle line, after the result line that carried the error, and often in the same read.
//! * A turn that ended well forgets it. A turn that failed with one (on its own line or remembered) is acted on: the hold is written, on the thread's account or on a
//!   provider/model, the turn is Interrupted instead of Failed (marked `failover`: its task and launcher are not told it ended), and `spawn_act` carries on.
//! * `next` says where: another connected account of the provider with allowance left that this request has not run out on, else (opt-in chain) the next chain target, else the
//!   thread waits (`provider.resume.<thread>`, continued by the ticker at the earliest reset, on whatever is free then) and says so.
//! * The switch itself is `accounts.choose` / `fallback.switch` (commands/plan.rs): the same planner as the person's pick, which keeps each account's native session (a session
//!   belongs to one account's own store; the CLI cannot resume it under another login) and hands over what the account taking over has not seen. The turn then starts again.
//! * Once the account a thread left has reset, the thread goes back to it between turns (`returns`).
use super::{accounts, fallback as fb, models};
use crate::{agents::{rules, Agents}, api::{Caller, Fut, Ticker}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Default)]
pub struct Verdict {
    pub events: Vec<Value>, pub drop_turn_end: bool, pub act: Option<Act>,
    /// A provider failure that keeps the original turn end (no switch or wait).
    pub failure: Option<Value>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Act { Restart { text: String, failure: Value }, Retry { text: String, delay_ms: u64, failure: Value } }

/// Fallback.continue: what the restarted turn is told.
pub fn continue_text(original: &str) -> String {
    let head = "[Backplane] The account this turn ran on stopped (usage limit or sign-in), so the turn starts again. Continue the interrupted work from its current state. Read the handed-over tool results before acting. Do not repeat completed tool actions or restart finished work. If the request is already satisfied, report that.";
    if original.trim().is_empty() { head.to_string() } else { format!("{head}\n\nOriginal request (context, not a new task):\n{original}") }
}
/// Fallback.continue for a start that failed here (`on_missing`): the turn moves on without claiming a limit or sign-in failure.
pub fn start_continue_text(original: &str) -> String {
    let head = "[Backplane] The provider this turn was set to use could not start on this machine, so the turn starts again here. Continue the interrupted work from its current state. Read the handed-over tool results before acting. Do not repeat completed tool actions or restart finished work. If the request is already satisfied, report that.";
    if original.trim().is_empty() { head.to_string() } else { format!("{head}\n\nOriginal request (context, not a new task):\n{original}") }
}
fn set(k: &str, v: &str, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
/// The turn stops for a switch and goes on: `failover` says it has not ended, for whoever waits on its end (tasks.rs `ended_last`, launch.rs).
fn turn(th: &str, state: &str, at: u64) -> Value { json!({"$":"TurnChanged","thread":th,"state":state,"failover":true,"at":at}) }
fn act_row(th: &str, tone: &str, kind: &str, text: &str, at: u64) -> Value { json!({"$":"ActivityLogged","thread":th,"act":format!("{kind}{at}"),"tone":tone,"kind":kind,"summary":text,"at":at}) }
pub fn tried_key(th: &str) -> String { format!("account.failover.tried.{th}") }
/// The entry of the tried list that says this request left a provider.
pub fn left_id(provider: &str) -> String { format!("provider:{provider}") }

/// Pending.due: a limit still in force (reset unknown, or in the future).
pub fn due(lim: &fb::Limit, now: u64) -> bool { lim.reset == 0 || now < lim.reset }

/// What the driver reads of the hub for one decision.
pub struct World { pub now: u64, pub thread: String, pub provider: String, pub model: String, pub settings: HashMap<String, String>, pub caps: Value }
impl World {
    pub fn get(&self, k: &str) -> String { self.settings.get(k).cloned().unwrap_or_default() }
    fn inventory(&self) -> Vec<Value> { serde_json::from_str::<Value>(&self.get("accounts.inventory")).ok().and_then(|v| v["profiles"].as_array().cloned()).unwrap_or_default() }
    fn binding(&self) -> (String, u64) { let b: Value = serde_json::from_str(&self.get(&accounts::binding_key(&self.thread, &self.provider))).unwrap_or(Value::Null); (b["id"].as_str().unwrap_or("").to_string(), b["epoch"].as_u64().unwrap_or(0)) }
    /// AF.Provider.managed: the thread is on a named account, or the provider has any connected profile at all.
    /// A thread on a gateway account is not: its models are the gateway's, which no other account runs, so it waits or follows the provider order as a provider
    /// without accounts does (fallback.rs `eligible` keeps every other thread off a gateway).
    pub fn managed(&self) -> bool {
        let (id, _) = self.binding();
        if !id.is_empty() && accounts::profile(&self.get("accounts.inventory"), &id)["kind"] == crate::settings::accounts_io::GATEWAY { return false }
        !id.is_empty() || self.inventory().iter().any(|p| p["provider"] == self.provider.as_str() && p["kind"] != crate::settings::accounts_io::GATEWAY)
    }
    fn chain_on(&self) -> bool { fb::chain_on(self.settings.get("fallback.on").map(String::as_str)) }
    fn chain(&self) -> Vec<fb::Target> { fb::chain_of(self.settings.get("fallback.chain").map(String::as_str)) }
    /// A target of the order can run here: its CLI lists models (and this one, if named), or it is a provider alone with an account connected.
    fn offered(&self, t: &fb::Target) -> bool { fb::caps_valid(&self.caps, t) || (t.model.is_empty() && self.inventory().iter().any(|p| p["provider"] == t.provider.as_str() && p["state"] == "connected")) }
    /// Where `t` would run now: None when it cannot (not offered, held, or every account of it out), Some(None) on the CLI's own login (a provider with no accounts), else the account.
    fn usable(&self, t: &fb::Target) -> Option<Option<(String, u64)>> {
        let get = |k: &str| self.get(k); let profiles = self.inventory();
        if !self.offered(t) || fb::target_held(&get, t, self.now) { return None }
        if !profiles.iter().any(|p| p["provider"] == t.provider.as_str()) { return if self.reading_out(t).is_some() { None } else { Some(None) } }
        fb::pick_account(&profiles, &get, self.now, &t.provider, &t.model).map(|p| Some((p["id"].as_str().unwrap_or("").to_string(), p["epoch"].as_u64().unwrap_or(0))))
    }
    /// The model a target runs: its own, else the provider's first listed (the CLI's default: Antigravity's is Gemini).
    fn model_of(&self, t: &fb::Target) -> String { if !t.model.is_empty() { return t.model.clone() } self.caps[&t.provider].as_array().and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("").to_string() }
    /// A provider's own login (no named accounts) whose reading (`allowance.<provider>`: Claude's or Codex's CLI login, Antigravity, Grok... provider_usage.rs) has a window
    /// for the target's model that is full and resets later: (scope, reset). Its usage known, the order passes it over without spending a turn to find out.
    fn reading_out(&self, t: &fb::Target) -> Option<(String, u64)> {
        fb::exhausted(&fb::default_profile(&t.provider, &self.get(&format!("allowance.{}", t.provider))), self.now, &self.model_of(t))
    }
    /// The first target of the order, from its top, that can run now and is not where the thread is out (its own target, or its provider alone). `above`: only the targets ranked
    /// above the thread's provider (the way back up once one has reset).
    fn best(&self, above: bool) -> Option<(fb::Target, Option<(String, u64)>)> { self.best_where(above, |_| true) }
    /// Like [`best`], restricted to targets whose provider satisfies `allow` (used to skip uninstalled CLIs during quiet waits and returns).
    fn best_where(&self, above: bool, allow: impl Fn(&str) -> bool) -> Option<(fb::Target, Option<(String, u64)>)> {
        let chain = self.chain();
        let stop = if above { chain.iter().position(|t| t.provider == self.provider).unwrap_or(0) } else { chain.len() };
        let left = self.tried(); // a request never goes back to a provider it left (no hop there and back within one turn): `left_id`
        chain[..stop].iter().filter(|t| !(t.provider == self.provider && (t.model.is_empty() || t.model == self.model)) && !left.contains(&left_id(&t.provider)) && allow(&t.provider)).find_map(|t| self.usable(t).map(|a| (t.clone(), a)))
    }
    /// "Codex (Work)", "Grok": a target and the account it runs on.
    fn target_name(&self, t: &fb::Target, account: &Option<(String, u64)>) -> String {
        let p = if t.model.is_empty() { fb::provider_name(&t.provider) } else { format!("{} {}", fb::provider_name(&t.provider), t.model) };
        match account { Some((id, _)) => format!("{p} ({})", self.name(id)), None => p }
    }
    /// The logins this request has run out on.
    fn tried(&self) -> Vec<String> { serde_json::from_str(&self.get(&tried_key(&self.thread))).unwrap_or_default() }
    fn name(&self, id: &str) -> String { accounts::label(id, &accounts::profile(&self.get("accounts.inventory"), id)) }
    fn zone(&self) -> String { self.get("tz.machine") }
    // For display only. The short hold after reconnects is ours, not an account reset.
    fn connection_failed(&self) -> bool {
        let key = if self.managed() {
            let (id, epoch) = self.binding();
            fb::hold_key(&self.provider, &id, epoch)
        } else { fb::Limit::key(&self.provider) };
        let Some(raw) = self.settings.get(&key) else { return false };
        let Ok(o) = serde_json::from_str::<Value>(raw) else { return false };
        fb::hold_active(&o, self.now) && o["reason"].as_str().is_some_and(|s| s.ends_with(&format!(" (still failing after {} reconnects)", fb::TRANSIENT_TRIES)))
    }
    /// The settings with `events` applied (the next decision sees the hold just written).
    #[cfg(test)]
    fn clone_at(&self, now: u64) -> World { World { now, thread: self.thread.clone(), provider: self.provider.clone(), model: self.model.clone(), settings: self.settings.clone(), caps: self.caps.clone() } }
    #[cfg(test)]
    fn with(&self, events: &[Value]) -> World {
        let mut s = self.settings.clone();
        for e in events { if e["$"] == "SettingSet" { s.insert(e["key"].as_str().unwrap_or("").to_string(), e["value"].as_str().unwrap_or("").to_string()); } }
        World { now: self.now, thread: self.thread.clone(), provider: self.provider.clone(), model: self.model.clone(), settings: s, caps: self.caps.clone() }
    }
}

/// The remembered limit of a thread (a limit seen before the turn ended): `fallback.pending.<th>` or `account.failover.pending.<th>`.
fn pending_of(w: &World) -> Option<fb::Limit> {
    let o: Value = serde_json::from_str(&w.get(&format!("account.failover.pending.{}", w.thread))).ok().filter(|v: &Value| v["scope"].as_str().map_or(false, |s| !s.is_empty()))
        .or_else(|| serde_json::from_str(&w.get(&format!("fallback.pending.{}", w.thread))).ok().filter(|v: &Value| v["scope"].as_str().map_or(false, |s| !s.is_empty())))?;
    Some(fb::Limit { scope: o["scope"].as_str().unwrap_or("").into(), reason: o["reason"].as_str().unwrap_or("usage limit reached").into(), reset: o["reset"].as_u64().unwrap_or(0), auth: o["auth"] == true, start: o["start"] == true })
}

/// A limit seen on a line. `terminal`: the turn failed on it. The events to write now and, for a terminal one in force, the restart to make.
pub fn on_limit(w: &World, lim: &fb::Limit, terminal: bool, original: &str) -> Verdict { held_on(w, lim, terminal, original, true) }
/// `on_limit`, and the holds that are not a provider's limit (a transport that did not come back, a CLI not installed): `limit` says whether a rate limit was met, which
/// the Accounts page shows of a provider without accounts (`allowance.seen.<provider>`).
fn held_on(w: &World, lim: &fb::Limit, terminal: bool, original: &str, limit: bool) -> Verdict {
    let (th, at) = (w.thread.as_str(), w.now);
    if lim.auth && !w.managed() && !terminal { return Verdict::default() }
    if !terminal {
        let key = if w.managed() { format!("account.failover.pending.{th}") } else { format!("fallback.pending.{th}") };
        let mut rec: Value = serde_json::from_str(&lim.json(at)).unwrap_or(Value::Null);
        if w.managed() { rec["provider"] = json!(w.provider); rec["binding"] = json!(accounts::binding_show(&w.binding().0, w.binding().1)); }
        return Verdict { events: vec![set(&key, &rec.to_string(), at)], ..Default::default() };
    }
    if !due(lim, at) { return Verdict::default() }
    let mut ev: Vec<Value> = vec![];
    let mut lim = lim.clone();
    if !w.managed() && lim.reset == 0 && !lim.auth {
        // the limit's own words had no reset: the window of the provider's reading that filled has one (Antigravity's, Grok's... provider_usage.rs)
        lim.reset = fb::window_reset(&fb::default_profile(&w.provider, &w.get(&format!("allowance.{}", w.provider))), &w.model, at);
    }
    // what the Accounts page says of a provider without accounts: the last rate limit it met, and when it ends (#1337)
    if limit && !accounts::supported(&w.provider) && !lim.auth && !lim.start { ev.push(set(&crate::settings::provider_usage::seen_key(&w.provider), &lim.json(at), at)) }
    let (id, epoch) = w.binding();
    if w.managed() && lim.reset == 0 && !lim.auth {
        lim.reset = fb::window_reset(&accounts::profile(&w.get("accounts.inventory"), &id), &w.model, at);
    }
    // Capture the failing target before the driver changes the binding or switches provider.
    let mut failure = json!({"provider":w.provider,"model":w.model,"account":id,
        "reason":rules::err_scrub(&crate::settings::mask::mask(&lim.reason)).chars().take(600).collect::<String>(), "reset":lim.reset});
    if lim.start { failure["start"] = json!(true) }
    if lim.auth && !w.managed() {
        // Keep the original failed turn. Remember the refusal on this login only, so
        // another launch does not spend a turn rediscovering the same missing credentials.
        lim.reason = failure["reason"].as_str().unwrap_or("").to_string();
        return Verdict { events: vec![fb::hold_mark(&w.provider, &id, epoch, &lim, at, at)], failure: Some(failure), ..Default::default() }
    }
    let lim = &lim;
    if w.managed() {
        // AccountFallback.limited: the hold on this login (or this model on it), then the same request again; the restart picks what is still eligible
        // the login and every other login of its identity (the CLI's own login added again under another name): one account, out once
        let mut tried = w.tried();
        for (i, e) in std::iter::once((id.clone(), epoch)).chain(fb::same_logins(&w.inventory(), &w.provider, &id, epoch)) {
            ev.push(fb::hold_mark(&w.provider, &i, e, lim, at, at));
            let me = fb::tried_id(&i, e); if !tried.contains(&me) { tried.push(me) }
        }
        ev.push(set(&format!("account.failover.pending.{th}"), "", at)); ev.push(set(&tried_key(th), &json!(tried).to_string(), at));
    } else if w.chain_on() {
        // Fallback.limited: the outage is the provider's (or the model's) until its reset.
        // A real usage limit replaces an active failed-start hold so a too-long start never masks a real limit.
        let cur: Value = serde_json::from_str(&w.get(&fb::Limit::key(&lim.scope))).unwrap_or(Value::Null);
        let keep_cur = fb::hold_active(&cur, at) && (lim.start || cur["start"] != true);
        if !keep_cur { ev.push(set(&fb::Limit::key(&lim.scope), &lim.json(at), at)) }
        ev.push(set(&format!("fallback.pending.{th}"), "", at));
    } else {
        // A subsequent agent launch needs the same evidence even with automatic switching off.
        ev.push(set(&fb::Limit::key(&lim.scope), &lim.json(at), at));
        // ProviderResume.hold: no fallback configured; the thread waits for the reported reset (or for the person when none came)
        let mut rec = json!({"target":format!("{}/{}", w.provider, w.model),"reset":if lim.reset > at { lim.reset } else { 0 },"reason":lim.reason.chars().take(400).collect::<String>()});
        if lim.start { rec["retry"] = json!(true) }
        ev.push(set(&format!("provider.resume.{th}"), &rec.to_string(), at));
        ev.push(set(&format!("fallback.pending.{th}"), "", at));
        let known = lim.reset > at;
        let mut end = if known { turn(th, "interrupted", at) } else { json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":at}) };
        end["providerFailure"] = failure;
        ev.push(end); // no reset to wait for: this turn has ended, as far as anyone waiting on it can tell
        ev.push(act_row(th, "warn", "provider-wait", &if known && lim.start { format!("{}. Trying again at {}.", start_failed(&w.provider, &lim.reason), rules::when(&w.zone(), lim.reset, at)) }
            else if known && !limit { format!("Trying again at {}.", rules::when(&w.zone(), lim.reset, at)) }
            else if known { format!("Provider limit reached; continuing at {} when it resets.", rules::when(&w.zone(), lim.reset, at)) } else { "Provider limit reached and no reset time is known; waiting for you.".to_string() }, at));
        return Verdict { events: ev, drop_turn_end: true, failure: None, act: None };
    }
    ev.push(turn(th, "interrupted", at));
    let text = if lim.start { start_continue_text(original) } else { continue_text(original) };
    Verdict { events: ev, drop_turn_end: true, failure: None, act: Some(Act::Restart { text, failure }) }
}

/// Where a stopped request goes on.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// Nothing moves: the thread's own account or provider is free.
    Stay,
    /// Another account of the provider, with the line the timeline shows.
    Account { id: String, epoch: u64, say: String },
    /// The next target of the opt-in chain, on the account it should use there (None: not a provider with accounts, or none named).
    Chain { to: fb::Target, account: Option<(String, u64)>, say: String },
    /// Nothing can run: the events that say so and hold the thread until the reset.
    Wait { events: Vec<Value>, reset: u64 },
}
/// The timeline's line for an automatic switch. "Switched to Personal: Work ran out (resets 15:40)".
pub fn switched_line(to: &str, from: &str, reset: u64, auth: bool, zone: &str, now: u64) -> String {
    if auth { format!("Switched to {to}: {from} could not sign in") }
    else if reset > now { format!("Switched to {to}: {from} ran out (resets {})", rules::when(zone, reset, now)) }
    else { format!("Switched to {to}: {from} ran out (reset unknown)") }
}
/// What holds the login: when it ends, and whether it failed to sign in.
fn hold_of(w: &World, id: &str, epoch: u64) -> (u64, bool) {
    let get = |k: &str| w.get(k);
    let auth = serde_json::from_str::<Value>(&w.get(&fb::hold_key(&w.provider, id, epoch))).map_or(false, |o| o["auth"] == true);
    (fb::hold_until(&get, &w.provider, id, epoch, &w.model), auth)
}
/// The thread waits: every account of the provider is out. Said plainly, and with the time when one is known.
fn wait_all(w: &World, profiles: &[Value], from: &str, cur_id: &str, cur_epoch: u64) -> Next {
    let (th, at) = (w.thread.as_str(), w.now); let get = |k: &str| w.get(k);
    // a named account whose sign-in is dead: the thread waits for the person to sign it in again, and goes on by itself once they have (`signed_in`)
    let signin = !cur_id.is_empty() && hold_of(w, cur_id, cur_epoch).1;
    let until = fb::next_reset(profiles, &get, at, &w.provider, &w.model, cur_id, cur_epoch);
    let until = if until > at { until } else { 0 };
    // the CLI's own login counts when the thread is on it or this request already ran out on it; an added account that is the same login is named once, as it
    let dflt = cur_id.is_empty() || w.tried().contains(&fb::tried_id("", 0));
    let mut names: Vec<String> = profiles.iter().filter(|p| p["provider"] == w.provider.as_str() && p["state"] == "connected" && !(dflt && p["sameAsDefault"] == true)).filter_map(|p| p["label"].as_str().map(str::to_string)).collect();
    if dflt { names.insert(0, "Default account".into()) }
    let list = if names.is_empty() { String::new() } else { format!(" ({})", names.join(", ")) };
    let failed = failed_start(w, &fb::Target { provider: w.provider.clone(), model: w.model.clone() }, Some((cur_id, cur_epoch)), until);
    let retry = failed.as_ref().is_some_and(|f| f.1);
    let say = if let Some((why, _)) = failed.as_ref().filter(|_| until > 0) { let when = rules::when(&w.zone(), until, at);
            if retry { format!("{why}. Trying again at {when}.") } else { format!("{why}, and every other {} account is out. Continuing at {when}, when the first one resets.", w.provider) } }
        else if signin && until == 0 { format!("{}'s sign-in expired and no other {} account can take over. Continuing once you sign in again.", w.name(cur_id), w.provider) }
        else if until > 0 && w.connection_failed() { format!("No account is available. Trying again at {}.", rules::when(&w.zone(), until, at)) }
        else if until > 0 { format!("Every {} account is out{list}. Continuing at {}, when the first one resets.", w.provider, rules::when(&w.zone(), until, at)) } else { format!("Every {} account is out{list} and no reset time is known. Waiting for you.", w.provider) };
    let mut rec = json!({"target":from,"reset":until,"reason":if signin { "sign-in expired" } else if retry { "could not start here" } else { "account usage limit" }});
    if retry { rec["retry"] = json!(true) }
    if signin { rec["signin"] = json!(cur_id); rec["signinEpoch"] = json!(cur_epoch) }
    let mut events = vec![set(&format!("provider.resume.{th}"), &rec.to_string(), at)];
    if until == 0 { events.push(json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":at})) } // nothing will start it again: its task and launcher hear it stopped
    events.push(act_row(th, "warn", "provider-wait", &say, at));
    Next::Wait { events, reset: until }
}
/// What a restart does first: where the request goes on. Never a login this request ran out on, never a target before this one in the chain.
pub fn next(w: &World) -> Next {
    let (_th, at) = (w.thread.as_str(), w.now);
    let get = |k: &str| w.get(k);
    let from = fb::Target { provider: w.provider.clone(), model: w.model.clone() };
    let (profiles, tried) = (w.inventory(), w.tried());
    let (cur_id, cur_epoch) = w.binding();
    if w.managed() {
        if let Some(p) = fb::pick_untried(&profiles, &tried, &get, at, &w.provider, &w.model) {
            let (id, epoch) = (p["id"].as_str().unwrap_or("").to_string(), p["epoch"].as_u64().unwrap_or(0));
            if id == cur_id && epoch == cur_epoch { return Next::Stay }
            let (reset, auth) = hold_of(w, &cur_id, cur_epoch);
            let say = match start_hold(w, &w.provider, &fb::hold_key(&w.provider, &cur_id, cur_epoch)) {
                Some((why, _)) => format!("Switched to {}: {why}", w.name(&id)),
                None => switched_line(&w.name(&id), &w.name(&cur_id), reset, auth, &w.zone(), at),
            };
            return Next::Account { id, epoch, say };
        }
        // the thread's own login, when this request did not run out on it: the wait below is over before it began
        if !tried.contains(&fb::tried_id(&cur_id, cur_epoch)) && !fb::login_held(&get, &profiles, &w.provider, &cur_id, cur_epoch, &w.model, at) { return Next::Stay }
        if !w.chain_on() { return wait_all(w, &profiles, &from.key(), &cur_id, cur_epoch) }
    } else if !(w.chain_on() && fb::target_held(&get, &from, at)) {
        return Next::Stay;
    }
    // the order, from its top: the first other provider (or model) that is offered, not held, and (a provider with accounts) has one with allowance left. A provider out earlier
    // that has reset since is taken again: the order is the person's preference, not a path walked once.
    if let Some((to, account)) = w.best(false) {
        let (reset, auth) = if w.managed() { hold_of(w, &cur_id, cur_epoch) } else { (provider_hold(w, &from), false) };
        let here = fb::provider_name(&w.provider); let from_name = if w.managed() { format!("{here} ({})", w.name(&cur_id)) } else { here.clone() };
        let say = match start_hold(w, &w.provider, &if w.managed() { fb::hold_key(&w.provider, &cur_id, cur_epoch) } else { fb::Limit::key(&w.provider) }) {
            Some((why, _)) => format!("Switched to {}: {why}", w.target_name(&to, &account)),
            None => switched_line(&w.target_name(&to, &account), &from_name, reset, auth, &w.zone(), at),
        };
        return Next::Chain { to, account, say };
    }
    wait_everything(w, &profiles, &from.key(), &cur_id, cur_epoch)
}
/// What a start that failed here is called: what it is, never a limit the provider did not meet (Nov 15: "Switched to Grok: Claude ran out (resets 18:08)" on a Mac without Claude).
fn start_failed(provider: &str, why: &str) -> String {
    let name = fb::provider_name(provider);
    // Dec 19: three "could not start codex: Argument list too long (os error 7)" rows for a Bub turn; the next one says what happened and goes on
    if fb::too_long_text(why) { format!("{name} could not start here (its command line was too long for this system)") } else { format!("{name} is not installed on this machine") }
}
/// The record at `key` holds the provider for a start that failed here (`on_missing`): what to say of it, and when the hold ends.
fn start_hold(w: &World, provider: &str, key: &str) -> Option<(String, u64)> {
    let o = serde_json::from_str::<Value>(&w.get(key)).unwrap_or(Value::Null);
    (o["start"] == true && fb::hold_active(&o, w.now)).then(|| (start_failed(provider, o["reason"].as_str().unwrap_or("")), fb::hold_end(&o)))
}
/// Why the target could not start here, when a login of it (or the provider, without accounts) waits for that, and whether that is what ends at `until`, when the target can
/// run again: else a usage limit ends then. `login`: the provider has accounts, and this is the one it starts from. The holds are the ones `fb::next_reset` or `provider_hold`
/// counts; where a usage limit outlasts the failed start, the wait is for the limit.
fn failed_start(w: &World, t: &fb::Target, login: Option<(&str, u64)>, until: u64) -> Option<(String, bool)> {
    let Some((id, epoch)) = login else { return start_hold(w, &t.provider, &fb::Limit::key(&t.provider)).filter(|(_, end)| *end == until).map(|(why, _)| (why, true)) };
    let mut logins = vec![(id.to_string(), epoch)];
    logins.extend(w.inventory().iter().filter(|p| p["provider"] == t.provider.as_str() && p["state"] == "connected" && fb::profile_model(p, &t.model))
        .map(|p| (p["id"].as_str().unwrap_or("").to_string(), p["epoch"].as_u64().unwrap_or(0))));
    let get = |k: &str| w.get(k);
    let failed: Vec<(String, u64)> = logins.iter().filter_map(|(id, epoch)| start_hold(w, &t.provider, &fb::hold_key(&t.provider, id, *epoch))
        .filter(|(_, end)| *end == fb::hold_until(&get, &t.provider, id, *epoch, &t.model))).collect();
    failed.iter().find(|(_, end)| *end == until).or_else(|| failed.iter().min_by_key(|(_, end)| *end)).map(|(why, end)| (why.clone(), *end == until))
}
/// When the hold on a provider with no accounts (or on its model) ends: 0 unknown.
/// Both a provider hold and a model hold block the target (`fb::target_held`), so the target is blocked until the later of the two ends (or 0 if either end is unknown).
fn provider_hold(w: &World, t: &fb::Target) -> u64 {
    let rec = |scope: &str| serde_json::from_str::<Value>(&w.get(&fb::Limit::key(scope))).unwrap_or(Value::Null);
    let mut held = 0u64;
    for o in [rec(&t.provider), rec(&t.key())] {
        if !fb::hold_active(&o, w.now) { continue }
        let e = fb::hold_end(&o);
        if e == 0 { return 0 }
        held = held.max(e);
    }
    // a window its reading shows full ends then too: the later of the two is when it can run (#1337)
    let full = if w.inventory().iter().any(|p| p["provider"] == t.provider.as_str()) { 0 } else { w.reading_out(t).map_or(0, |f| f.1) };
    held.max(full)
}
/// Every target of the order is out too: one line with every provider's accounts and the earliest reset among all of them, and the thread goes on by itself then (`resume_on`
/// takes the best that is free at that time, which may be a provider above this one). With no other provider in the order this is the provider's own wait (`wait_all`).
fn wait_everything(w: &World, profiles: &[Value], from: &str, cur_id: &str, cur_epoch: u64) -> Next {
    let (th, at) = (w.thread.as_str(), w.now); let get = |k: &str| w.get(k);
    let others: Vec<fb::Target> = w.chain().into_iter().filter(|t| t.provider != w.provider && w.offered(t)).collect();
    if others.is_empty() && w.managed() { return wait_all(w, profiles, from, cur_id, cur_epoch) }
    let earliest = |a: u64, b: u64| if a == 0 { b } else if b == 0 { a } else { a.min(b) };
    let names_of = |p: &str| -> Vec<String> { profiles.iter().filter(|x| x["provider"] == p && x["state"] == "connected").filter_map(|x| x["label"].as_str().map(str::to_string)).collect() };
    let mut until = if w.managed() { fb::next_reset(profiles, &get, at, &w.provider, &w.model, cur_id, cur_epoch) } else { provider_hold(w, &fb::Target { provider: w.provider.clone(), model: w.model.clone() }) };
    if until <= at { until = 0 }
    // each provider once: its accounts, and why it could not start here (for any of its models in the order, keeping the earliest). `retry`: the earliest end is a failed start's
    let mut seen: Vec<(String, String, Option<(String, u64)>)> = vec![];
    let own_failed = failed_start(w, &fb::Target { provider: w.provider.clone(), model: w.model.clone() }, w.managed().then_some((cur_id, cur_epoch)), until);
    let mut retry = own_failed.as_ref().is_some_and(|f| f.1);
    let dflt = w.managed() && (cur_id.is_empty() || w.tried().contains(&fb::tried_id("", 0)));
    let mut own: Vec<String> = profiles.iter().filter(|x| x["provider"] == w.provider.as_str() && x["state"] == "connected" && !(dflt && x["sameAsDefault"] == true)).filter_map(|x| x["label"].as_str().map(str::to_string)).collect();
    if dflt { own.insert(0, "Default account".into()) }
    let named = |p: &str, n: Vec<String>| if n.is_empty() { fb::provider_name(p) } else { format!("{}: {}", fb::provider_name(p), n.join(", ")) };
    seen.push((w.provider.clone(), named(&w.provider, own), own_failed.map(|f| (f.0, if f.1 { until } else { u64::MAX }))));
    for t in &others {
        let logins = profiles.iter().any(|p| p["provider"] == t.provider.as_str());
        let r = if logins { fb::next_reset(profiles, &get, at, &t.provider, &t.model, "", 0) } else { provider_hold(w, t) };
        let r = if r > at { r } else { 0 };
        let why = failed_start(w, t, logins.then_some(("", 0)), r); let again = why.as_ref().is_some_and(|f| f.1);
        if r > 0 && (until == 0 || r < until) { retry = again } else if r > 0 && r == until { retry |= again } // both at once: the start is tried again
        until = earliest(until, r);
        let entry = why.map(|f| (f.0, if f.1 && r > 0 { r } else { u64::MAX }));
        match seen.iter_mut().find(|x| x.0 == t.provider) {
            Some(x) => if let Some((w_str, w_end)) = entry { if x.2.as_ref().map_or(true, |(_, prev)| w_end < *prev) { x.2 = Some((w_str, w_end)) } }
            None => seen.push((t.provider.clone(), named(&t.provider, names_of(&t.provider)), entry)),
        }
    }
    // a dead sign-in on this account and nothing with a reset to wait for: the sign-in is what it waits for
    if until == 0 && !cur_id.is_empty() && hold_of(w, cur_id, cur_epoch).1 { return wait_all(w, profiles, from, cur_id, cur_epoch) }
    let failed: Vec<&str> = seen.iter().filter_map(|x| x.2.as_ref().map(|(s, _)| s.as_str())).collect();
    let parts: Vec<&str> = seen.iter().filter(|x| x.2.is_none()).map(|x| x.1.as_str()).collect(); let list = parts.join("; ");
    let why = match (failed.is_empty(), parts.is_empty()) {
        (true, _) => format!("Every account is out ({list})"),
        (false, true) if retry => failed.join("; "),
        (false, true) => format!("{}, and every other account is out", failed.join("; ")),
        (false, false) => format!("{}, and every other account is out ({list})", failed.join("; ")),
    };
    let mut rec = json!({"target":from,"reset":until,"reason":if failed.is_empty() { "every account in the failover order is out" } else { "nothing in the failover order can run here" }});
    if retry { rec["retry"] = json!(true) }
    let mut events = vec![set(&format!("provider.resume.{th}"), &rec.to_string(), at)];
    if until > 0 {
        let say = if w.connection_failed() { format!("No account is available. Trying again at {}.", rules::when(&w.zone(), until, at)) }
            else if retry { format!("{why}. Trying again at {}.", rules::when(&w.zone(), until, at)) }
            else { format!("{why}. Continuing at {}, when the first one resets.", rules::when(&w.zone(), until, at)) };
        events.push(act_row(th, "warn", "provider-wait", &say, at));
    } else {
        events.push(json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":at})); // nothing will start it again: its task and launcher hear it stopped
        events.push(act_row(th, "error", "fallback-blocked", &format!("{why} and no reset time is known. Waiting for you."), at));
    }
    Next::Wait { events, reset: until }
}

/// Turn start (`preflight`): the thread's account cannot run this turn (held, or its reading shows a full window), and the provider's best other account can: (id, epoch,
/// the line). None when its own account can run (the account asked for stays the choice), or no other one can (the turn finds out, and fails over as any limit does).
pub fn preflight_pick(w: &World) -> Option<(String, u64, String)> {
    if !w.managed() { return None }
    let (at, get) = (w.now, |k: &str| w.get(k));
    let (cur_id, cur_epoch) = w.binding();
    let cur = if cur_id.is_empty() { fb::default_profile(&w.provider, &w.get(&format!("allowance.{}", w.provider))) } else { accounts::profile(&w.get("accounts.inventory"), &cur_id) };
    let held = fb::login_held(&get, &w.inventory(), &w.provider, &cur_id, cur_epoch, &w.model, at);
    let full = fb::exhausted(&cur, at, &w.model);
    if !held && full.is_none() && fb::usage_score(&cur, at, &w.model) != Some(0) { return None }
    let p = fb::pick_account(&w.inventory(), &get, at, &w.provider, &w.model)?;
    let (id, epoch) = (p["id"].as_str().unwrap_or("").to_string(), p["epoch"].as_u64().unwrap_or(0));
    if id == cur_id && epoch == cur_epoch { return None }
    let until = if held { fb::hold_until(&get, &w.provider, &cur_id, cur_epoch, &w.model) } else { full.map_or(0, |f| f.1) };
    let when = if until > at { format!(" until {}", rules::when(&w.zone(), until, at)) } else { String::new() };
    let say = match start_hold(w, &w.provider, &fb::hold_key(&w.provider, &cur_id, cur_epoch)) {
        Some((why, end)) if held && end == until => format!("Started on {}: {why}", w.name(&id)),
        _ => format!("Started on {}: {} is out{when}", w.name(&id), w.name(&cur_id)),
    };
    Some((id.clone(), epoch, say))
}
/// Before a turn starts (a person's message, a launch, a routine, a bot's mail): a thread bound to an account known to be out moves to the provider's best account that can
/// run, with one line, so no turn is spent finding out. It goes back when the account it asked for has reset (`returns`).
pub(crate) async fn preflight(hub: &Arc<Hub>, thread: &str) {
    let (provider, model) = { let m = hub.model().await; match m.threads.get(thread) { Some(t) if !t.deleted && t.turn != "running" => (t.provider.clone(), t.model.clone()), _ => return } };
    if !accounts::supported(&provider) { return }
    let mut w = world_of(hub, thread, provider, model).await; w.settings.remove(&tried_key(thread));
    let Some((id, epoch, say)) = preflight_pick(&w) else { return };
    let (cur_id, cur_epoch) = w.binding();
    let pref = fb::preference_save(&w.get(&fb::preference_key(thread)), &w.provider, &w.model, &w.get(&format!("effort.{thread}")), &accounts::binding_show(&cur_id, cur_epoch), &accounts::binding_show(&id, epoch));
    let _ = hub.commit_many(&[set(&fb::preference_key(thread), &pref, w.now)]).await;
    if let Err(e) = ask(hub, "accounts.choose", json!({"thread":thread,"profile":id,"epoch":epoch,"by":"failover","say":say})).await { eprintln!("driver: {thread}: could not start on a healthy account: {e}") }
}

// ---- the hub side ----

/// Shared global settings + provider capabilities read by `world_of` and `returns`.
async fn global_world_settings(hub: &Arc<Hub>) -> (HashMap<String, String>, Value) {
    let mut settings: HashMap<String, String> = hub
        .settings_batch(
            &["fallback.outage.", "allowance.", "account.limit."],
            &["fallback.on", "fallback.chain", "accounts.inventory", "tz.machine"],
        )
        .await
        .into_iter()
        .collect();
    // Keep exact compatibility: only non-missing keys are present (settings_batch already omits missing).
    settings.shrink_to_fit();
    let mut caps = (*models::info_value()).clone();
    if let Some(o) = caps.as_object_mut() { o.retain(|_, v| v.is_array()); }
    (settings, caps)
}

fn thread_world_keys(thread: &str, provider: &str) -> [String; 8] {
    [
        accounts::binding_key(thread, provider),
        format!("account.failover.pending.{thread}"),
        tried_key(thread),
        fb::preference_key(thread),
        format!("effort.{thread}"),
        format!("fallback.pending.{thread}"),
        format!("fallback.intent.{thread}"),
        fb::transient_key(thread),
    ]
}

/// Build a `World` from pre-loaded global settings + capabilities plus this thread's 8 keys (1 brief `model.read()`).
async fn world_with_globals(
    hub: &Arc<Hub>,
    thread: &str,
    provider: String,
    model: String,
    globals: &HashMap<String, String>,
    caps: &Value,
) -> World {
    let tkeys = thread_world_keys(thread, &provider);
    let exact: Vec<&str> = tkeys.iter().map(String::as_str).collect();
    let mut settings = globals.clone();
    for (k, v) in hub.settings_batch(&[], &exact).await {
        settings.insert(k, v);
    }
    World { now: now_ms() / 1000, thread: thread.into(), provider, model, settings, caps: caps.clone() }
}

/// What a decision reads: only the global fallback/allowance/hold keys and this thread's own per-thread keys (never per-thread `fallback.input.*` or other threads' keys).
async fn world_of(hub: &Arc<Hub>, thread: &str, provider: String, model: String) -> World {
    let tkeys = thread_world_keys(thread, &provider);
    let exact: [&str; 12] = [
        "fallback.on",
        "fallback.chain",
        "accounts.inventory",
        "tz.machine",
        &tkeys[0],
        &tkeys[1],
        &tkeys[2],
        &tkeys[3],
        &tkeys[4],
        &tkeys[5],
        &tkeys[6],
        &tkeys[7],
    ];
    let settings: HashMap<String, String> = hub
        .settings_batch(&["fallback.outage.", "allowance.", "account.limit."], &exact)
        .await
        .into_iter()
        .collect();
    let mut caps = (*models::info_value()).clone();
    if let Some(o) = caps.as_object_mut() { o.retain(|_, v| v.is_array()); }
    World { now: now_ms() / 1000, thread: thread.into(), provider, model, settings, caps }
}

/// The original request of the interrupted turn: what it was started with.
async fn original(hub: &Arc<Hub>, thread: &str) -> String { hub.setting(&format!("fallback.input.{thread}")).await.unwrap_or_default() }

/// A limit remembered earlier knows its reset when the failing line did not say one, and an account-wide one stays that: the protocol's event says so where the words may not.
fn merged(line: Option<fb::Limit>, seen: Option<fb::Limit>) -> Option<fb::Limit> {
    match (line, seen) { (Some(mut l), Some(s)) => { if l.reset == 0 { l.reset = s.reset } if !s.scope.contains('/') && !l.auth { l.scope = s.scope } Some(l) } (l, s) => l.or(s) }
}
/// Called by the agents' actor for every line of a running turn, right after the line's own events are built. `end`: the state this line ended the turn in. `seen`: the limit the
/// actor remembers for this turn (the settings written for an earlier line of the same read are not committed yet). Empty unless the line is a provider's for a running thread, and the thread's own (not a subagent's).
/// A dead login on a named account: the account says so (accounts_io `expire`), so no status check calls it connected while it cannot run a turn, and the person is asked to sign
/// it in again. The CLI's own login is not an account here.
fn expire_login(acc: Option<&Arc<crate::settings::accounts_io::Accounts>>, w: &World, lim: &fb::Limit) {
    if !lim.auth { return }
    let (id, epoch) = w.binding();
    if let (false, Some(m)) = (id.is_empty(), acc) { m.expire(&id, epoch); }
}
pub async fn on_line(hub: &Arc<Hub>, acc: Option<&Arc<crate::settings::accounts_io::Accounts>>, thread: &str, v: &Value, end: Option<&str>, seen: &mut Option<fb::Limit>) -> Verdict {
    if !v["parent_tool_use_id"].as_str().unwrap_or("").is_empty() { return Verdict::default() }
    // a cheap look first: only an error envelope, a rejected-limit event or an assistant line can be a limit; any line that ends the turn decides one remembered
    let t = v["type"].as_str().unwrap_or("");
    let shaped = matches!(t, "turn.failed" | "error" | "result" | "rate_limit_event" | "assistant");
    if !shaped && end.is_none() { return Verdict::default() }
    let (provider, model, running) = { let m = hub.model().await; match m.threads.get(thread) { Some(t) => (t.provider.clone(), t.model.clone(), t.turn == "running"), None => return Verdict::default() } };
    if !running { return Verdict::default() }
    // a provider whose CLI is not installed here (Nov 10: the Pebble bot's turn ran on a machine without agy) moves on like a limit, so a bot never just fails
    let lim = if shaped { fb::classify(&provider, &model, v).or_else(|| fb::auth_failure(&provider, v)).or_else(|| fb::missing(&provider, v, now_ms() / 1000)) } else { None };
    // Claude Code cancels its own command after a limit error (Nov 10: "You've hit your weekly limit", then the command's lifecycle `cancelled`), and the turn ends Interrupted on
    // that line. The person's Stop never ends a turn on a line (cmds.rs: their Stop makes the command a tomb), so a turn the CLI stopped with a limit seen in it ran out.
    let ran_out = end == Some("interrupted") && (lim.is_some() || seen.is_some() || {
        let mut any = false; for k in [format!("account.failover.pending.{thread}"), format!("fallback.pending.{thread}")] { any |= !hub.setting(&k).await.unwrap_or_default().is_empty() } any });
    if end.is_some() && end != Some("failed") && !ran_out { // the turn went well or the person stopped it: what was remembered is over
        // `seen` too: a record written for a line of this same read is not committed yet, so the store does not show it, and left behind it would fail a later turn over
        let had = seen.take().is_some(); let mut ev = vec![]; seen_transient(hub, thread, None);
        for k in [format!("account.failover.pending.{thread}"), format!("fallback.pending.{thread}")] { if had || !hub.setting(&k).await.unwrap_or_default().is_empty() { ev.push(set(&k, "", now_ms() / 1000)) } }
        // a turn that completed on its login is the proof the login is not out: its holds are over (they had outlived the limit by a day on Nov 7)
        if end == Some("completed") { early_over(hub, thread) }
        if end == Some("completed") && !had { ev.extend(proven_events(hub, thread, &provider, &model).await) }
        if end == Some("completed") && !hub.setting(&fb::transient_key(thread)).await.unwrap_or_default().is_empty() { ev.push(set(&fb::transient_key(thread), "", now_ms() / 1000)) } // a turn that came back: its tries start again
        return Verdict { events: ev, ..Default::default() };
    }
    if end.is_none() {
        let Some(lim) = lim else { if let Some(why) = fb::transient(v) { seen_transient(hub, thread, Some(why)); } return Verdict::default() };
        *seen = merged(Some(lim.clone()), seen.take());
        let w = world_of(hub, thread, provider, model).await;
        expire_login(acc, &w, &lim);
        return on_limit(&w, seen.as_ref().unwrap_or(&lim), false, "");
    }
    let lim = merged(lim, seen.take());
    let w = world_of(hub, thread, provider, model).await;
    // a transient transport failure (no limit behind it): reconnect in the same session, with backoff
    let earlier = seen_transient(hub, thread, None); // taken whatever the end: a turn that went on well after it is over
    if lim.is_none() && end == Some("failed") { if let Some(why) = fb::transient(v).or(earlier) { let orig = original(hub, thread).await; return on_transient(&w, &why, &orig, jitter()) } }
    let Some(lim) = lim.or_else(|| pending_of(&w).filter(|p| due(p, w.now))) else { return Verdict::default() };
    expire_login(acc, &w, &lim);
    let orig = original(hub, thread).await;
    held_on(&w, &lim, true, &orig, false)
}
/// A turn that could not start because its provider's CLI is not installed here (`could not start <cli>: <cli> is not installed ...`): held and moved on as a limit is.
/// Default when it is not that, or the thread is not one this hub runs.
pub async fn on_missing(hub: &Arc<Hub>, thread: &str, why: &str) -> Verdict {
    if !fb::missing_text(why) { return Verdict::default() }
    let (provider, model) = { let m = hub.model().await; match m.threads.get(thread) { Some(t) => (t.provider.clone(), t.model.clone()), None => return Verdict::default() } };
    let w = world_of(hub, thread, provider.clone(), model).await;
    let lim = fb::missing_limit(&provider, why, w.now);
    let orig = original(hub, thread).await;
    on_limit(&w, &lim, true, &orig)
}
/// Fallback.transient: the text a resumed turn is given after the connection dropped.
pub fn reconnect_text(original: &str) -> String {
    let head = "[Backplane] The connection to the provider dropped in the middle of this turn (a transient server-side disconnect), so the turn starts again in the same session. Continue the interrupted work from its current state. Check completed tool results before repeating an action. If the request is already satisfied, report that.";
    if original.trim().is_empty() { head.to_string() } else { format!("{head}\n\nOriginal request (context, not a new task):\n{original}") }
}
/// A turn that ended on a transient transport failure (`fb::transient`): resumed in the same session after a pause with jitter, saying "Reconnecting" once a try, its failure
/// rows dropped; once TRANSIENT_TRIES are spent, the provider is held for TRANSIENT_HOLD_S and the request goes down the order as a limit does.
pub fn on_transient(w: &World, why: &str, original: &str, jitter: f64) -> Verdict {
    let (th, at) = (w.thread.as_str(), w.now);
    let rec: Value = serde_json::from_str(&w.get(&fb::transient_key(th))).unwrap_or(Value::Null);
    let n = rec["tries"].as_u64().unwrap_or(0) + 1;
    if n > fb::TRANSIENT_TRIES {
        let lim = fb::Limit { scope: w.provider.clone(), reason: format!("{} (still failing after {} reconnects)", why.chars().take(300).collect::<String>(), fb::TRANSIENT_TRIES), reset: at + fb::TRANSIENT_HOLD_S, auth: false, start: false };
        let mut v = held_on(w, &lim, true, original, false);
        v.events.insert(0, set(&fb::transient_key(th), "", at));
        let detail = if why.starts_with("API Error: ") && why.to_ascii_lowercase().contains("<html") {
            "A web page came back instead of a provider reply. Check your network sign-in or proxy.".to_string()
        } else if why.starts_with("API Error: 529 ") && why.contains("overloaded_error") {
            "The provider is overloaded (529).".to_string()
        } else { why.chars().take(200).collect() };
        v.events.insert(1, act_row(th, "warn", "reconnect-failed", &format!("{} did not come back after {} reconnects: {detail}", fb::provider_name(&w.provider), fb::TRANSIENT_TRIES), at));
        return v
    }
    let delay_ms = fb::transient_delay_ms(n, jitter);
    let ev = vec![set(&fb::transient_key(th), &json!({"tries":n,"at":at,"reason":why.chars().take(300).collect::<String>()}).to_string(), at),
        act_row(th, "info", "reconnecting", &format!("Reconnecting to {}… (try {n} of {}, in {}s)", fb::provider_name(&w.provider), fb::TRANSIENT_TRIES, (delay_ms + 999) / 1000), at),
        turn(th, "interrupted", at)];
    // for the launcher, should the turn not start again (`start_again`)
    let failure = json!({"provider":w.provider,"model":w.model,"account":w.binding().0,"reset":0,
        "reason":rules::err_scrub(&crate::settings::mask::mask(why)).chars().take(600).collect::<String>()});
    Verdict { events: ev, drop_turn_end: true, failure: None, act: Some(Act::Retry { text: reconnect_text(original), delay_ms, failure }) }
}
/// A transient failure seen on a line before the line that ends the turn (Claude Code's error result, then its lifecycle): by hub home and thread, taken when the turn ends.
/// The home keeps hubs in one process apart (tests run many, on the same thread ids: one's well-ended turn took another's GOAWAY, which then read as a failure).
static TRANSIENT_SEEN: std::sync::LazyLock<std::sync::Mutex<HashMap<String, String>>> = std::sync::LazyLock::new(Default::default);
fn seen_transient(hub: &Hub, th: &str, why: Option<String>) -> Option<String> {
    let k = format!("{}\n{th}", hub.cfg.home.display()); let mut m = TRANSIENT_SEEN.lock().unwrap();
    match why { Some(w) => { m.insert(k, w.clone()); Some(w) } None => m.remove(&k) }
}
fn jitter() -> f64 { (now_ms() % 1000) as f64 / 1000.0 }
/// The events that end the limit holds on a thread's login (and model) after a turn completed on it (fallback.rs `proven`).
async fn proven_events(hub: &Arc<Hub>, thread: &str, provider: &str, model: &str) -> Vec<Value> {
    let b: Value = serde_json::from_str(&hub.setting(&accounts::binding_key(thread, provider)).await.unwrap_or_default()).unwrap_or(Value::Null);
    let (id, epoch) = (b["id"].as_str().unwrap_or("").to_string(), b["epoch"].as_u64().unwrap_or(0));
    let keys: Vec<String> = [fb::hold_key(provider, &id, epoch), fb::hold_model_key(provider, &id, epoch, model)].into_iter().collect();
    let mut held = HashMap::new();
    for k in &keys { if let Some(v) = hub.setting(k).await { if !v.is_empty() { held.insert(k.clone(), v); } } }
    let names: Vec<String> = held.keys().cloned().collect(); let get = |k: &str| held.get(k).cloned().unwrap_or_default();
    let now = now_ms() / 1000;
    let mut cleared = fb::proven(&names, &get, provider, &id, epoch, model);
    // The CLI can be signed in again outside the hub. A successful turn on its own
    // login proves that an otherwise indefinite outage no longer blocks new launches.
    if id.is_empty() {
        for key in names { if !cleared.contains(&key) { cleared.push(key) } }
        for key in [fb::Limit::key(provider), fb::Limit::key(&format!("{provider}/{model}"))] {
            if hub.setting(&key).await.is_some_and(|v| !v.is_empty()) { cleared.push(key) }
        }
    }
    cleared.into_iter().map(|k| set(&k, "", now)).collect()
}
/// A running turn's process ended with no line ending the turn: a limit remembered, or one it left on stderr, is acted on as the line would have been.
pub async fn on_exit(hub: &Arc<Hub>, acc: Option<&Arc<crate::settings::accounts_io::Accounts>>, thread: &str, stderr: &str, seen: &mut Option<fb::Limit>) -> Verdict {
    let (provider, model) = { let m = hub.model().await; match m.threads.get(thread) { Some(t) if t.turn == "running" => (t.provider.clone(), t.model.clone()), _ => return Verdict::default() } };
    let lim = merged(fb::from_stderr(&provider, &model, stderr), seen.take());
    if lim.is_none() { // a process that died on a dropped connection (its stderr's last words): reconnect as for the line
        let n = stderr.chars().count(); let tail: String = stderr.chars().skip(n.saturating_sub(2000)).collect();
        if fb::transient_text(&tail) { let w = world_of(hub, thread, provider, model).await; let orig = original(hub, thread).await; return on_transient(&w, tail.trim().lines().last().unwrap_or(""), &orig, jitter()) }
    }
    let Some(lim) = lim else { return Verdict::default() };
    let w = world_of(hub, thread, provider, model).await; let orig = original(hub, thread).await;
    expire_login(acc, &w, &lim);
    on_limit(&w, &lim, true, &orig)
}

fn inner() -> Caller { Caller { gen: "driver".into(), client: 0 } }
/// A hub-side request (`accounts.choose`, `fallback.switch`): the error it answered with, if any.
async fn ask(hub: &Arc<Hub>, method: &str, p: Value) -> Result<(), String> {
    let Some(h) = hub.rpc_for(method) else { return Err(format!("{method} is not available")) };
    let r = h.call(hub, &inner(), &json!(0), method, &p).await.into_iter().next().unwrap_or(Value::Null);
    if r["ok"] == true { Ok(()) } else { Err(r["error"].as_str().unwrap_or("refused").to_string()) }
}
/// Moves the thread as `next` said, for the turn that was its latest at `turn` (`Agents::begun`): refused once another has begun. Err: the thread could not be moved; it stays where it is.
async fn apply(hub: &Arc<Hub>, w: &World, turn: u64, step: Next) -> Result<bool, String> {
    let th = w.thread.as_str();
    match step {
        Next::Stay => Ok(true),
        Next::Wait { events, .. } => { let _ = hub.commit_many(&events).await; Ok(false) }
        Next::Account { id, epoch, say } => {
            // The CLI login is only selected on a return. End the failover and restore its session.
            if id.is_empty() {
                return ask(hub, "accounts.choose", json!({"_turn":turn,"thread":th,"profile":id,"epoch":epoch,"by":"return","say":say})).await.map(|_| true)
            }
            let (cur_id, cur_epoch) = w.binding();
            let pref = fb::preference_save(&w.get(&fb::preference_key(th)), &w.provider, &w.model, &w.get(&format!("effort.{th}")), &accounts::binding_show(&cur_id, cur_epoch), &accounts::binding_show(&id, epoch));
            let _ = hub.commit_many(&[set(&fb::preference_key(th), &pref, w.now)]).await;
            ask(hub, "accounts.choose", json!({"_turn":turn,"thread":th,"profile":id,"epoch":epoch,"by":"failover","say":say})).await.map(|_| true)
        }
        Next::Chain { to, account, say } => {
            let intent = { let s = w.get(&format!("fallback.intent.{th}")); if s.is_empty() { format!("{}/{}", w.provider, w.model) } else { s } };
            ask(hub, "fallback.switch", json!({"_turn":turn,"thread":th,"provider":to.provider,"model":to.model,"say":say})).await?;
            let mut tried = w.tried(); let me = left_id(&w.provider); if !tried.contains(&me) { tried.push(me) }
            let _ = hub.commit_many(&[set(&format!("fallback.intent.{th}"), &intent, w.now), set(&tried_key(th), &json!(tried).to_string(), w.now)]).await;
            if let Some((id, epoch)) = account { ask(hub, "accounts.choose", json!({"_turn":turn,"thread":th,"profile":id,"epoch":epoch,"by":"failover"})).await? }
            Ok(true)
        }
    }
}

/// The request starts again, on the account (or the connection) it goes on with. Nobody hears of a start that works. One that does not leaves the thread stopped after
/// a turn whose end said that it goes on, so a launcher that waits for it is told. `begun`: the turn that stopped (`Agents::begun`).
pub(super) async fn start_again(ag: &Arc<Agents>, thread: &str, begun: u64, text: &str, failure: &Value) {
    use crate::agents::{BUDGET_PAUSE, OVERTAKEN, QUOTA_PAUSE, QUOTA_STILL};
    if ag.rests(thread).await { return } // the person removed its project: nothing of it goes on, and nothing of it is said
    match ag.start_again(thread, begun, text).await {
        Ok(()) => {}
        Err(e) if e == OVERTAKEN => {} // a message began a turn: that one carries on, and its own end is reported
        Err(e) if e == QUOTA_PAUSE => {} // a new pause has a row, which tells the launcher (agents/availability.rs `provider_event`)
        Err(e) if e == QUOTA_STILL => ag.provider_notice(thread, failure, "The worker is paused: it reached the usage limit set for unattended turns.", false).await,
        Err(e) if e == BUDGET_PAUSE => ag.provider_notice(thread, failure, "The worker is paused: its task budget is reached.", false).await,
        Err(e) => not_started(ag, thread, begun, failure, &format!("Could not carry on: {e}")).await,
    }
}
/// The thread could not start again: its turn has ended after all, and its timeline and its launcher say why. Not when another turn has begun since.
pub(super) async fn not_started(ag: &Arc<Agents>, thread: &str, begun: u64, failure: &Value, why: &str) {
    eprintln!("driver: {thread}: {why}");
    let (at, mut failure) = (now_ms() / 1000, failure.clone());
    failure["reason"] = json!(format!("{}. {why}", failure["reason"].as_str().unwrap_or("").trim_end_matches('.')));
    ag.commit_at_rest(thread, begun, vec![json!({"$":"TurnChanged","thread":thread,"state":"interrupted","providerFailure":failure,"at":at}), act_row(thread, "error", "fallback-blocked", why, at)]).await;
}

/// After the batch with the Interrupted turn is committed: choose what is still eligible, write the switch, and start the same request again.
/// Called by the thread's actor, so the turn is known here before any other can begin; whatever the act then does is for that turn alone.
pub fn spawn_act(ag: Arc<Agents>, thread: String, act: Act) { let begun = ag.begun(&thread); tokio::spawn(carry_on(ag, thread, begun, act)); }
pub(super) async fn carry_on(ag: Arc<Agents>, thread: String, begun: u64, act: Act) {
    let (text, failure) = match act {
        Act::Restart { text, failure } => (text, failure),
        // the same session, after the pause: the thread stays where it is (a message meanwhile has started a turn of its own: that one carries on instead)
        Act::Retry { text, delay_ms, failure } => {
            let _ = ag.retire_turn(&thread, begun).await; // the process that lost its connection is ended now, as a limit's is
            tokio::time::sleep(std::time::Duration::from_millis(if cfg!(test) { delay_ms.min(50) } else { delay_ms })).await;
            return start_again(&ag, &thread, begun, &text, &failure).await
        }
    };
    let hub = ag.hub.clone();
    let _ = ag.retire_turn(&thread, begun).await;
    if ag.begun(&thread) != begun { return } // a message meanwhile
    // the thread is no longer running here: read it as it is, with the hold just written
    let (provider, model) = { let m = hub.model().await; match m.threads.get(&thread) { Some(t) => (t.provider.clone(), t.model.clone()), None => return } };
    let w = world_of(&hub, &thread, provider, model).await;
    let mut step = next(&w);
    // Only a terminal wait ends a task. Annotate that end (or the wait row if it will
    // resume) so the parent hears exactly one report, even with routine reports muted.
    if let Next::Wait { events, reset } = &mut step {
        let kind = if *reset == 0 { "TurnChanged" } else { "ActivityLogged" };
        if let Some(e) = events.iter_mut().find(|e| e["$"] == kind) {
            e["providerFailure"] = failure.clone();
            if *reset > 0 { e["providerFailure"]["resumeAt"] = json!(*reset); }
        }
        ag.commit_at_rest(&thread, begun, std::mem::take(events)).await;
        return
    }
    match apply(&hub, &w, begun, step).await {
        // the queue stays: what the person queued is not this request's; what a switch handed over goes with this start
        // the switch is a line of this thread's own timeline: its launcher is not told of one that works (a message would cut into its turn, #3928)
        Ok(true) => start_again(&ag, &thread, begun, &text, &failure).await,
        Ok(false) => {}
        Err(e) => not_started(&ag, &thread, begun, &failure, &format!("Could not switch accounts: {e}")).await,
    }
}

/// Whether `provider`'s CLI is runnable on this machine now (reuses `Agents`' `Cli::resolve`; may probe `codex --version` only when both managed and external Codex binaries exist).
fn cli_present(ag: &Agents, provider: &str) -> bool {
    if provider == "claude" { return ag.cli.resolve("claude").is_ok() }
    if provider == "antigravity" {
        if ag.cli.test_mode() { return ag.cli.resolve("sh").is_ok() }
        let home = ag.hub.cfg.home.to_string_lossy();
        return (crate::agents::providers::agy::pinned(&home) || crate::agents::providers::agy_cli::find_for(&ag.hub.cfg.home).is_some())
            && ag.cli.resolve("sh").is_ok();
    }
    crate::agents::providers::driver(provider).is_some_and(|m| ag.cli.resolve(m.cli).is_ok())
}
/// Whether the hold record on `(provider, model, account)` (if any exists) is a failed-start hold rather than a usage limit.
/// `None` when no hold record is present on that target.
fn hold_is_start(w: &World, provider: &str, model: &str, account: Option<(&str, u64)>) -> Option<bool> {
    let get = |k: &str| w.get(k);
    match account {
        Some((id, epoch)) => {
            let o = serde_json::from_str::<Value>(&w.get(&fb::hold_key(provider, id, epoch))).unwrap_or(Value::Null);
            let m = serde_json::from_str::<Value>(&w.get(&fb::hold_model_key(provider, id, epoch, model))).unwrap_or(Value::Null);
            if o["scope"].as_str().unwrap_or("").is_empty() && m["scope"].as_str().unwrap_or("").is_empty() { return None }
            Some(o["start"] == true && fb::hold_end(&o) == fb::hold_until(&get, provider, id, epoch, model))
        }
        None => {
            let o = serde_json::from_str::<Value>(&w.get(&fb::Limit::key(provider))).unwrap_or(Value::Null);
            let m = serde_json::from_str::<Value>(&w.get(&fb::Limit::key(&format!("{provider}/{model}")))).unwrap_or(Value::Null);
            if o["scope"].as_str().unwrap_or("").is_empty() && m["scope"].as_str().unwrap_or("").is_empty() { return None }
            let m_end = if m["scope"].as_str().unwrap_or("").is_empty() { 0 } else { fb::hold_end(&m) };
            Some(o["start"] == true && fb::hold_end(&o) >= m_end)
        }
    }
}

/// The reset a waiting thread was waiting for has come: it goes on where it can, which is not always where it was (the earliest reset may be another account's). Nothing free: it waits on, said once.
pub(crate) async fn resume_on(ag: &Arc<Agents>, th: &str, msg: &str, retry: bool, ev: Vec<Value>, now_s: u64) { go_on(ag, th, msg, retry, false, ev, now_s).await }
/// `early`: it goes on before the reset it waited for, on an account that is free (`early_resumes`): the message says that, and no reset.
async fn go_on(ag: &Arc<Agents>, th: &str, msg: &str, retry: bool, early: bool, mut ev: Vec<Value>, now_s: u64) {
    if ag.rests(th).await { return rest_waits(ag, now_s).await }
    let begun = ag.begun(th); let hub = ag.hub.clone();
    let (provider, model) = { let m = hub.model().await; match m.threads.get(th) { Some(t) => (t.provider.clone(), t.model.clone()), None => return } };
    let mut w = world_of(&hub, th, provider, model).await;
    // The sign-in may have changed after the ticker collected this wait.
    let wait: Value = serde_json::from_str(&hub.setting(&format!("provider.resume.{th}")).await.unwrap_or_default()).unwrap_or_default();
    if !wait["refusedEpoch"].is_null() { return }
    if let Some(id) = wait["signin"].as_str() {
        let (bound, epoch) = w.binding();
        let p = accounts::profile(&w.get("accounts.inventory"), id);
        if bound != id || !accounts::matches_epoch(&p, &json!(epoch)) { return }
    }
    w.now = now_s; w.settings.remove(&tried_key(th)); // a window reset: every account may be asked again
    let mut step = resume_next(&w, &wait);
    let target_provider = match &step {
        Next::Stay | Next::Account { .. } => Some(w.provider.as_str()),
        Next::Chain { to, .. } => Some(to.provider.as_str()),
        Next::Wait { .. } => None,
    };
    let mut switched_from_missing = false;
    if retry && target_provider.is_some_and(|p| !cli_present(ag, p)) {
        // The CLI is still not installed on this machine: do not spam another failed start every 15 minutes.
        // If another installed target in the order can run now, switch to it; otherwise stay quiet until the CLI is installed or another target frees up.
        if let Some((to, account)) = w.chain_on().then(|| w.best_where(false, |p| cli_present(ag, p))).flatten() {
            let say = if !cli_present(ag, &w.provider) {
                switched_from_missing = true;
                format!("Switched to {}: {} is not installed on this machine", w.target_name(&to, &account), fb::provider_name(&w.provider))
            } else {
                let (cur_id, cur_epoch) = w.binding();
                let from = fb::Target { provider: w.provider.clone(), model: w.model.clone() };
                let (reset, auth) = if w.managed() { hold_of(&w, &cur_id, cur_epoch) } else { (provider_hold(&w, &from), false) };
                let here = fb::provider_name(&w.provider);
                let from_name = if w.managed() { format!("{here} ({})", w.name(&cur_id)) } else { here };
                switched_line(&w.target_name(&to, &account), &from_name, reset, auth, &w.zone(), w.now)
            };
            step = Next::Chain { to, account, say };
        } else {
            return;
        }
    }
    // Derive the resume wording from the final target's hold so a real limit reset after a quiet missing-CLI wait is never mislabeled as a failed start.
    let (cur_id, cur_epoch) = w.binding();
    let is_retry = if switched_from_missing {
        true
    } else {
        match &step {
            Next::Stay => hold_is_start(&w, &w.provider, &w.model, w.managed().then_some((cur_id.as_str(), cur_epoch))).unwrap_or(retry),
            Next::Account { id, epoch, .. } => hold_is_start(&w, &w.provider, &w.model, Some((id.as_str(), *epoch))).unwrap_or(retry),
            Next::Chain { to, account, .. } => hold_is_start(&w, &to.provider, &to.model, account.as_ref().map(|(i, e)| (i.as_str(), *e))).unwrap_or(retry),
            Next::Wait { .. } => retry,
        }
    };
    if is_retry != retry {
        for e in &mut ev {
            if e["$"] == "ActivityLogged" && e["kind"] == "provider-resume" { e["summary"] = json!(resume_summary(is_retry)); }
        }
    }
    match apply(&hub, &w, begun, step).await {
        Ok(true) => {
            let head = if is_retry { RETRY_TEXT } else if early { EARLY_TEXT } else { RESUME_TEXT };
            let orig = original(&hub, th).await;
            let text = if orig.trim().is_empty() || orig.starts_with("[Backplane]") { head.to_string() } else { format!("{head}\n\nOriginal request (context, not a new task):\n{orig}") };
            let _ = ag.deliver(th, msg, &text, None, ev).await;
        }
        Ok(false) => {}
        Err(e) => eprintln!("driver: {th}: the resume could not switch: {e}"),
    }
}
pub const SIGNIN_TEXT: &str = "[Backplane] This account was signed in again after its sign-in expired, so the turn starts again. Continue the interrupted work from its current state. Check completed tool results and any work still running before repeating an action.";
/// SignIn.restart: which waiting threads a sign-in ends. A record names the account whose expired sign-in stopped the thread (`wait_all`); the thread is still as it was left
/// (alive, not held, dormant or ephemeral, its turn Interrupted with nothing queued, the record's target still its own).
pub fn signin_ready(f: &ResumeFacts, rec: &Value, profile: &str) -> bool {
    !profile.is_empty() && rec["signin"].as_str() == Some(profile) && f.exists && f.live && !(f.held || f.dormant || f.ephemeral) && f.interrupted && f.pending == 0 && rec["target"].as_str().unwrap_or("") == f.target
}
/// An account whose sign-in had expired is connected again (accounts_hub `found`): only threads waiting for this proven login go on, with the
/// conversation handed over (a new sign-in is a new store: the old native session is not there). A person's pin on the account moves to the new epoch with it.
pub(crate) async fn signed_in(ag: &Arc<Agents>, profile: &str, now_s: u64) -> usize {
    let hub = ag.hub.clone();
    let (inv, resumes): (String, Vec<(String, String)>) = match crate::statehost::with_state_of(&hub, |st| {
        let inv = st.settings.get("accounts.inventory").cloned().unwrap_or_default();
        if !st.pebble.has_any_provider_resume() {
            return (inv, Vec::new());
        }
        let mut v = Vec::new();
        for tid in st.pebble.provider_resume_threads() {
            let k = format!("provider.resume.{tid}");
            if let Some(raw) = st.settings.get(&k) {
                if !raw.is_empty() {
                    v.push((k, raw.clone()));
                }
            }
        }
        (inv, v)
    }) {
        Some(pair) => pair,
        None => {
            let mut batch = hub.settings_batch(&["provider.resume."], &["accounts.inventory"]).await;
            let inv = batch.remove("accounts.inventory").unwrap_or_default();
            (inv, batch.into_iter().collect())
        }
    };
    let p = accounts::profile(&inv, profile);
    let (epoch, provider) = (p["epoch"].as_u64().unwrap_or(0), p["provider"].as_str().unwrap_or("").to_string());
    if p["state"] != "connected" { return 0 }
    let mut n = 0;
    for (k, raw) in resumes {
        let Some(th) = k.strip_prefix("provider.resume.") else { continue };
        let th = th.to_string();
        if raw.is_empty() { continue }
        let rec: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        if rec["signin"].as_str() != Some(profile) { continue }
        if ag.rests(&th).await || !signin_ready(&resume_facts(&hub, &th).await, &rec, profile) { continue }
        // Older waits have no epoch. Only the binding of this very profile
        // can supply it. A later choice of another profile takes precedence.
        let bound: Value = serde_json::from_str(&hub.setting(&accounts::binding_key(&th, &provider)).await.unwrap_or_default()).unwrap_or_default();
        let saved = rec.get("signinEpoch").unwrap_or(&bound["epoch"]);
        if bound["id"] != profile || bound["epoch"] != *saved || !accounts::matches_epoch(&p, saved) {
            if rec["refusedEpoch"] != epoch {
                let mut wait = rec.clone();
                wait["refusedEpoch"] = json!(epoch);
                wait["reason"] = json!(super::accounts_io::IDENTITY_CHANGED);
                let _ = hub.commit_many(&[set(&k, &wait.to_string(), now_s),
                    act_row(&th, "warn", "account", super::accounts_io::IDENTITY_CHANGED, now_s)]).await;
            }
            continue
        }
        let chosen = hub.setting(&accounts::chosen_key(&th, &provider)).await.unwrap_or_default();
        let c: Value = serde_json::from_str(&chosen).unwrap_or(Value::Null);
        if c["by"] == "person" && c["id"] == profile { let _ = hub.commit_many(&[set(&accounts::chosen_key(&th, &provider), &accounts::chosen_show(profile, epoch, "person", c["who"].as_str().unwrap_or(""), now_s), now_s)]).await; }
        let name = accounts::label(profile, &p);
        if let Err(e) = ask(&hub, "accounts.choose", json!({"thread":th,"profile":profile,"epoch":epoch,"by":"failover","say":format!("Back on {name}: signed in again")})).await { eprintln!("driver: {th}: could not go back to its account after the sign-in: {e}"); continue }
        let seq = hub.revision().await;
        let ev = vec![set(&k, "", now_s), set(&tried_key(&th), "", now_s), json!({"$":"ActivityLogged","thread":th,"act":crate::agents::lines::hub_id("signin", now_s, seq),"tone":"info","kind":"provider-resume","summary":format!("{name} is signed in again; continuing from the last step"),"at":now_s})];
        let orig = original(&hub, &th).await;
        let text = if orig.trim().is_empty() || orig.starts_with("[Backplane]") { SIGNIN_TEXT.to_string() } else { format!("{SIGNIN_TEXT}\n\nOriginal request (context, not a new task):\n{orig}") };
        if ag.deliver(&th, &crate::agents::lines::hub_id("signin", now_s, seq), &text, None, ev).await.is_ok() { n += 1 }
    }
    n
}
/// The accounts' health, kept as their holds (`account.limit.*`, settings: they outlive a restart): a hold a newer fact has ended goes (fallback.rs `clearable`), and the
/// account whose hold ended at its reset is checked at once (its sign-in and usage); a reading that shows a full window that resets later is a hold too (`health_holds`), so
/// no thread, launch or routine starts on it before then.
pub(crate) async fn sweep_holds(hub: &Arc<Hub>, now_s: u64) {
    let batch = hub.settings_batch(&["account.limit."], &["accounts.inventory", "allowance.claude", "allowance.codex"]).await;
    let mut held = HashMap::new();
    for (k, v) in &batch {
        if k.starts_with("account.limit.") && !v.is_empty() {
            held.insert(k.clone(), v.clone());
        }
    }
    let inv: Value = serde_json::from_str(batch.get("accounts.inventory").map(String::as_str).unwrap_or("")).unwrap_or(Value::Null);
    let get = |k: &str| held.get(k).cloned().unwrap_or_default(); let names: Vec<String> = held.keys().cloned().collect();
    // the CLI's own login too: its reading is the default allowance (on Nov 7 its weekly-limit hold, with no reset, outlived the limit by a day)
    let default_claude = fb::default_profile("claude", batch.get("allowance.claude").map(String::as_str).unwrap_or(""));
    let default_codex = fb::default_profile("codex", batch.get("allowance.codex").map(String::as_str).unwrap_or(""));
    let profiles: Vec<&Value> = inv["profiles"].as_array().into_iter().flatten().chain([&default_claude, &default_codex]).collect();
    let mut ev: Vec<Value> = vec![]; let mut check: Vec<String> = vec![];
    for p in &profiles {
        let gone = fb::clearable(p, &names, &get, now_s);
        let id = p["id"].as_str().unwrap_or("");
        // its hold reached its end within the last minute (the ticker beats every 30 s): the account is asked now whether it is usable again, its sign-in and usage
        // (never for a failed-start hold: nothing about the account's usage or sign-in reset, and probing a missing CLI would mark the profile unavailable)
        let k = fb::hold_key(p["provider"].as_str().unwrap_or(""), id, p["epoch"].as_u64().unwrap_or(0));
        let ended = serde_json::from_str::<Value>(&get(&k)).map_or(false, |o| { let e = fb::hold_end(&o); o["start"] != true && e > 0 && e <= now_s && now_s - e <= 60 });
        if !id.is_empty() && ended { check.push(id.to_string()) }
        ev.extend(gone.iter().map(|k| set(k, "", now_s)));
    }
    ev.extend(health_holds(&profiles, &get, now_s));
    if !ev.is_empty() { let _ = hub.commit_many(&ev).await; }
    if check.is_empty() || crate::copy::on() { return }
    if let Some(m) = crate::settings::accounts_hub::live(&hub.cfg.home) { tokio::spawn(async move { for id in check { let _ = m.request(&json!({"op":"status","profile":id})).await; } }); }
}
/// A connected login whose reading shows a window full until a later reset, with no hold on it: the hold that says so (reason, since, until), as a limit a turn met would write.
pub fn health_holds(profiles: &[&Value], get: &dyn Fn(&str) -> String, now: u64) -> Vec<Value> {
    profiles.iter().filter(|p| p["state"] == "connected").filter_map(|p| {
        let (id, epoch, provider) = (p["id"].as_str().unwrap_or(""), p["epoch"].as_u64().unwrap_or(0), p["provider"].as_str().unwrap_or(""));
        if provider.is_empty() || fb::hold_current(get, provider, id, epoch, "", now) { return None }
        let (scope, reset) = fb::exhausted(p, now, "")?;
        let lim = fb::Limit { scope: provider.to_string(), reason: format!("Usage window {scope} is full"), reset, auth: false, start: false };
        Some(set(&fb::hold_key(provider, id, epoch), &lim.json(now), now))
    }).collect()
}
/// Per-thread seq-keyed cache of hydrated preference, binding, and resume state for `returns()`.
/// Pruned to active `live_pref_keys` on every preference scan so memory stays strictly bounded.
#[derive(Clone, Debug, Default)]
struct ThreadPrefCache {
    pref: Option<(u32, String)>,
    bind: Option<(String, u32, String)>,
    resume: Option<(u32, bool)>,
}

/// Snapshot of the last clean full preference scan (when no thread switched and none was ready).
#[derive(Clone, Debug, PartialEq, Eq)]
struct CleanReturnsMemo {
    fingerprint: (u64, u64),
    model_lines: Option<u32>,
    eval_now_s: u64,
    next_hold_expiry_s: Option<u64>,
}

/// Per-hub memoized state for `returns()`'s `account.failover.preference.*` scan.
///
/// 1. Caches the canonical `accounts.inventory` readiness fingerprint keyed by `inv_seq`, so
///    frequent usage/timestamp polling writes to `accounts.inventory` do not invalidate the memo.
/// 2. Memoizes the last clean preference scan input fingerprint + earliest future hold expiry so
///    steady-state 30s ticks skip the preference scan completely (0 `store.get_many` reads).
/// 3. Maintains a per-thread seq-keyed cache of `(pref, bind, resume)` so when a scan does run
///    (e.g. a thread toggles running/idle, a hold changes, or a profile connects), only the delta
///    of keys whose `seq` changed is hydrated via `hub.settings_batch` (never overflowing
///    `SettingCache` with thousands of unchanged historical preferences).
#[derive(Clone, Debug, Default)]
pub(crate) struct ReturnsMemo {
    inv: Option<(u32, (u64, u64))>,
    clean: Option<CleanReturnsMemo>,
    threads: HashMap<String, ThreadPrefCache>,
}

impl ReturnsMemo {
    fn clean_matches(&self, fp: (u64, u64), now_s: u64) -> bool {
        self.clean.as_ref().is_some_and(|c| {
            c.fingerprint == fp
                && now_s >= c.eval_now_s
                && c.next_hold_expiry_s.map_or(true, |next| now_s < next)
        })
    }

    fn clean_matches_lines(&self, model_lines: u32, now_s: u64) -> bool {
        self.clean.as_ref().is_some_and(|c| {
            c.model_lines == Some(model_lines)
                && now_s >= c.eval_now_s
                && c.next_hold_expiry_s.map_or(true, |next| now_s < next)
        })
    }
}

/// Canonical 128-bit fingerprint of ONLY the `accounts.inventory` fields that `fb::preference_ready`
/// (and `fb::profile_model`) inspect: connected profiles' `(id, epoch, provider, catalog_restricted,
/// sorted catalog model ids)`. Volatile usage percentages, allowance windows, checkedAt timestamps,
/// labels, and revisions are ignored so account polling never invalidates `ReturnsMemo`.
fn inventory_readiness_fingerprint(inv_raw: &str) -> (u64, u64) {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let mut profiles: Vec<(String, u64, String, bool, Vec<String>)> = serde_json::from_str::<Value>(inv_raw)
        .ok()
        .and_then(|v| v["profiles"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| {
            if p["state"].as_str() != Some("connected") { return None }
            let id = p["id"].as_str().filter(|s| !s.is_empty())?.to_string();
            let epoch = p["epoch"].as_u64()?;
            let provider = p["provider"].as_str()?.to_string();
            let (catalog_restricted, mut catalog_ids) = match p["catalog"].as_array() {
                Some(arr) if !arr.is_empty() => {
                    let mut ids: Vec<String> = arr.iter()
                        .filter_map(|x| x["id"].as_str().map(str::to_string))
                        .collect();
                    ids.sort_unstable();
                    ids.dedup();
                    (true, ids)
                }
                _ => (false, Vec::new()),
            };
            catalog_ids.shrink_to_fit();
            Some((id, epoch, provider, catalog_restricted, catalog_ids))
        })
        .collect();
    profiles.sort_unstable();
    profiles.dedup();

    let mut h1 = DefaultHasher::new();
    let mut h2: u64 = 0xcbf29ce484222325;
    let mix = |h2: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h2 ^= b as u64;
            *h2 = h2.wrapping_mul(0x100000001b3);
        }
        *h2 ^= 0xff;
        *h2 = h2.wrapping_mul(0x100000001b3);
    };

    profiles.len().hash(&mut h1);
    mix(&mut h2, &(profiles.len() as u64).to_le_bytes());
    for (id, epoch, provider, restricted, catalog_ids) in &profiles {
        id.hash(&mut h1);
        epoch.hash(&mut h1);
        provider.hash(&mut h1);
        restricted.hash(&mut h1);
        catalog_ids.len().hash(&mut h1);
        mix(&mut h2, id.as_bytes());
        mix(&mut h2, &epoch.to_le_bytes());
        mix(&mut h2, provider.as_bytes());
        mix(&mut h2, &[u8::from(*restricted)]);
        mix(&mut h2, &(catalog_ids.len() as u64).to_le_bytes());
        for mid in catalog_ids {
            mid.hash(&mut h1);
            mix(&mut h2, mid.as_bytes());
        }
    }
    (h1.finish(), h2)
}

/// Inspect all `account.limit.*` holds in `globals` at `now_s`:
/// returns `(has_expired, next_hold_expiry_s)` where `has_expired` is true iff any hold has
/// `0 < hold_end <= now_s`, and `next_hold_expiry_s` is the earliest `hold_end > now_s` (if any).
fn account_hold_window(globals: &HashMap<String, String>, now_s: u64) -> (bool, Option<u64>) {
    let mut has_expired = false;
    let mut next_expiry: Option<u64> = None;
    for (k, v) in globals {
        if !k.starts_with("account.limit.") || v.is_empty() { continue }
        let Ok(o) = serde_json::from_str::<Value>(v) else { continue };
        if o["scope"].as_str().unwrap_or("").is_empty() { continue }
        let e = fb::hold_end(&o);
        if e == 0 { continue }
        if now_s >= e {
            has_expired = true;
        } else {
            next_expiry = Some(next_expiry.map_or(e, |cur| cur.min(e)));
        }
    }
    (has_expired, next_expiry)
}

/// Deterministic 128-bit fingerprint (two independent hashes) of all inputs that can
/// affect the `account.failover.preference.*` scan in `returns()`.
fn returns_pref_fingerprint(
    inv_fp: (u64, u64),
    limit_seqs: &[(&str, u32)],
    live_pref_keys: &[(String, String, String, String, u32)],
    extra_seqs: &std::collections::BTreeMap<String, u32>,
) -> (u64, u64) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h1 = DefaultHasher::new();
    let mut h2: u64 = 0xcbf29ce484222325; // FNV-1a 64-bit offset basis
    let mix = |h2: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h2 ^= b as u64;
            *h2 = h2.wrapping_mul(0x100000001b3);
        }
        *h2 ^= 0xff;
        *h2 = h2.wrapping_mul(0x100000001b3);
    };
    let mix_u32 = |h2: &mut u64, v: u32| mix(h2, &v.to_le_bytes());

    inv_fp.hash(&mut h1);
    mix(&mut h2, &inv_fp.0.to_le_bytes());
    mix(&mut h2, &inv_fp.1.to_le_bytes());

    limit_seqs.len().hash(&mut h1);
    mix(&mut h2, &(limit_seqs.len() as u64).to_le_bytes());
    for &(k, seq) in limit_seqs {
        k.hash(&mut h1);
        seq.hash(&mut h1);
        mix(&mut h2, k.as_bytes());
        mix_u32(&mut h2, seq);
    }

    live_pref_keys.len().hash(&mut h1);
    mix(&mut h2, &(live_pref_keys.len() as u64).to_le_bytes());
    for (k, th, provider, model, pref_seq) in live_pref_keys {
        let resume_seq = extra_seqs.get(&format!("provider.resume.{th}")).copied().unwrap_or(0);
        let bind_seq = extra_seqs.get(&accounts::binding_key(th, provider)).copied().unwrap_or(0);
        k.hash(&mut h1);
        pref_seq.hash(&mut h1);
        provider.hash(&mut h1);
        model.hash(&mut h1);
        resume_seq.hash(&mut h1);
        bind_seq.hash(&mut h1);
        mix(&mut h2, k.as_bytes());
        mix_u32(&mut h2, *pref_seq);
        mix(&mut h2, provider.as_bytes());
        mix(&mut h2, model.as_bytes());
        mix_u32(&mut h2, resume_seq);
        mix_u32(&mut h2, bind_seq);
    }

    (h1.finish(), h2)
}

/// The account a thread left has reset: the thread goes back to it, between turns. A thread the order moved to another provider (`fallback.intent`) goes back up the order
/// first: to the highest provider above the one it is on that has an account free again, and stays marked until it is back where it started.
pub(crate) async fn returns(hub: &Arc<Hub>, ag: Option<&Agents>, now_s: u64) {
    // O(1) short-circuit: when `Model::lines` has not advanced since the last clean scan
    // (with zero intents) and no active hold has crossed its reset time, nothing in `Model`
    // can have changed — skip `settings_snapshot`, disk `resolve_seqs`, and all chunked
    // `model.read()` loops completely.
    let (model_lines, snap) = {
        let m = hub.model().await;
        let lines = m.lines;
        let unchanged = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|memo| memo.clean_matches_lines(lines, now_s));
        if unchanged {
            return;
        }
        (lines, m.settings_snapshot(
            &["fallback.intent.", "account.failover.preference.", "account.limit."],
            &["accounts.inventory"],
        ))
    };
    let seqs = snap.resolve_seqs();
    let has_candidates = seqs.iter().any(|(k, &s)| {
        s > 0 && (k.starts_with("fallback.intent.") || k.starts_with("account.failover.preference."))
    });
    if !has_candidates { return }

    // Pre-partition candidate keys off-lock so zero `strip_prefix` or `String` clones run under `model.read()`.
    let mut intent_cands: Vec<(&str, &str)> = Vec::new();
    let mut pref_cands: Vec<(&str, &str, u32)> = Vec::new();
    for (k, &seq) in &seqs {
        if seq == 0 { continue }
        if let Some(th) = k.strip_prefix("fallback.intent.") {
            intent_cands.push((k.as_str(), th));
        } else if let Some(th) = k.strip_prefix("account.failover.preference.") {
            pref_cands.push((k.as_str(), th, seq));
        }
    }

    // Intern `(provider, model)` strings across candidates with zero per-thread `String` clones
    // under `model.read()`, and use small chunks (128) so no single `model.read()` hold stalls writers.
    const MODEL_CHUNK: usize = 128;
    let mut clear_dead_keys: Vec<&str> = Vec::new();
    let mut intern_str: Vec<String> = Vec::new();
    let mut intern_map: crate::state::FastMap<String, u32> = Default::default();
    let mut live_intent_idx: Vec<(usize, u32, u32)> = Vec::new();
    let mut live_pref_idx: Vec<(usize, u32, u32)> = Vec::new();

    if !intent_cands.is_empty() {
        for chunk_start in (0..intent_cands.len()).step_by(MODEL_CHUNK) {
            let chunk_end = (chunk_start + MODEL_CHUNK).min(intent_cands.len());
            {
                let m = hub.model().await;
                for i in chunk_start..chunk_end {
                    let (k, th) = intent_cands[i];
                    match m.threads.get(th).filter(|t| !t.deleted && !t.archived) {
                        Some(t) if t.turn != "running" => {
                            let pi = match intern_map.get(t.provider.as_str()) {
                                Some(&idx) => idx,
                                None => {
                                    let idx = intern_str.len() as u32;
                                    intern_str.push(t.provider.clone());
                                    intern_map.insert(t.provider.clone(), idx);
                                    idx
                                }
                            };
                            let mi = match intern_map.get(t.model.as_str()) {
                                Some(&idx) => idx,
                                None => {
                                    let idx = intern_str.len() as u32;
                                    intern_str.push(t.model.clone());
                                    intern_map.insert(t.model.clone(), idx);
                                    idx
                                }
                            };
                            live_intent_idx.push((i, pi, mi));
                        }
                        Some(_) => {}
                        None => clear_dead_keys.push(k),
                    }
                }
            }
            if chunk_end < intent_cands.len() {
                tokio::task::yield_now().await;
            }
        }
    }
    if !pref_cands.is_empty() {
        for chunk_start in (0..pref_cands.len()).step_by(MODEL_CHUNK) {
            let chunk_end = (chunk_start + MODEL_CHUNK).min(pref_cands.len());
            {
                let m = hub.model().await;
                for i in chunk_start..chunk_end {
                    let (k, th, _) = pref_cands[i];
                    match m.threads.get(th).filter(|t| !t.deleted && !t.archived) {
                        Some(t) if t.turn != "running" => {
                            let pi = match intern_map.get(t.provider.as_str()) {
                                Some(&idx) => idx,
                                None => {
                                    let idx = intern_str.len() as u32;
                                    intern_str.push(t.provider.clone());
                                    intern_map.insert(t.provider.clone(), idx);
                                    idx
                                }
                            };
                            let mi = match intern_map.get(t.model.as_str()) {
                                Some(&idx) => idx,
                                None => {
                                    let idx = intern_str.len() as u32;
                                    intern_str.push(t.model.clone());
                                    intern_map.insert(t.model.clone(), idx);
                                    idx
                                }
                            };
                            live_pref_idx.push((i, pi, mi));
                        }
                        Some(_) => {}
                        None => clear_dead_keys.push(k),
                    }
                }
            }
            if chunk_end < pref_cands.len() {
                tokio::task::yield_now().await;
            }
        }
    }

    let live_intent_keys: Vec<(String, String, String, String)> = live_intent_idx
        .into_iter()
        .map(|(i, pi, mi)| {
            let (k, th) = intent_cands[i];
            (k.to_string(), th.to_string(), intern_str[pi as usize].clone(), intern_str[mi as usize].clone())
        })
        .collect();
    let mut live_pref_keys: Vec<(String, String, String, String, u32)> = live_pref_idx
        .into_iter()
        .map(|(i, pi, mi)| {
            let (k, th, seq) = pref_cands[i];
            (k.to_string(), th.to_string(), intern_str[pi as usize].clone(), intern_str[mi as usize].clone(), seq)
        })
        .collect();

    let cleared_dead = !clear_dead_keys.is_empty();
    if cleared_dead {
        let clear_dead: Vec<Value> = clear_dead_keys.into_iter().map(|k| set(k, "", now_s)).collect();
        let _ = hub.commit_many(&clear_dead).await;
    }
    if live_intent_keys.is_empty() && live_pref_keys.is_empty() { return }
    let clean_lines = (!cleared_dead && live_intent_keys.is_empty()).then_some(model_lines);

    // Probe RAM setting deltas for `live_pref_keys` in bounded `model.read()` chunks with zero
    // heap String allocations under the lock, then materialize and resolve disk misses off-lock.
    let extra_seqs: std::collections::BTreeMap<String, u32> = if !live_pref_keys.is_empty() {
        let mut ram_hits: Vec<(usize, bool, u32)> = Vec::new();
        let mut disk_opt: Option<Arc<crate::model::DiskModel>> = None;
        let mut disk_miss_idx: Vec<(usize, bool)> = Vec::new();
        let mut kbuf = String::with_capacity(64);
        for chunk_start in (0..live_pref_keys.len()).step_by(MODEL_CHUNK) {
            let chunk_end = (chunk_start + MODEL_CHUNK).min(live_pref_keys.len());
            {
                let m = hub.model().await;
                for i in chunk_start..chunk_end {
                    let (_, ref th, ref provider, _, _) = live_pref_keys[i];
                    kbuf.clear();
                    kbuf.push_str("provider.resume.");
                    kbuf.push_str(th);
                    match m.setting_seq_or_disk(kbuf.as_str()) {
                        Ok(Some(s)) => ram_hits.push((i, false, s)),
                        Ok(None) => {}
                        Err(d) => {
                            if disk_opt.is_none() { disk_opt = Some(d); }
                            disk_miss_idx.push((i, false));
                        }
                    }
                    kbuf.clear();
                    kbuf.push_str("account.thread.");
                    kbuf.push_str(th);
                    kbuf.push('.');
                    kbuf.push_str(provider);
                    match m.setting_seq_or_disk(kbuf.as_str()) {
                        Ok(Some(s)) => ram_hits.push((i, true, s)),
                        Ok(None) => {}
                        Err(d) => {
                            if disk_opt.is_none() { disk_opt = Some(d); }
                            disk_miss_idx.push((i, true));
                        }
                    }
                }
            }
            if chunk_end < live_pref_keys.len() {
                tokio::task::yield_now().await;
            }
        }
        let mut out = std::collections::BTreeMap::new();
        for (i, is_bind, s) in ram_hits {
            let (_, ref th, ref provider, _, _) = live_pref_keys[i];
            let k = if is_bind { accounts::binding_key(th, provider) } else { format!("provider.resume.{th}") };
            out.insert(k, s);
        }
        if !disk_miss_idx.is_empty() {
            if let Some(d) = disk_opt.as_deref() {
                let disk_misses: Vec<String> = disk_miss_idx
                    .into_iter()
                    .map(|(i, is_bind)| {
                        let (_, ref th, ref provider, _, _) = live_pref_keys[i];
                        if is_bind { accounts::binding_key(th, provider) } else { format!("provider.resume.{th}") }
                    })
                    .collect();
                d.setting_seqs(&disk_misses, &mut out);
            }
        }
        out
    } else {
        std::collections::BTreeMap::new()
    };
    let pref_fingerprint = if !live_pref_keys.is_empty() {
        live_pref_keys.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut limit_seqs: Vec<(&str, u32)> = seqs.iter()
            .filter_map(|(k, &s)| (s > 0 && k.starts_with("account.limit.")).then_some((k.as_str(), s)))
            .collect();
        limit_seqs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let inv_seq = seqs.get("accounts.inventory").copied().unwrap_or(0);
        let cached_inv_fp = {
            let g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
            g.as_ref().and_then(|m| m.inv.filter(|&(s, _)| s == inv_seq).map(|(_, fp)| fp))
        };
        let inv_fp = match cached_inv_fp {
            Some(fp) => fp,
            None => {
                let inv_raw = if inv_seq == 0 {
                    String::new()
                } else {
                    hub.setting_lean("accounts.inventory").await.unwrap_or_default()
                };
                let fp = inventory_readiness_fingerprint(&inv_raw);
                let mut g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
                g.get_or_insert_with(ReturnsMemo::default).inv = Some((inv_seq, fp));
                fp
            }
        };
        Some(returns_pref_fingerprint(inv_fp, &limit_seqs, &live_pref_keys, &extra_seqs))
    } else {
        None
    };

    // Fast path: when there are no fallback intents and nothing in the preference scan inputs
    // has changed since the last clean evaluation (and no active hold has crossed its reset time),
    // skip `global_world_settings` and preference hydration completely (0 `store.get_many` reads).
    if live_intent_keys.is_empty() {
        if let Some(fp) = pref_fingerprint {
            let mut g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(memo) = g.as_mut().filter(|m| m.clean_matches(fp, now_s)) {
                // An unrelated append needs one check. Keep the original hold deadline.
                if let Some(clean) = &mut memo.clean { clean.model_lines = clean_lines; }
                return;
            }
        }
    }

    // Load shared global world settings once (small set: ~20 keys, cached in `PolicyState` / `SettingCache`).
    // If there are no fallback intents and no expired account hold, no preference can be ready,
    // so skip preference evaluation completely.
    let (mut globals, caps) = global_world_settings(hub).await;
    let (mut has_expired, mut next_hold_expiry_s) = account_hold_window(&globals, now_s);
    if live_intent_keys.is_empty() && !has_expired {
        if let Some(fp) = pref_fingerprint {
            let mut g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
            g.get_or_insert_with(ReturnsMemo::default).clean = Some(CleanReturnsMemo {
                fingerprint: fp,
                model_lines: clean_lines,
                eval_now_s: now_s,
                next_hold_expiry_s,
            });
        }
        return;
    }

    let mut dirty = false;
    let mut switched: std::collections::HashSet<String> = std::collections::HashSet::new();

    if !live_intent_keys.is_empty() {
        let intent_and_resume: Vec<String> = live_intent_keys.iter().map(|(k, _, _, _)| k.clone())
            .chain(live_intent_keys.iter().map(|(_, th, _, _)| format!("provider.resume.{th}")))
            .collect();
        let refs: Vec<&str> = intent_and_resume.iter().map(String::as_str).collect();
        let vals = hub.settings_batch(&[], &refs).await;
        for (k, th, provider, model) in live_intent_keys {
            if vals.get(&format!("provider.resume.{th}")).is_some_and(|v| !v.is_empty()) { continue }
            let Some(intent) = vals.get(&k).filter(|v| !v.is_empty()).cloned() else { continue };
            if dirty { let g = global_world_settings(hub).await; globals = g.0; dirty = false; }
            let mut w = world_with_globals(hub, &th, provider, model, &globals, &caps).await;
            w.now = now_s;
            w.settings.remove(&tried_key(&th)); // between turns: what the last request left is no bar to the way back up
            if !w.chain_on() { continue }
            let Some((to, account)) = w.best_where(true, |p| ag.map_or(true, |a| cli_present(a, p))) else { continue };
            // back on the provider the thread asked for: on the very model it asked for, not the order's entry for that provider
            let asked = fb::Target::parse(&intent); let model = if asked.provider == to.provider { asked.model.clone() } else { to.model.clone() };
            let was_start = hold_is_start(&w, &to.provider, &model, account.as_ref().map(|(i, e)| (i.as_str(), *e))).unwrap_or(false);
            let target_lbl = w.target_name(&fb::Target { provider: to.provider.clone(), model: model.clone() }, &account);
            let say = if back_unsaid(ag, &th).await { String::new() } else if was_start { format!("Back on {target_lbl}: trying it again") } else { format!("Back on {target_lbl}: it has reset") };
            if let Err(e) = ask(hub, "fallback.switch", json!({"thread":th,"provider":to.provider,"model":model,"say":say})).await { eprintln!("driver: {th}: could not go back up the order: {e}"); continue }
            dirty = true;
            switched.insert(th.clone());
            if let Some((id, epoch)) = account { if let Err(e) = ask(hub, "accounts.choose", json!({"thread":th,"profile":id,"epoch":epoch,"by":"return"})).await { eprintln!("driver: {th}: could not choose the account it went back to: {e}") } }
            // back where it started: nothing to return to any more (the switch cleared the mark); somewhere in between: still marked, it goes on up as more resets come
            if fb::Target::parse(&intent).provider != to.provider { let _ = hub.commit_many(&[set(&k, &intent, now_s)]).await; }
        }
    }

    if live_pref_keys.is_empty() { return }
    // Decoupled preference memo check: even when `live_intent_keys` was non-empty, if nothing
    // switched above and the preference inputs + hold window still match `ReturnsMemo`, skip
    // the preference scan completely.
    if switched.is_empty() && !dirty {
        if let Some(fp) = pref_fingerprint {
            let skip = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|memo| memo.clean_matches(fp, now_s));
            if skip { return }
        }
    }
    if dirty {
        let g = global_world_settings(hub).await;
        globals = g.0;
        dirty = false;
        let w = account_hold_window(&globals, now_s);
        has_expired = w.0;
        next_hold_expiry_s = w.1;
    }
    if !has_expired {
        if switched.is_empty() {
            if let Some(fp) = pref_fingerprint {
                let mut g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
                g.get_or_insert_with(ReturnsMemo::default).clean = Some(CleanReturnsMemo {
                    fingerprint: fp,
                    model_lines: clean_lines,
                    eval_now_s: now_s,
                    next_hold_expiry_s,
                });
            }
        }
        return;
    }

    // Per-thread seq-keyed delta hydration: only fetch keys whose `seq` changed (or are not yet
    // cached in `ReturnsMemo.threads`), instead of re-hydrating all 2,500+ historical preferences.
    let delta_keys: Vec<String> = {
        let g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
        let threads = g.as_ref().map(|m| &m.threads);
        let mut need: Vec<String> = Vec::new();
        for (k, th, provider, _, pref_seq) in &live_pref_keys {
            let cached = threads.and_then(|t| t.get(th));
            let resume_key = format!("provider.resume.{th}");
            let resume_seq = extra_seqs.get(&resume_key).copied().unwrap_or(0);
            if resume_seq > 0 && cached.and_then(|c| c.resume).map_or(true, |(s, _)| s != resume_seq) {
                need.push(resume_key);
            }
            if *pref_seq > 0 && cached.and_then(|c| c.pref.as_ref()).map_or(true, |(s, _)| *s != *pref_seq) {
                need.push(k.clone());
            }
            let bind_key = accounts::binding_key(th, provider);
            let bind_seq = extra_seqs.get(&bind_key).copied().unwrap_or(0);
            if bind_seq > 0 && cached.and_then(|c| c.bind.as_ref()).map_or(true, |(p, s, _)| p != provider || *s != bind_seq) {
                need.push(bind_key);
            }
        }
        need
    };
    let fetched = if delta_keys.is_empty() {
        std::collections::BTreeMap::new()
    } else {
        let refs: Vec<&str> = delta_keys.iter().map(String::as_str).collect();
        hub.settings_batch(&[], &refs).await
    };

    // Update `ReturnsMemo.threads` with any newly fetched deltas, prune to active `live_pref_keys`,
    // and collect `(k, th, raw_pref, provider, model, raw_bind)` for threads without an active resume.
    let live_prefs: Vec<(String, String, String, String, String, String)> = {
        let mut g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
        let memo = g.get_or_insert_with(ReturnsMemo::default);
        let active_threads: std::collections::HashSet<&str> = live_pref_keys.iter().map(|(_, th, _, _, _)| th.as_str()).collect();
        memo.threads.retain(|th, _| active_threads.contains(th.as_str()));

        let mut out = Vec::with_capacity(live_pref_keys.len());
        for (k, th, provider, model, pref_seq) in live_pref_keys {
            let entry = memo.threads.entry(th.clone()).or_default();

            let resume_key = format!("provider.resume.{th}");
            let resume_seq = extra_seqs.get(&resume_key).copied().unwrap_or(0);
            let has_resume = if resume_seq == 0 {
                entry.resume = None;
                false
            } else if let Some((s, has)) = entry.resume.filter(|&(s, _)| s == resume_seq) {
                let _ = s;
                has
            } else {
                let has = fetched.get(&resume_key).is_some_and(|v| !v.is_empty());
                entry.resume = Some((resume_seq, has));
                has
            };

            let raw_pref = if pref_seq == 0 {
                entry.pref = None;
                String::new()
            } else if let Some((_, v)) = entry.pref.as_ref().filter(|(s, _)| *s == pref_seq) {
                v.clone()
            } else {
                let v = fetched.get(&k).cloned().unwrap_or_default();
                entry.pref = Some((pref_seq, v.clone()));
                v
            };

            let bind_key = accounts::binding_key(&th, &provider);
            let bind_seq = extra_seqs.get(&bind_key).copied().unwrap_or(0);
            let raw_bind = if bind_seq == 0 {
                entry.bind = None;
                String::new()
            } else if let Some((_, _, v)) = entry.bind.as_ref().filter(|(p, s, _)| p == &provider && *s == bind_seq) {
                v.clone()
            } else {
                let v = fetched.get(&bind_key).cloned().unwrap_or_default();
                entry.bind = Some((provider.clone(), bind_seq, v.clone()));
                v
            };

            if !has_resume && !raw_pref.is_empty() {
                out.push((k, th, raw_pref, provider, model, raw_bind));
            }
        }
        out
    };

    if live_prefs.is_empty() {
        if switched.is_empty() {
            if let Some(fp) = pref_fingerprint {
                let mut g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
                g.get_or_insert_with(ReturnsMemo::default).clean = Some(CleanReturnsMemo {
                    fingerprint: fp,
                    model_lines: clean_lines,
                    eval_now_s: now_s,
                    next_hold_expiry_s,
                });
            }
        }
        return;
    }

    let mut inv_profiles: Vec<Value> = serde_json::from_str::<Value>(globals.get("accounts.inventory").map(String::as_str).unwrap_or(""))
        .ok()
        .and_then(|v| v["profiles"].as_array().cloned())
        .unwrap_or_default();

    let mut any_ready = false;
    for (k, th, raw, provider, model, cached_bind) in live_prefs {
        if dirty {
            let g = global_world_settings(hub).await; globals = g.0; dirty = false;
            inv_profiles = serde_json::from_str::<Value>(globals.get("accounts.inventory").map(String::as_str).unwrap_or(""))
                .ok()
                .and_then(|v| v["profiles"].as_array().cloned())
                .unwrap_or_default();
        }
        let (raw, provider, model, cur_bind_raw) = if switched.contains(&th) {
            let fresh_raw = hub.setting(&k).await.unwrap_or_default();
            if fresh_raw.is_empty() { continue }
            let Some((p, m)) = ({ let gm = hub.model().await; gm.threads.get(&th).filter(|t| !t.deleted && !t.archived && t.turn != "running").map(|t| (t.provider.clone(), t.model.clone())) }) else { continue };
            let b = hub.setting(&accounts::binding_key(&th, &p)).await.unwrap_or_default();
            (fresh_raw, p, m, b)
        } else {
            (raw, provider, model, cached_bind)
        };
        let bval: Value = serde_json::from_str(&cur_bind_raw).unwrap_or(Value::Null);
        let (cur_id, cur_epoch) = (bval["id"].as_str().unwrap_or("").to_string(), bval["epoch"].as_u64().unwrap_or(0));
        let get = |key: &str| globals.get(key).cloned().unwrap_or_default();
        let Some((id, epoch)) = fb::preference_ready(&raw, &provider, &accounts::binding_show(&cur_id, cur_epoch), &inv_profiles, &get, now_s) else { continue };
        any_ready = true;
        if ag.is_some_and(|a| !cli_present(a, &provider)) { continue }
        let name = accounts::label(&id, &accounts::profile(globals.get("accounts.inventory").map(String::as_str).unwrap_or(""), &id));
        let hold_rec = serde_json::from_str::<Value>(&get(&fb::hold_key(&provider, &id, epoch))).unwrap_or(Value::Null);
        let was_start = hold_rec["start"] == true && fb::hold_end(&hold_rec) == fb::hold_until(&get, &provider, &id, epoch, &model);
        let say = if back_unsaid(ag, &th).await { String::new() } else if was_start { format!("Back on {name}: trying it again") } else { format!("Back on {name}: it has reset") };
        if let Err(e) = ask(hub, "accounts.choose", json!({"thread":th,"profile":id,"epoch":epoch,"by":"return","say":say})).await { eprintln!("driver: {th}: could not go back to its account: {e}"); continue }
        dirty = true;
        // its hold is over (its reset came): the record goes, so nothing that starts a turn reads it as out any more
        let over: Vec<Value> = [fb::hold_key(&provider, &id, epoch), fb::hold_model_key(&provider, &id, epoch, &model)].into_iter()
            .filter(|hk| serde_json::from_str::<Value>(&get(hk)).map_or(false, |o| { let e = fb::hold_end(&o); e > 0 && e <= now_s })).map(|hk| set(&hk, "", now_s)).collect();
        if !over.is_empty() { let _ = hub.commit_many(&over).await; }
    }

    if switched.is_empty() && !any_ready {
        if let Some(fp) = pref_fingerprint {
            let mut g = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner());
            g.get_or_insert_with(ReturnsMemo::default).clean = Some(CleanReturnsMemo {
                fingerprint: fp,
                model_lines: clean_lines,
                eval_now_s: now_s,
                next_hold_expiry_s,
            });
        }
    } else if let Some(memo) = hub.returns_memo.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        memo.clean = None;
    }
}

/// What ProviderResume.ready reads of one thread.
#[derive(Debug, Clone, Default)]
pub struct ResumeFacts { pub exists: bool, pub live: bool, pub held: bool, pub dormant: bool, pub ephemeral: bool, pub interrupted: bool, pub pending: u64, pub target: String }
/// ProviderResume.ready: the thread is alive and not held, dormant or ephemeral, its turn is exactly Interrupted with nothing queued, the record's reset has come, and the
/// record's target is still the thread's current provider/model (a person who changed it is not resumed on the old one).
pub fn resume_ready(f: &ResumeFacts, rec: &Value, now: u64) -> bool {
    let reset = rec["reset"].as_u64().unwrap_or(0);
    rec["refusedEpoch"].is_null() && f.exists && f.live && !(f.held || f.dormant || f.ephemeral) && f.interrupted && reset > 0 && now >= reset && f.pending == 0 && rec["target"].as_str().unwrap_or("") == f.target
}
pub const RESUME_TEXT: &str = "[Backplane] The provider's reported limit reset has arrived. Continue from your last step. Check completed tool results and any work still running before repeating an action.";
/// The same for a wait on a start that failed here (`on_missing`): nothing reset, the start is tried again.
pub const RETRY_TEXT: &str = "[Backplane] The provider could not start on this machine earlier, so this turn is being tried again. Continue from your last step. Check completed tool results and any work still running before repeating an action.";
/// The same for a thread that goes on before the reset it waited for (`early_resumes`).
pub const EARLY_TEXT: &str = "[Backplane] An account that can run this thread is free, so the turn goes on now. Continue from your last step. Check completed tool results and any work still running before repeating an action.";
pub const EARLY_SAY: &str = "An account is free; continuing from the last step";
/// The timeline note logged when a waiting thread resumes.
pub fn resume_summary(retry: bool) -> &'static str {
    if retry { "Trying again: the provider could not start on this machine" } else { "Provider limit reset; continuing from the last step" }
}
/// ProviderResume.one: the record is cleared and the note logged in the same commit as the message that runs the thread again.
/// Ids as Hub.id(prefix, now, Hub.seq): the log's length at that step, so threads resumed in one tick (they usually share a reset) never share a message or act id.
pub fn resume_events(key: &str, th: &str, now: u64, seq: u64, retry: bool) -> Vec<Value> {
    vec![set(key, "", now), json!({"$":"ActivityLogged","thread":th,"act":crate::agents::lines::hub_id("quota", now, seq),"tone":"info","kind":"provider-resume","summary":resume_summary(retry),"at":now})]
}
/// `ephemeral` is by name only: Ephemeral.is also counts a mail run or private run by record (MR.Run.is), which is not ported yet; whoever ports Run.is uses it here.
async fn resume_facts(hub: &Arc<Hub>, th: &str) -> ResumeFacts {
    let held = hub.setting(&format!("thread.config.hold.{th}")).await.as_deref() == Some("on");
    let t = { let m = hub.model().await; match m.threads.get(th) { Some(t) => t.clone(), None => return ResumeFacts::default() } };
    let dormant = hub.setting(&format!("project.dormant.{}", t.project)).await.as_deref() == Some("on");
    ResumeFacts { exists: true, live: !(t.archived || t.deleted), held, dormant, ephemeral: th.starts_with("run") || th.starts_with("mailcoord-"), interrupted: t.turn == "interrupted", pending: t.pending, target: format!("{}/{}", t.provider, t.model) }
}

/// ProviderResume: a thread that waited for a reported reset continues once it has passed. Unknown resets wait for the person.
/// NOT on a copy of a real log (BACKPLANE_COPY=1, and so not in side-by-side either): the records `provider.resume.*` are the real hub's, and delivering one starts a
/// real turn nobody asked for. The tick returns at once and clears nothing.
pub struct ResumeTicker;
/// The ready resumes: `(record key, thread, whether a failed start is tried again rather than a limit reset)`. Reads only.
pub async fn ready_resumes(hub: &Arc<Hub>, now_s: u64) -> Vec<(String, String, bool)> {
    let mut out = vec![];
    for (k, raw) in waits(hub).await {
        if raw.is_empty() { continue }
        let rec: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let reset = rec["reset"].as_u64().unwrap_or(0);
        if reset == 0 || now_s < reset { continue }
        let th = k.trim_start_matches("provider.resume.").to_string();
        if resume_ready(&resume_facts(hub, &th).await, &rec, now_s) { out.push((k, th, rec["retry"] == true)) }
    }
    out
}
/// Threads of a removed project start nothing by themselves: a wait for a reset or a sign-in ends, and the thread, whose last line said when it goes on, says that it does not.
pub(crate) async fn rest_waits(ag: &Arc<Agents>, now_s: u64) {
    for (k, raw) in waits(&ag.hub).await {
        let th = k.trim_start_matches("provider.resume.");
        if raw.is_empty() || !ag.rests(th).await { continue }
        let seq = ag.hub.revision().await;
        let _ = ag.hub.commit_many(&[set(&k, "", now_s), json!({"$":"ActivityLogged","thread":th,"act":crate::agents::lines::hub_id("rest", now_s, seq),"tone":"info","kind":"provider-resume","summary":RESTS_SAY,"at":now_s})]).await;
    }
}
/// A thread at rest goes back to its account all the same, for the person's next message, but without a line: its last word stays that it does not continue (`RESTS_SAY`).
async fn back_unsaid(ag: Option<&Agents>, th: &str) -> bool { match ag { Some(a) => a.rests(th).await, None => false } }
pub const RESTS_SAY: &str = "This thread does not continue by itself: its project was removed from Backplane. Send a message to go on.";
/// Every `provider.resume.<thread>` record: (key, value).
async fn waits(hub: &Arc<Hub>) -> Vec<(String, String)> {
    match crate::statehost::with_state_of(hub, |st| {
        if !st.pebble.has_any_provider_resume() {
            return Vec::new();
        }
        let mut v = Vec::new();
        for tid in st.pebble.provider_resume_threads() {
            let k = format!("provider.resume.{tid}");
            if let Some(raw) = st.settings.get(&k) {
                if !raw.is_empty() {
                    v.push((k, raw.clone()));
                }
            }
        }
        v
    }) {
        Some(v) => v,
        None => hub.settings_with_prefix("provider.resume.").await.into_iter().collect(),
    }
}
/// One tick: `deliver(thread, message id, retry, events)` runs each ready resume (production: `Agents::deliver`). A copy delivers nothing.
pub async fn run_resumes<F, Fut>(copy: bool, hub: &Arc<Hub>, now_s: u64, deliver: F) where F: Fn(String, String, bool, Vec<Value>) -> Fut, Fut: std::future::Future<Output = ()> {
    if copy { return }
    for (k, th, retry) in ready_resumes(hub, now_s).await {
        // the message and the record's clearing are one commit; a failed start leaves the record for the next tick
        // the log's length is read at each thread: the commit before it moved it
        early_over(hub, &th);
        let seq = hub.revision().await;
        deliver(th.clone(), crate::agents::lines::hub_id("resume", now_s, seq), retry, resume_events(&k, &th, now_s, seq, retry)).await;
    }
}
/// A waiting thread may have left the CLI login for a named account. The inventory never lists
/// that original login. Reconsider it only for the same failover, even if its hold was already cleared.
fn resume_next(w: &World, rec: &Value) -> Next {
    let step = next(w);
    if !matches!(step, Next::Wait { .. }) || rec["retry"] == true || !rec["signin"].is_null() || !w.managed() { return step }
    let (id, epoch) = w.binding();
    if id.is_empty() || rec["target"] != format!("{}/{}", w.provider, w.model) { return step }
    let Ok(pref) = serde_json::from_str::<Value>(&w.get(&fb::preference_key(&w.thread))) else { return step };
    if pref["provider"] != w.provider || pref["model"] != w.model || pref["binding"] != accounts::binding_show("", 0)
        || pref["activeProvider"] != w.provider || pref["activeBinding"] != accounts::binding_show(&id, epoch) { return step }
    let default = fb::default_profile(&w.provider, &w.get(&format!("allowance.{}", w.provider)));
    if fb::login_held(&|k| w.get(k), &w.inventory(), &w.provider, "", 0, &w.model, w.now)
        || fb::usage_score(&default, w.now, &w.model) == Some(0) { return step }
    Next::Account { id: String::new(), epoch: 0, say: format!("Back on {}", w.name("")) }
}
/// Whether the thread can run now although the reset it waits for has not come: an account of its provider, its own login or a target of the order is free by what is known
/// now. `next` alone does not say it: its Stay is also what a provider without accounts gets with the order off, and what an account that is signed out gets.
fn free_now(w: &World, rec: &Value) -> bool {
    let get = |k: &str| w.get(k);
    let (id, epoch) = w.binding();
    match resume_next(w, rec) {
        Next::Wait { .. } => false,
        Next::Chain { .. } => true,
        // the account whose sign-in the thread waits for: `signed_in` goes on with it, at its new number
        Next::Account { id, .. } => rec["signin"] != id.as_str(),
        Next::Stay if !w.managed() => { let t = fb::Target { provider: w.provider.clone(), model: w.model.clone() }; !fb::target_held(&get, &t, w.now) && w.reading_out(&t).is_none() }
        Next::Stay if id.is_empty() => fb::exhausted(&fb::default_profile(&w.provider, &w.get(&format!("allowance.{}", w.provider))), w.now, &w.model).is_none(),
        Next::Stay => rec["signin"] != id.as_str() && w.inventory().iter().any(|p| p["id"] == id.as_str() && p["epoch"].as_u64() == Some(epoch) && fb::eligible(&get, w.now, &w.provider, &w.model, p)),
    }
}
/// A waiting thread that went on early: when it last did, and the pause before it may again. The pause is [`fb::UNKNOWN_HOLD_S`] and doubles with each early start of the same
/// wait (one that is asked for again was refused), so an account whose reading says it is free and whose turns are refused all the same is asked ever more seldom.
struct Early { home: std::path::PathBuf, th: String, at: u64, pause: u64 }
impl Early { fn of(&self, hub: &Hub, th: &str) -> bool { self.th == th && self.home == hub.cfg.home } }
static EARLY: std::sync::Mutex<Vec<Early>> = std::sync::Mutex::new(Vec::new());
fn early() -> std::sync::MutexGuard<'static, Vec<Early>> { EARLY.lock().unwrap_or_else(|e| e.into_inner()) }
/// The thread's wait is over (a turn ended well, or the reset it waited for has come): the next one starts with the first pause.
fn early_over(hub: &Hub, th: &str) { early().retain(|e| !e.of(hub, th)) }
/// A thread waits for the earliest reset known when it stopped. An account can be free before that: its limit was reset early, another one was added or signed in again, the
/// person chose one that has allowance left. The thread goes on then, as it would at the reset. Not one that waits for a start that failed here (`retry`): it has its own rule.
pub(crate) async fn early_resumes(ag: &Arc<Agents>, now_s: u64) {
    let hub = &ag.hub;
    for (k, raw) in waits(hub).await {
        let rec: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let reset = rec["reset"].as_u64().unwrap_or(0);
        if !rec.is_object() || rec["retry"] == true || reset > 0 && now_s >= reset { continue }
        let th = k.trim_start_matches("provider.resume.").to_string();
        // (a start that lies ahead is from before the clock was set back)
        if early().iter().any(|e| e.of(hub, &th) && e.at <= now_s + 60 && now_s < e.at + e.pause) { continue }
        let mut due = rec.clone(); due["reset"] = json!(now_s);
        if !resume_ready(&resume_facts(hub, &th).await, &due, now_s) { continue }
        let Some((provider, model)) = ({ let m = hub.model().await; m.threads.get(&th).map(|t| (t.provider.clone(), t.model.clone())) }) else { continue };
        let mut w = world_of(hub, &th, provider, model).await;
        w.now = now_s; w.settings.remove(&tried_key(&th));
        if !free_now(&w, &rec) { continue }
        { let mut all = early(); match all.iter_mut().find(|e| e.of(hub, &th)) {
            Some(e) => { e.at = now_s; e.pause *= 2 }
            None => all.push(Early { home: hub.cfg.home.clone(), th: th.clone(), at: now_s, pause: fb::UNKNOWN_HOLD_S }),
        } }
        let seq = hub.revision().await;
        let mut ev = resume_events(&k, &th, now_s, seq, false); ev[1]["summary"] = json!(EARLY_SAY);
        go_on(ag, &th, &crate::agents::lines::hub_id("resume", now_s, seq), false, true, ev, now_s).await;
    }
}
impl Ticker for ResumeTicker {
    fn every_s(&self) -> u64 { 30 }
    fn tick<'a>(&'a self, hub: &'a Arc<Hub>, now_s: u64) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if crate::copy::on() { return vec![] }
            let Some(ag) = crate::agents::handle() else { return vec![] };
            rest_waits(&ag, now_s).await; // of a project removed before a hub did this, or as one ended
            run_resumes(false, hub, now_s, |th, msg, retry, ev| { let ag = ag.clone(); async move { resume_on(&ag, &th, &msg, retry, ev, now_s).await } }).await;
            sweep_holds(hub, now_s).await; early_resumes(&ag, now_s).await; returns(hub, Some(&ag), now_s).await;
            vec![]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The order off unless the test names it: these are one provider's rules. `ordered` is the hub as it starts, with the default order on.
    fn world(provider: &str, model: &str, settings: &[(&str, String)]) -> World {
        let mut w = ordered(provider, model, settings); w.settings.entry("fallback.on".into()).or_insert_with(|| "off".into()); w
    }
    fn ordered(provider: &str, model: &str, settings: &[(&str, String)]) -> World {
        World { now: 1000, thread: "t1".into(), provider: provider.into(), model: model.into(), settings: settings.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), caps: json!({"claude":["opus","sonnet"],"codex":["gpt-6"],"grok":["g"]}) }
    }
    fn lim(scope: &str, reset: u64) -> fb::Limit { fb::Limit { scope: scope.into(), reason: "You've hit your usage limit".into(), reset, auth: false, start: false } }
    fn inv(profiles: Value) -> (&'static str, String) { ("accounts.inventory", json!({"version":1,"revision":1,"profiles":profiles,"error":""}).to_string()) }
    fn keys(v: &[Value]) -> Vec<String> { v.iter().map(|e| e["key"].as_str().or(e["$"].as_str()).unwrap_or("").to_string()).collect() }
    #[test] fn without_fallback_a_terminal_limit_holds_the_thread_until_the_reset() {
        let w = world("claude", "opus", &[]);
        let v = on_limit(&w, &lim("claude", 5000), true, "do it"); assert!(v.drop_turn_end && v.act.is_none());
        assert_eq!(keys(&v.events), ["fallback.outage.claude", "provider.resume.t1", "fallback.pending.t1", "TurnChanged", "ActivityLogged"]);
        let rec: Value = serde_json::from_str(v.events[1]["value"].as_str().unwrap()).unwrap(); assert_eq!((rec["reset"].clone(), rec["target"].clone()), (json!(5000), json!("claude/opus")));
        assert!(on_limit(&w, &lim("claude", 500), true, "x").events.is_empty(), "a reset already passed is not a limit in force");
    }
    #[test] fn with_the_chain_on_a_terminal_limit_marks_the_outage_and_restarts_the_same_request() {
        let w = world("claude", "opus", &[("fallback.on", "on".into()), ("fallback.chain", "claude/opus,codex/gpt-6".into())]);
        let v = on_limit(&w, &lim("claude", 0), true, "build the board");
        assert_eq!(keys(&v.events), ["fallback.outage.claude", "fallback.pending.t1", "TurnChanged"]); assert!(v.drop_turn_end);
        assert_eq!((v.events[2]["state"].clone(), v.events[2]["failover"].clone()), (json!("interrupted"), json!(true)), "its task and launcher are not told it ended");
        match v.act.unwrap() { Act::Restart { text, .. } => assert!(text.starts_with("[Backplane] The account this turn ran on stopped") && text.ends_with("build the board")), a => panic!("{a:?}") }
    }
    #[test] fn the_restart_moves_to_the_next_chain_target_and_never_wraps() {
        let hold = ("fallback.outage.claude", json!({"scope":"claude","reason":"r","reset":0,"at":1}).to_string());
        let w = world("claude", "opus", &[("fallback.on", "on".into()), ("fallback.chain", "claude/opus,codex/gpt-6".into()), hold.clone()]);
        match next(&w) { Next::Chain { to, account, .. } => assert_eq!((to.key(), account), ("codex/gpt-6".to_string(), None)), n => panic!("{n:?}") }
        // codex is held too: nothing is left, the work waits and says so; the chain does not wrap back to claude
        let both = world("codex", "gpt-6", &[("fallback.on", "on".into()), ("fallback.chain", "claude/opus,codex/gpt-6".into()), hold, ("fallback.outage.codex", json!({"scope":"codex","reset":0,"at":900}).to_string())]);
        match next(&both) { Next::Wait { events, reset } => {
            assert_eq!(reset, 1 + fb::UNKNOWN_HOLD_S, "a limit with no reset is tried again an hour after it was met: Claude's, met first, is the earliest");
            assert!(events.iter().any(|e| e["kind"] == "provider-wait" && e["summary"].as_str().unwrap().starts_with("Every account is out (Codex; Claude). Continuing at ")) && events.iter().any(|e| e["key"] == "provider.resume.t1"), "{events:?}") } n => panic!("{n:?}") }
    }
    /// Nothing else can run: the wait names the start that failed, never a limit, still ends with the hold, and is marked so the resume does not claim a reset.
    #[test] fn a_wait_on_a_provider_that_cannot_start_here_never_calls_it_a_limit() {
        let gone = "could not start claude: claude is not installed (looked in the hub's PATH, the login shell's and the usual install directories)";
        let long_why = "could not start claude: Argument list too long (os error 7)";
        let wait = |events: &[Value]| {
            let line = events.iter().find(|e| e["kind"] == "provider-wait").unwrap()["summary"].as_str().unwrap().to_string();
            let rec: Value = serde_json::from_str(events.iter().find(|e| e["key"] == "provider.resume.t1").unwrap()["value"].as_str().unwrap()).unwrap();
            (line, rec["reset"].as_u64().unwrap(), rec["retry"] == true) };
        let fail = |w: &World| w.with(&on_limit(w, &fb::missing_limit("claude", gone, w.now), true, "go").events);
        let next_wait = |w: &World| match next(w) { Next::Wait { events, .. } => wait(&events), n => panic!("{n:?}") };
        let here = |caps: Value, extra: &[(&str, String)]| { let mut w = ordered("claude", "opus", extra); w.caps = caps; w };
        let held = 1000 + fb::MISSING_HOLD_S;
        // the only provider here, on its own login and on a named account (the hold is then the login's), and with the order off
        let one = inv(json!([{"id":"w","provider":"claude","state":"connected","epoch":2,"label":"Work"}]));
        for (line, reset, retry) in [next_wait(&fail(&here(json!({"claude":["opus"]}), &[]))),
            next_wait(&fail(&here(json!({"claude":["opus"]}), &[one.clone(), ("account.thread.t1.claude", accounts::binding_show("w", 2))]))),
            wait(&on_limit(&world("claude", "opus", &[]), &fb::missing_limit("claude", gone, 1000), true, "go").events)] {
            assert!(line.starts_with("Claude is not installed on this machine. Trying again at "), "{line}"); assert_eq!((reset, retry), (held, true));
        }
        // too-long refusal uses its own wording with order off, managed, and in the chain
        for (line, reset, retry) in [
            wait(&on_limit(&world("claude", "opus", &[]), &fb::missing_limit("claude", long_why, 1000), true, "go").events),
            next_wait(&here(json!({"claude":["opus"]}), &[one.clone(), ("account.thread.t1.claude", accounts::binding_show("w", 2))]).with(&on_limit(&here(json!({"claude":["opus"]}), &[one.clone(), ("account.thread.t1.claude", accounts::binding_show("w", 2))]), &fb::missing_limit("claude", long_why, 1000), true, "go").events)),
        ] {
            assert!(line.starts_with("Claude could not start here (its command line was too long for this system). Trying again at "), "{line}"); assert_eq!((reset, retry), (held, true));
        }
        // switching away from a named account with a start hold (to another account or another provider) never claims the account ran out, and restart text matches
        let two = || inv(json!([{"id":"w","provider":"claude","state":"connected","epoch":2,"label":"Work"},{"id":"p","provider":"claude","state":"connected","epoch":1,"label":"Personal"}]));
        let w_named = here(json!({"claude":["opus"],"codex":["gpt-6"]}), &[two(), ("account.thread.t1.claude", accounts::binding_show("w", 2))]);
        let v_missing = on_limit(&w_named, &fb::missing_limit("claude", gone, 1000), true, "route the board");
        match v_missing.act.as_ref().unwrap() {
            Act::Restart { text, .. } => assert!(text.contains("could not start on this machine") && !text.contains("usage limit") && text.ends_with("route the board"), "{text}"),
            a => panic!("{a:?}"),
        }
        match next(&w_named.with(&v_missing.events)) {
            Next::Account { id, say, .. } => assert_eq!((id.as_str(), say.as_str()), ("p", "Switched to Personal: Claude is not installed on this machine")),
            n => panic!("{n:?}"),
        }
        assert_eq!(preflight_pick(&w_named.with(&v_missing.events)).map(|x| (x.0, x.2)), Some(("p".to_string(), "Started on Personal: Claude is not installed on this machine".to_string())));
        let w_one_and_codex = here(json!({"claude":["opus"],"codex":["gpt-6"]}), &[one.clone(), ("account.thread.t1.claude", accounts::binding_show("w", 2))]);
        match next(&fail(&w_one_and_codex)) {
            Next::Chain { to, say, .. } => assert_eq!((to.provider.as_str(), say.as_str()), ("codex", "Switched to Codex: Claude is not installed on this machine")),
            n => panic!("{n:?}"),
        }
        // Codex is out of usage too: each is named for what it is, and the time is the first of the two ends
        for (codex, reset, retry, end) in [(9000, held, true, "Trying again at "), (1200, 1200, false, "Continuing at ")] {
            let got = next_wait(&fail(&here(json!({"claude":["opus"],"codex":["gpt-6"]}), &[("fallback.outage.codex", lim("codex", codex).json(1000))])));
            assert!(got.0.starts_with(&format!("Claude is not installed on this machine, and every other account is out (Codex). {end}")), "{}", got.0); assert_eq!((got.1, got.2), (reset, retry));
        }
        // the hold that ends first is what is waited for: Work's own limit before Personal's failed start, and from Codex a failed start of Claude's default login
        let start = fb::missing_limit("claude", gone, 1000);
        let w = here(json!({"claude":["opus"]}), &[two(), ("account.thread.t1.claude", accounts::binding_show("w", 2))])
            .with(&[fb::hold_mark("claude", "w", 2, &lim("claude", 1120), 1000, 1), fb::hold_mark("claude", "p", 1, &start, 1000, 1)]);
        let got = next_wait(&w); assert!(got.0.starts_with("Claude is not installed on this machine, and every other claude account is out. Continuing at "), "{}", got.0); assert_eq!((got.1, got.2), (1120, false));
        // Personal's model is out for longer than its failed start: at `held` only Work can run, and that is a limit's reset
        let got = next_wait(&w.with(&[fb::hold_mark("claude", "w", 2, &lim("claude", held), 1000, 1), fb::hold_mark("claude", "p", 1, &lim("claude/opus", 5000), 1000, 1)])); assert!(got.0.starts_with("Every claude account is out"), "{}", got.0); assert_eq!((got.1, got.2), (held, false));
        let mut w = here(json!({"claude":["opus"],"codex":["gpt-6"]}), &[two(), ("fallback.outage.codex", lim("codex", 9000).json(1000))])
            .with(&[fb::hold_mark("claude", "", 0, &start, 1000, 1), fb::hold_mark("claude", "w", 2, &lim("claude", 5000), 1000, 1), fb::hold_mark("claude", "p", 1, &lim("claude", 5000), 1000, 1)]);
        w.provider = "codex".into(); w.model = "gpt-6".into();
        let got = next_wait(&w); assert!(got.0.starts_with("Claude is not installed on this machine, and every other account is out (Codex). Trying again at "), "{}", got.0); assert_eq!((got.1, got.2), (held, true));
        // the line speaks of the start that is tried first, of Claude's logins and of its models in either chain order
        let long = fb::missing_limit("claude", long_why, 1000); let sooner = fb::Limit { reset: held - 200, ..start.clone() };
        let got = next_wait(&here(json!({"claude":["opus"]}), &[two(), ("account.thread.t1.claude", accounts::binding_show("w", 2))])
            .with(&[fb::hold_mark("claude", "w", 2, &long, 1000, 1), fb::hold_mark("claude", "p", 1, &sooner, 1000, 1)]));
        assert!(got.0.starts_with("Claude is not installed on this machine. Trying again at "), "{}", got.0); assert_eq!((got.1, got.2), (held - 200, true));
        for chain in ["claude/opus,claude/sonnet,codex", "claude/sonnet,claude/opus,codex"] {
            let mut w = here(json!({"claude":["opus","sonnet"],"codex":["gpt-6"]}), &[two(), ("fallback.chain", chain.into()), ("fallback.outage.codex", lim("codex", 9000).json(1000))])
                .with(&[fb::hold_mark("claude", "w", 2, &start, 1000, 1), fb::hold_mark("claude", "w", 2, &lim("claude/opus", 5000), 1000, 1), fb::hold_mark("claude", "p", 1, &lim("claude", 9000), 1000, 1)]);
            w.provider = "codex".into(); w.model = "gpt-6".into();
            let got = next_wait(&w); assert!(got.0.starts_with("Claude is not installed on this machine, and every other account is out (Codex). Trying again at "), "{chain}: {}", got.0); assert_eq!((got.1, got.2), (held, true));
        }
        // a real limit whose words mention something that is not installed is still a limit, and its resume record omits retry
        let v = on_limit(&world("claude", "opus", &[]), &fb::Limit { reason: "a plugin is not installed. You've hit your usage limit".into(), ..lim("claude", 5000) }, true, "go");
        assert!(wait(&v.events).0.starts_with("Provider limit reached; continuing at "));
        let plain_rec: Value = serde_json::from_str(v.events.iter().find(|e| e["key"] == "provider.resume.t1").unwrap()["value"].as_str().unwrap()).unwrap();
        assert!(!plain_rec.as_object().unwrap().contains_key("retry"), "plain limit resume record stays as before");
        // a persisted hold written before this update (no "start" key) degrades to plain limit wording cleanly
        let legacy = ("fallback.outage.claude", json!({"scope":"claude","reason":gone,"reset":held,"at":1000}).to_string());
        let got = next_wait(&here(json!({"claude":["opus"]}), &[legacy]));
        assert!(got.0.starts_with("Every account is out (Claude). Continuing at "), "{}", got.0); assert_eq!((got.1, got.2), (held, false));
        // Finding 5: a real usage limit replaces an active start hold on an unmanaged provider, while a start hold never overwrites a real limit
        let w_start = here(json!({"claude":["opus"],"codex":["gpt-6"]}), &[("fallback.outage.claude", long.json(1000))]);
        let v_real = on_limit(&w_start, &lim("claude", 90000), true, "go");
        let replaced = v_real.events.iter().find(|e| e["key"] == "fallback.outage.claude").expect("real limit replaces start hold");
        let rep_v: Value = serde_json::from_str(replaced["value"].as_str().unwrap()).unwrap();
        assert_eq!((rep_v["reset"].as_u64(), rep_v["start"].is_null()), (Some(90000), true));
        let w_real = here(json!({"claude":["opus"],"codex":["gpt-6"]}), &[("fallback.outage.claude", lim("claude", 90000).json(1000))]);
        let v_start = on_limit(&w_real, &long, true, "go");
        assert!(!v_start.events.iter().any(|e| e["key"] == "fallback.outage.claude"), "start hold must not overwrite an active real limit");
        // Finding 7: unmanaged provider_hold takes the later of provider start hold and longer model usage limit
        let w_both = here(json!({"claude":["opus"]}), &[("fallback.outage.claude", start.json(1000)), ("fallback.outage.claude/opus", lim("claude/opus", 50000).json(1000))]);
        let got = next_wait(&w_both);
        assert!(got.0.starts_with("Every account is out (Claude). Continuing at "), "{}", got.0);
        assert_eq!((got.1, got.2), (50000, false));
    }
    #[test]
    fn a_lost_connection_is_not_an_account_reset() {
        let w = ordered("claude", "opus", &[("fallback.chain", "claude/opus".into()),
            ("fallback.transient.t1", json!({"tries":4}).to_string())]);
        let v = on_transient(&w, "API Error: 502 <html>Sign in first</html>", "task", 0.0);
        let Next::Wait { events, reset } = next(&w.with(&v.events)) else { panic!("only Claude is available") };
        assert_eq!(reset, w.now + fb::TRANSIENT_HOLD_S);
        let text = events.iter().find(|e| e["kind"] == "provider-wait").unwrap()["summary"].as_str().unwrap();
        assert!(text.contains("Trying again at") && !text.contains("reset"), "{text}");
        assert!(!v.events[1]["summary"].as_str().unwrap().contains("<html>"));
        let w = world("claude", "opus", &[("fallback.transient.t1", json!({"tries":4}).to_string())]);
        let v = on_transient(&w, "API Error: 529 Overloaded", "task", 0.0);
        assert!(v.act.is_none());
        assert!(v.events.last().unwrap()["summary"].as_str().unwrap().contains("Trying again at"));
    }

    #[test] fn transient_failures_reconnect_with_backoff_then_go_down_the_order() {
        let goaway = json!({"type":"turn.failed","message":"agent executor error: generating and executing: stream reading error: http2: server sent GOAWAY and closed the connection; LastStreamID=129, ErrCode=NO_ERROR, debug=\"server_shutting_down\""});
        assert!(fb::transient(&goaway).is_some());
        for t in ["read: connection reset by peer", "unexpected EOF", "API Error: 529 {\"type\":\"overloaded_error\"}", "502 Bad Gateway", "503 Service Unavailable", "upstream 504 Gateway Timeout", "stream error: stream ID 7; INTERNAL_ERROR"] {
            assert!(fb::transient(&json!({"type":"turn.failed","message":t})).is_some(), "{t}") }
        for t in ["You've hit your usage limit", "Failed to authenticate: OAuth session expired", "Antigravity is not installed: install it", "the tests failed"] { assert!(fb::transient(&json!({"type":"turn.failed","message":t})).is_none(), "{t}") }
        assert!(fb::transient(&json!({"type":"item.completed","item":{"type":"agent_message","text":"server sent GOAWAY"}})).is_none(), "an agent's words are not it");
        // the pauses double from 4 s with up to half again of jitter: 4 tries within about a minute and a half
        assert_eq!((fb::transient_delay_ms(1, 0.0), fb::transient_delay_ms(2, 0.0), fb::transient_delay_ms(4, 0.0), fb::transient_delay_ms(1, 1.0)), (4000, 8000, 32000, 6000));
        let total: u64 = (1..=fb::TRANSIENT_TRIES).map(|n| fb::transient_delay_ms(n, 1.0)).sum(); assert!((60_000..=120_000).contains(&total), "{total}");
        let w = ordered("antigravity", "gemini-4-carbon", &[]);
        let v = on_transient(&w, "GOAWAY", "triage", 0.0); assert!(v.drop_turn_end);
        assert_eq!(keys(&v.events), ["fallback.transient.t1", "ActivityLogged", "TurnChanged"]); assert_eq!(v.events[1]["summary"], "Reconnecting to Antigravity… (try 1 of 4, in 4s)"); assert_eq!(v.events[1]["tone"], "info");
        match v.act { Some(Act::Retry { text, delay_ms, .. }) => { assert_eq!(delay_ms, 4000); assert!(text.contains("same session") && text.ends_with("triage")) } a => panic!("{a:?}") }
        let w4 = w.with(&[set(&fb::transient_key("t1"), &json!({"tries":4}).to_string(), 1000)]);
        let v = on_transient(&w4, "GOAWAY", "triage", 0.0);
        assert_eq!(keys(&v.events), ["fallback.transient.t1", "ActivityLogged", "fallback.outage.antigravity", "fallback.pending.t1", "TurnChanged"], "spent: the provider is held and the request moves on");
        assert!(matches!(v.act, Some(Act::Restart { .. }))); match next(&w4.with(&v.events)) { Next::Chain { to, .. } => assert_eq!(to.provider, "claude"), n => panic!("{n:?}") }
    }
    fn mixed(at: u64) -> (&'static str, String) { inv(json!([
        {"id":"w","provider":"claude","state":"connected","epoch":2,"label":"Work","allowance":{"state":"ok","at":at,"provider":"claude","windows":[{"scope":"five_hour","used_percent":50.0}]}},
        {"id":"p","provider":"claude","state":"connected","epoch":1,"label":"Personal","allowance":{"state":"ok","at":at,"provider":"claude","windows":[{"scope":"five_hour","used_percent":10.0}]}},
        {"id":"c","provider":"codex","state":"connected","epoch":1,"label":"Codex Work","allowance":{"state":"ok","at":at,"provider":"codex","windows":[{"scope":"five_hour","used_percent":5.0}]}}])) }
    fn hold(p: &str, id: &str, epoch: u64, reset: u64) -> Value { set(&fb::hold_key(p, id, epoch), &json!({"scope":p,"reset":reset,"at":1}).to_string(), 1) }
    #[test] fn the_default_order_tries_every_account_of_the_provider_then_the_next_provider_then_waits_for_the_earliest_reset_anywhere() {
        let at = now_ms() / 1000; let (k, i) = mixed(at);
        let mut w = ordered("claude", "", &[(k, i), ("account.thread.t1.claude", accounts::binding_show("w", 2))]); w.now = at;
        assert!(w.chain_on() && fb::show(&w.chain()) == fb::DEFAULT_CHAIN, "on, in the default order, until the person sets one");
        // 1. the same provider first
        let w1 = w.with(&on_limit(&w, &lim("claude", at + 3000), true, "go").events);
        match next(&w1) { Next::Account { id, .. } => assert_eq!(id, "p"), n => panic!("{n:?}") }
        // 2. both Claude accounts out: Codex, on its account
        let w2 = w1.with(&[hold("claude", "p", 1, at + 2000), set(&tried_key("t1"), &json!([fb::tried_id("w", 2), fb::tried_id("p", 1)]).to_string(), 1)]);
        match next(&w2) { Next::Chain { to, account, say } => { assert_eq!((to.label(), account), ("codex".to_string(), Some(("c".to_string(), 1)))); assert!(say.starts_with("Switched to Codex (Codex Work): Claude (Work) ran out (resets "), "{say}") } n => panic!("{n:?}") }
        // 3. on Codex, its account out too (Antigravity and Grok not installed): one line, the earliest reset of any of them, and it goes on by itself then
        let mut w3 = ordered("codex", "", &[mixed(at), ("account.thread.t1.codex", accounts::binding_show("c", 1))]); w3.now = at; w3.caps = json!({"claude":["opus"],"codex":["gpt-6"]});
        let w3 = w3.with(&[hold("claude", "w", 2, at + 3000), hold("claude", "p", 1, at + 2000), hold("codex", "c", 1, at + 4000), set(&tried_key("t1"), &json!([fb::tried_id("c", 1)]).to_string(), 1)]);
        match next(&w3) { Next::Wait { events, reset } => {
            assert_eq!(reset, at + 2000, "Personal resets first");
            let line = events.iter().find(|e| e["kind"] == "provider-wait").unwrap()["summary"].as_str().unwrap().to_string();
            assert!(line.starts_with("Every account is out (Codex: Codex Work; Claude: Work, Personal). Continuing at "), "{line}");
            assert!(!events.iter().any(|e| e["$"] == "TurnChanged"), "it will start again: its turn has not ended");
        } n => panic!("{n:?}") }
        // the reset comes: the resume (tried cleared) takes the provider above, Claude, on the account that reset
        let mut w4 = w3.with(&[set(&tried_key("t1"), "", 1)]); w4.now = at + 2001; w4.settings.remove(&tried_key("t1"));
        match next(&w4) { Next::Chain { to, account, .. } => assert_eq!((to.provider.as_str(), account), ("claude", Some(("p".to_string(), 1)))), n => panic!("{n:?}") }
        // 4. between turns, a thread the order moved down goes back up once an account above has reset, and not before
        assert_eq!(w3.best(true), None, "Claude is still out");
        let mut later = w3.clone_at(at + 2001); later.settings.remove(&tried_key("t1"));
        assert_eq!(later.best(true).map(|(t, a)| (t.provider, a)), Some(("claude".to_string(), Some(("p".to_string(), 1)))));
        let mut top = ordered("claude", "", &[mixed(at)]); top.now = at; assert_eq!(top.best(true), None, "nothing is above the top");
    }
    /// The accounts as they were on Nov 11 (~/.backplane-gpui-fresh/home/events.jsonl): catalogs of aliases, alex (the default) at 100% of its week, sam at 21%.
    fn nov11(at: u64, read: u64) -> (&'static str, String) { inv(json!([
        {"id":"abbffbf3","provider":"claude","state":"connected","epoch":2,"label":"alex@example.net","catalog":[{"id":"default"},{"id":"opus"},{"id":"claude-fable-5-1[1m]"},{"id":"claude-fable-5-2[1m]"},{"id":"sonnet"},{"id":"haiku"}],
         "allowance":{"state":"ok","at":read,"provider":"claude","windows":[{"scope":"seven_day","used_percent":100.0,"resets_at":at + 37183},{"scope":"seven_day_fable","used_percent":15.0,"resets_at":at + 37183,"model":"fable"}]}},
        {"id":"4e76a62f","provider":"claude","state":"connected","epoch":2,"label":"sam@example.org","catalog":[{"id":"default"},{"id":"opus"},{"id":"fable"},{"id":"sonnet"},{"id":"haiku"}],
         "allowance":{"state":"ok","at":read,"provider":"claude","windows":[{"scope":"five_hour","used_percent":44.0,"resets_at":at + 1183},{"scope":"seven_day","used_percent":21.0,"resets_at":at + 411583}]}},
        {"id":"cx","provider":"codex","state":"connected","epoch":1,"label":"Codex","allowance":{"state":"ok","at":read,"provider":"codex","windows":[{"scope":"five_hour","used_percent":1.0}]}}])) }
    /// The accounts as they were on Nov 13 (account_list): the CLI's own login is person@example.com, added again as 643ca352 (the hub marks it `sameAsDefault`);
    /// alex and sam out.
    fn nov13(at: u64) -> (&'static str, String) { inv(json!([
        {"id":"abbffbf3","provider":"claude","state":"connected","epoch":2,"label":"alex@example.net","allowance":{"state":"ok","at":at - 10,"provider":"claude","windows":[{"scope":"seven_day","used_percent":100.0,"resets_at":at + 430000}]}},
        {"id":"4e76a62f","provider":"claude","state":"connected","epoch":2,"label":"sam@example.org","allowance":{"state":"ok","at":at - 10,"provider":"claude","windows":[{"scope":"five_hour","used_percent":100.0,"resets_at":at + 3000}]}},
        {"id":"643ca352","provider":"claude","state":"connected","epoch":2,"label":"person@example.com","sameAsDefault":true,"allowance":{"state":"ok","at":at - 10,"provider":"claude","windows":[{"scope":"seven_day","used_percent":0.0,"resets_at":at + 480000}]}},
        {"id":"cx","provider":"codex","state":"connected","epoch":1,"label":"Codex","allowance":{"state":"ok","at":at - 10,"provider":"codex","windows":[{"scope":"five_hour","used_percent":1.0}]}}])) }
    #[test] fn nov13_the_default_login_and_the_account_added_again_are_one_account_to_failover() {
        let at = now_ms() / 1000;
        // on the CLI's own login, out: never "moved" to the same account under its other name; every other Claude account is out, so Codex
        let mut w = ordered("claude", "claude-opus-5-5", &[nov13(at), ("account.thread.t1.claude", accounts::binding_show("", 0))]); w.now = at; w.caps = json!({"claude":["opus"],"codex":["gpt-6"]});
        let v = on_limit(&w, &lim("claude", at + 480000), true, "go");
        let held: Vec<String> = v.events.iter().filter(|e| e["key"].as_str().map_or(false, |k| k.starts_with("account.limit."))).map(|e| e["key"].as_str().unwrap().to_string()).collect();
        assert_eq!(held, vec![fb::hold_key("claude", "", 0), fb::hold_key("claude", "643ca352", 2)], "out once, for both names");
        let w1 = w.with(&v.events);
        let tried: Vec<String> = serde_json::from_str(&w1.get(&tried_key("t1"))).unwrap(); assert_eq!(tried, vec![fb::tried_id("", 0), fb::tried_id("643ca352", 2)]);
        match next(&w1) { Next::Chain { to, account, say } => { assert_eq!((to.provider.as_str(), account), ("codex", Some(("cx".to_string(), 1)))); assert!(!say.contains("person@example.com"), "{say}") } n => panic!("not the same account again: {n:?}") }
        // the same from the other side: a thread on the added copy runs out, and the CLI's own login is out with it
        let mut w = ordered("claude", "claude-opus-5-5", &[nov13(at), ("account.thread.t1.claude", accounts::binding_show("643ca352", 2))]); w.now = at; w.caps = json!({"claude":["opus"],"codex":["gpt-6"]});
        let w1 = w.with(&on_limit(&w, &lim("claude", at + 480000), true, "go").events);
        assert!(fb::hold_current(&|k: &str| w1.get(k), "claude", "", 0, "", at), "the CLI's own login is held too");
        match next(&w1) { Next::Chain { to, .. } => assert_eq!(to.provider, "codex"), n => panic!("{n:?}") }
        // with no chain the wait names it once, as the Default account
        let mut solo = ordered("claude", "claude-opus-5-5", &[nov13(at), ("account.thread.t1.claude", accounts::binding_show("", 0)), ("fallback.chain", "claude".into())]); solo.now = at;
        let s1 = solo.with(&on_limit(&solo, &lim("claude", at + 480000), true, "go").events);
        match next(&s1) { Next::Wait { events, .. } => { let say = events.iter().find(|e| e["$"] == "ActivityLogged").unwrap()["summary"].as_str().unwrap().to_string();
            assert!(say.contains("(Default account, alex@example.net, sam@example.org)"), "{say}") } n => panic!("{n:?}") }
        // a turn start on the CLI's own login while it is held: the copy of it is no way out
        let mut pre = ordered("claude", "claude-opus-5-5", &[nov13(at), ("account.thread.t1.claude", accounts::binding_show("", 0))]); pre.now = at;
        let pre = pre.with(&[hold("claude", "", 0, at + 480000)]);
        assert_eq!(preflight_pick(&pre), None, "nothing of Claude can run: the turn finds out and fails over");
        // a hold on the copy alone holds the CLI's own login at a turn start too
        let mut pre2 = ordered("claude", "claude-opus-5-5", &[nov13(at), ("account.thread.t1.claude", accounts::binding_show("", 0))]); pre2.now = at;
        let pre2 = pre2.with(&[hold("claude", "643ca352", 2, at + 480000), set(&fb::hold_key("claude", "4e76a62f", 2), "", 1)]);
        let mut fresh = pre2.clone_at(at); let mut inv: Value = serde_json::from_str(&fresh.get("accounts.inventory")).unwrap(); inv["profiles"][1]["allowance"]["windows"][0]["used_percent"] = json!(10.0);
        fresh.settings.insert("accounts.inventory".into(), inv.to_string());
        assert_eq!(preflight_pick(&fresh).map(|x| x.0), Some("4e76a62f".to_string()), "held through its copy: the next account that can run");
    }
    #[test] fn a_request_never_hops_back_to_a_provider_it_left() {
        let at = now_ms() / 1000;
        // on Codex for this request (it left Claude); Claude's sam would read as free, but this request does not go back there before it ends
        let mut w = ordered("codex", "", &[nov11(at, at - 10), ("account.thread.t1.codex", accounts::binding_show("cx", 1)),
            ("account.failover.tried.t1", json!([fb::tried_id("abbffbf3", 2), fb::tried_id("4e76a62f", 2), left_id("claude"), fb::tried_id("cx", 1)]).to_string())]); w.now = at; w.caps = json!({"claude":["opus"],"codex":["gpt-6"]});
        let w = w.with(&[set(&fb::hold_key("codex", "cx", 1), &json!({"scope":"codex","reset":at + 900,"at":at}).to_string(), 1)]);
        match next(&w) { Next::Wait { .. } => {} n => panic!("no hop back within the request: {n:?}") }
        // a new request (the tried list cleared) may take Claude again
        let mut fresh = w.clone_at(at); fresh.settings.remove(&tried_key("t1"));
        match next(&fresh) { Next::Chain { to, account, .. } => assert_eq!((to.provider.as_str(), account), ("claude", Some(("4e76a62f".to_string(), 2)))), n => panic!("{n:?}") }
    }
    fn two() -> (&'static str, String) { inv(json!([{"id":"w","provider":"claude","state":"connected","epoch":2,"label":"Work","catalog":[{"id":"opus"}]},{"id":"p","provider":"claude","state":"connected","epoch":1,"label":"Personal","catalog":[{"id":"opus"}],
        "allowance":{"state":"ok","at":now_ms() / 1000,"provider":"claude","windows":[{"scope":"five_hour","used_percent":10.0}]}}])) }
    #[test] fn a_request_never_goes_back_to_an_account_it_ran_out_on_even_with_its_hold_over() {
        let (k, i) = two(); let mut w = world("claude", "opus", &[(k, i), ("account.thread.t1.claude", accounts::binding_show("p", 1)), ("account.failover.tried.t1", json!([fb::tried_id("w", 2), fb::tried_id("p", 1)]).to_string())]); w.now = now_ms() / 1000;
        match next(&w) { Next::Wait { events, reset } => { assert_eq!(reset, 0); assert!(events.iter().any(|e| e["$"] == "TurnChanged" && e["failover"].is_null()), "nothing will start it again: whoever waits on it hears"); assert!(events.last().unwrap()["summary"].as_str().unwrap().ends_with("no reset time is known. Waiting for you.")) } n => panic!("{n:?}") }
    }
    #[test] fn a_dead_sign_in_with_no_account_to_take_over_waits_for_the_sign_in_and_names_it() {
        let (k, i) = two(); let l = fb::Limit { scope: "claude".into(), reason: "Failed to authenticate: OAuth session expired and could not be refreshed".into(), reset: 0, auth: true, start: false };
        let mut w = world("claude", "opus", &[(k, i), ("account.thread.t1.claude", accounts::binding_show("w", 2))]); w.now = now_ms() / 1000;
        let held = w.with(&on_limit(&w, &l, true, "go").events).with(&[set(&fb::hold_key("claude", "p", 1), &json!({"scope":"claude","reset":0,"auth":true}).to_string(), 1)]);
        match next(&held) { Next::Wait { events, reset } => {
            assert_eq!(reset, 0);
            let rec: Value = serde_json::from_str(events[0]["value"].as_str().unwrap()).unwrap(); assert_eq!((rec["signin"].as_str(), rec["reason"].as_str()), (Some("w"), Some("sign-in expired")), "the sign-in it waits for");
            assert_eq!(events.last().unwrap()["summary"], "Work's sign-in expired and no other claude account can take over. Continuing once you sign in again.");
        } n => panic!("{n:?}") }
        // a limit, not a sign-in: no account named
        let lim_w = w.with(&on_limit(&w, &lim("claude", 0), true, "go").events).with(&[set(&fb::hold_key("claude", "p", 1), &json!({"scope":"claude","reset":0,"at":w.now}).to_string(), 1)]);
        match next(&lim_w) { Next::Wait { events, .. } => { let rec: Value = serde_json::from_str(events[0]["value"].as_str().unwrap()).unwrap(); assert!(rec["signin"].is_null()) } n => panic!("{n:?}") }
    }
    #[test] fn a_sign_in_goes_on_with_exactly_the_threads_it_stopped() {
        let r = json!({"target":"claude/opus","reset":0,"signin":"w","signinEpoch":2});
        assert!(accounts::matches_epoch(&json!({"epoch":2}), &r["signinEpoch"]));
        assert!(accounts::matches_epoch(&json!({"epoch":4,"sameEpochs":[2]}), &r["signinEpoch"]));
        assert!(!accounts::matches_epoch(&json!({"epoch":4,"sameEpochs":[3]}), &r["signinEpoch"]));
        assert!(!accounts::matches_epoch(&json!({"epoch":4}), &Value::Null));
        assert!(signin_ready(&facts(), &r, "w")); assert!(!signin_ready(&facts(), &r, "p"), "another account's"); assert!(!signin_ready(&facts(), &rec(0), "w"), "a limit's wait");
        assert!(!signin_ready(&ResumeFacts { pending: 1, ..facts() }, &r, "w"), "the person queued something: theirs goes first");
        assert!(!signin_ready(&ResumeFacts { target: "claude/sonnet".into(), ..facts() }, &r, "w"), "the person changed it"); assert!(!signin_ready(&ResumeFacts { interrupted: false, ..facts() }, &r, "w"));
        assert!(!signin_ready(&ResumeFacts { ephemeral: true, ..facts() }, &r, "w"));
    }
    fn facts() -> ResumeFacts { ResumeFacts { exists: true, live: true, interrupted: true, target: "claude/opus".into(), ..Default::default() } }
    fn rec(reset: u64) -> Value { json!({"target":"claude/opus","reset":reset,"reason":"x"}) }
    #[test] fn a_resume_waits_for_exactly_an_interrupted_thread_whose_reset_has_come_and_whose_target_is_unchanged() {
        let mut refused = rec(50); refused["refusedEpoch"] = json!(3);
        assert!(!resume_ready(&facts(), &refused, 51));
        assert!(resume_ready(&facts(), &rec(50), 50), "the reset has come");
        assert!(!resume_ready(&facts(), &rec(51), 50), "not yet"); assert!(!resume_ready(&facts(), &rec(0), 50), "an unknown reset waits for the person");
        for (name, f) in [("completed", ResumeFacts { interrupted: false, ..facts() }), ("held", ResumeFacts { held: true, ..facts() }), ("dormant", ResumeFacts { dormant: true, ..facts() }),
            ("ephemeral", ResumeFacts { ephemeral: true, ..facts() }), ("archived or deleted", ResumeFacts { live: false, ..facts() }), ("a queued message", ResumeFacts { pending: 1, ..facts() }),
            ("the person changed provider/model", ResumeFacts { target: "codex/gpt-6".into(), ..facts() }), ("no thread", ResumeFacts::default())] {
            assert!(!resume_ready(&f, &rec(50), 50), "{name}: refused");
        }
    }
    #[test] fn a_resume_clears_its_record_and_logs_the_note_in_one_batch() {
        let ev = resume_events("provider.resume.t1", "t1", 77, 5, false);
        assert_eq!(keys(&ev), ["provider.resume.t1", "ActivityLogged"]); assert_eq!((ev[0]["value"].clone(), ev[1]["kind"].clone(), ev[1]["summary"].clone()), (json!(""), json!("provider-resume"), json!("Provider limit reset; continuing from the last step")));
        let other = resume_events("provider.resume.t2", "t2", 77, 6, true);
        assert_eq!(other[1]["summary"], "Trying again: the provider could not start on this machine");
        assert_ne!(ev[1]["act"], other[1]["act"], "two resumes in one tick get different act ids"); assert_ne!(crate::agents::lines::hub_id("resume", 77, 5), crate::agents::lines::hub_id("resume", 77, 6), "and different message ids");
        assert!(RESUME_TEXT.starts_with("[Backplane] The provider's reported limit reset has arrived."));
        assert!(RETRY_TEXT.starts_with("[Backplane] The provider could not start on this machine earlier, so this turn is being tried again."));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ready_resumes_statehost_fast_path_makes_no_get_many() {
        use crate::{hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("resumes-fast");
        let hub = Hub::start(
            Cfg { home: home.to_path_buf(), version: "0.17.3-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let _pol = crate::statehost::start_unshared(hub.clone());
        for _ in 0..200 {
            if crate::statehost::with_state_of(&hub, |_| ()).is_some() { break }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(crate::statehost::with_state_of(&hub, |_| ()).is_some(), "statehost must boot");

        let now = 2_000_000_000u64;
        // 1,000 cleared provider.resume.* tombstones + 1 ready + 1 future
        hub.commit_many(&[
            json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/r","at":now - 100}),
            json!({"$":"ThreadCreated","id":"t-ready","project":"p1","title":"R","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now - 90}),
            json!({"$":"TurnChanged","thread":"t-ready","state":"interrupted","at":now - 80}),
            json!({"$":"ThreadCreated","id":"t-later","project":"p1","title":"L","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now - 90}),
            json!({"$":"TurnChanged","thread":"t-later","state":"interrupted","at":now - 80}),
        ]).await.unwrap();
        for chunk in 0..2 {
            let mut evs = Vec::with_capacity(500);
            for i in 0..500 {
                let n = chunk * 500 + i;
                evs.push(set(&format!("provider.resume.old-{n:04}"), "", now - 50));
            }
            hub.commit_many(&evs).await.unwrap();
        }
        hub.commit_many(&[
            set("provider.resume.t-ready", &json!({"reset":now - 10,"target":"claude/opus"}).to_string(), now - 20),
            set("provider.resume.t-later", &json!({"reset":now + 600,"target":"claude/opus"}).to_string(), now - 20),
        ]).await.unwrap();

        hub.store.reset_get_many_calls();
        let ready = ready_resumes(&hub, now).await;
        assert_eq!(ready, vec![("provider.resume.t-ready".to_string(), "t-ready".to_string(), false)]);
        assert_eq!(hub.store.get_many_calls(), 0, "ready_resumes with statehost must make 0 store.get_many calls");

        // Clear all active resumes (production steady-state: 0 active, thousands of cleared keys)
        hub.commit_many(&[
            set("provider.resume.t-ready", "", now),
            set("provider.resume.t-later", "", now),
        ]).await.unwrap();
        hub.store.reset_get_many_calls();
        assert!(ready_resumes(&hub, now).await.is_empty());
        assert_eq!(hub.store.get_many_calls(), 0, "0-active ready_resumes must make 0 store.get_many calls");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn returns_off_lock_extra_seqs_matches_snapshot_with_ram_tombstones() {
        use crate::{hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("returns-offlock");
        let hub = Hub::start(
            Cfg { home: home.to_path_buf(), version: "0.17.3-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let now = 2_000_000_000u64;
        hub.commit_many(&[
            json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/r","at":now - 100}),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now - 90}),
            json!({"$":"TurnChanged","thread":"t1","state":"completed","at":now - 80}),
            set("account.failover.preference.t1", r#"{"profile":"p-main","epoch":1}"#, now - 70),
            set("account.thread.t1.claude", r#"{"id":"p-alt","epoch":1}"#, now - 60),
            set("provider.resume.t1", r#"{"reset":2000000500,"target":"claude/opus"}"#, now - 50),
        ]).await.unwrap();
        // Run returns once while resume is active, then clear resume (tombstone) and run again.
        returns(&hub, None, now).await;
        hub.commit_many(&[set("provider.resume.t1", "", now - 10)]).await.unwrap();
        returns(&hub, None, now).await;
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    #[ignore]
    async fn perf_bench_returns_chunked_model_read_2500_prefs() {
        use std::time::Instant;
        let home = crate::plat::tmp::dir("bench-returns-2500");
        let hub = Hub::start(
            crate::hub::Cfg { home: home.to_path_buf(), version: "0.15.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let now = 1_750_000_000u64;
        let mut evs = Vec::with_capacity(5004);
        evs.push(json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/tmp","at":now}));
        for i in 0..2500u32 {
            let th = format!("t-{i:04}");
            evs.push(json!({"$":"ThreadCreated","id":th,"project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now}));
            evs.push(json!({"$":"SettingSet","key":format!("account.failover.preference.{th}"),"value":"{\"id\":\"a1\",\"epoch\":1}","at":now}));
        }
        hub.commit_many(&evs).await.unwrap();

        // Warm once, then measure returns() wall time and max single model.read chunk
        returns(&hub, None, now).await;
        let iters = 10;
        let t0 = Instant::now();
        for i in 0..iters {
            returns(&hub, None, now + i).await;
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!("BENCH settings::driver::returns (2,500 prefs, chunked model.read): avg={avg_ms:.3} ms");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn returns_model_lines_memo_parity_and_bench_2500_prefs() {
        use std::time::Instant;
        let home = crate::plat::tmp::dir("bench-returns-memo-2500");
        let hub = Hub::start(
            crate::hub::Cfg { home: home.to_path_buf(), version: "0.17.4-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let now = 1_750_000_000u64;
        let mut evs = Vec::with_capacity(5004);
        evs.push(json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/tmp","at":now}));
        for i in 0..2500u32 {
            let th = format!("t-{i:04}");
            evs.push(json!({"$":"ThreadCreated","id":th,"project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now}));
            evs.push(json!({"$":"SettingSet","key":format!("account.failover.preference.{th}"),"value":"{\"id\":\"a1\",\"epoch\":1}","at":now}));
        }
        hub.commit_many(&evs).await.unwrap();

        // Cold first call populates `ReturnsMemo` with `model_lines`.
        let t_cold = Instant::now();
        returns(&hub, None, now).await;
        let cold_us = t_cold.elapsed().as_secs_f64() * 1e6;

        // Steady-state calls with unchanged `Model::lines` must short-circuit in O(1) with 0 store.get_many calls.
        let calls_before = hub.store.get_many_calls();
        let iters = 100usize;
        let t_warm = Instant::now();
        for i in 1..=iters {
            returns(&hub, None, now + i as u64).await;
        }
        let warm_us = t_warm.elapsed().as_secs_f64() * 1e6 / iters as f64;
        assert_eq!(hub.store.get_many_calls(), calls_before, "steady-state returns() must make 0 store.get_many calls");

        // Advancing `Model::lines` invalidates `model_lines` short-circuit and falls through cleanly.
        hub.commit_many(&[set("unrelated.ping", "1", now + 200)]).await.unwrap();
        let lines = hub.model().await.lines;
        let can_skip = |at| hub.returns_memo.lock().unwrap().as_ref().unwrap().clean_matches_lines(lines, at);
        assert!(!can_skip(now + 200));
        returns(&hub, None, now + 200).await;
        assert!(can_skip(now + 230), "the next tick must skip both 2,500-thread loops");
        returns(&hub, None, now + 230).await;
        assert!(can_skip(now + 260));

        eprintln!(
            "BENCH Target #4 settings::driver::returns (2,500 prefs): cold={cold_us:.1}us warm_memo={warm_us:.1}us speedup={:.1}x",
            cold_us / warm_us.max(0.01)
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
