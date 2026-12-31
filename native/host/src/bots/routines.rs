//! Routines and reminders. A routine is a prompt a bot
//! receives on a schedule or once; a reminder (kind "remind") is delivered to the person with no agent turn. The rules of time are clock.rs.
use super::clock::{when_independent, when_parse, Cron, TzRule, Zones, WHEN_TEXT};
use super::{far::gs, rpc::{err, now_s, ok, Bots}, sched_text::plan_of};
use super::world::{Routine, World};
use crate::agents::first::{self, Words};
use serde_json::{json, Value};
use std::sync::Arc;

/// Only new edits carry a boundary. Keep the previous wall slot on a wording
/// change (including the second pass through a daylight-saving hour).
pub(super) fn edited_plan(mut event: Value, old: Option<&Routine>, cron: &str, on: bool) -> Value {
    if let Some(r) = old.filter(|r| r.on && on && !cron.is_empty()) {
        if event["tz"] == r.tz && Cron::parse(cron) == Cron::parse(&r.cron) && r.once == 0 {
            event["keepSlot"] = json!(true);
        } else {
            event["after"] = event["at"].clone();
        }
    }
    event
}

/// What a routine's schedule or time asks for (RPick): the cron line ("" for a one-time routine), the UTC instant of a one-time one (0: repeats) and its zone
#[derive(Debug, PartialEq)]
pub enum Pick { Plan { cron: String, once: u64, tz: String }, Bad(String) }

/// Bots.plan.tz: none = what it was (a new routine: the person's), "machine" = the machine's own offset (stored as ""), "person", or a zone name
fn plan_tz(arg: &str, is_new: bool, cur: &str) -> Option<String> {
    if arg.is_empty() { Some(if is_new { "person".into() } else { cur.into() }) } else if arg == "machine" { Some(String::new()) } else if arg == "person" { Some("person".into()) } else if Zones::valid(arg) { Some(arg.into()) } else { None }
}
/// Bots.plan: the plan for a routine from its arguments (`ex`: the routine as it is, None when new or removed)
pub fn plan(z: &Zones, now: u64, tz_arg: &str, sch: &str, at: &str, ex: Option<&Routine>) -> Pick {
    let (sch, at) = (sch.trim(), at.trim());
    let Some(tz) = plan_tz(tz_arg.trim(), ex.is_none(), ex.map_or("", |r| r.tz.as_str())) else { return Pick::Bad("that is not a time zone name (like Europe/Helsinki; or person, or machine)".into()) };
    match (sch.is_empty(), at.is_empty()) {
        (true, true) => Pick::Bad("give a schedule (every 15m, daily 09:30...) or a one-time time (at)".into()),
        (false, false) => Pick::Bad("give a schedule or a time (at), not both".into()),
        (false, true) => if Cron::parse(sch).is_some() { Pick::Plan { cron: Cron::text(sch), once: 0, tz } }
            else { Pick::Bad("I can't read that schedule (try: every 15m, daily 09:30, weekdays 08:00, @hourly, or a cron line), or give a one-time time with at".into()) },
        (true, false) => {
            // Bots.plan.read: a legacy routine's wall time is read in the machine's zone
            let read = if tz.is_empty() { z.settings.get("tz.machine").map(|v| v.into_owned()).unwrap_or_default() } else { tz.clone() };
            let rule = z.rule_of(&read).or_else(|| if when_independent(at) { Some(TzRule::utc0()) } else { None });
            match rule {
                // the app's one "When" box sends what is no schedule as a time: words that ask for a repeat are told how a repeat is written, not how a date is
                Some(r) => match when_parse(at, now, &r) { Some(t) => Pick::Plan { cron: String::new(), once: t, tz }, None => Pick::Bad(if repeats(at) { REPEAT_TEXT.to_string() } else { format!("I can't read that time. {WHEN_TEXT}") }) },
                None => Pick::Bad("I don't have that time zone's rules yet; try again in a minute (or give the time with its offset, or as in 20m)".into()),
            }
        }
    }
}
/// what a time that cannot be read is told when it asks for a repeat
const REPEAT_TEXT: &str = "I can't read that schedule. I can read: every 15m, every 2 hours, hourly, daily 09:30, weekdays 08:00, or a cron line.";
/// Bots.plan.repeats: the text asks for something that repeats (its first word says so)
fn repeats(at: &str) -> bool { let l = at.trim().to_lowercase(); let w = l.split(' ').next().unwrap_or(""); ["every", "each", "daily", "hourly", "weekly", "monthly", "weekdays", "weekends", "nightly"].contains(&w) || w.starts_with('@') }
/// Alert.text: one line, cut to max characters
pub(super) fn alert_text(t: &str, max: usize) -> String { t.trim().chars().take(max).map(|c| if c == '\t' || c == '\n' { ' ' } else { c }).collect() }
/// the machine's offset at `now` for legacy routines (Tz{off, east}): from the zone the hub logged, else UTC
pub fn machine_off(z: &Zones, now: u64) -> (u64, bool) {
    let mz = z.settings.get("tz.machine");
    let o = z.rule(mz.as_deref().unwrap_or("UTC")).unwrap_or_else(TzRule::utc0).off(now).off; (o.unsigned_abs(), o >= 0)
}

/// A mail a firing files instead of delivering (the mailroom is on, or the bot is the uberbot: Mail.funnel)
pub struct Filing { pub origin: super::mail::Origin, pub to: String, pub text: String, pub msg: String }
impl Filing {
    fn owed(&self, now: u64) -> Value { json!({"$":"SettingSet","key":first::key(first::MAIL, &self.msg),"value":json!({"from":self.origin.from,"kind":self.origin.kind,"ref":self.origin.r#ref,"to":self.to,"text":self.text}).to_string(),"at":now}) }
    fn read(msg: &str, v: &str) -> Option<Filing> { let v: Value = serde_json::from_str(v).ok()?; let g = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Some(Filing { origin: super::mail::Origin::new(&g("from"), &g("kind"), &g("ref")), to: g("to"), text: g("text"), msg: msg.into() }) }
}
/// One delivery a firing makes after its events are logged
pub struct Wake { pub thread: String, pub msg: String, pub text: String, pub origin: Option<(String, String, String)> }

/// The threads a routine's message is on its way to now (each once for every message).
pub(super) type WakingUp = std::sync::Mutex<Vec<String>>;
struct WakeUp<'a> { set: &'a WakingUp, thread: String }
impl<'a> WakeUp<'a> { fn new(set: &'a WakingUp, thread: &str) -> Self { set.lock().unwrap_or_else(|e| e.into_inner()).push(thread.into()); WakeUp { set, thread: thread.into() } } }
impl Drop for WakeUp<'_> { fn drop(&mut self) { let mut g = self.set.lock().unwrap_or_else(|e| e.into_inner()); if let Some(i) = g.iter().position(|t| *t == self.thread) { g.remove(i); } } }
/// A routine that fired: the wake to deliver, if it has one.
type Fired<'a> = Option<(WakeUp<'a>, Wake)>;

pub(super) fn unknown_zone(zone: &str, lang: &str) -> String {
    crate::present::layout::catalog_text("routine.zone.unknown", lang).unwrap().replace("{zone}", zone)
}

#[derive(Default)]
pub(crate) struct ScheduleChanged(tokio::sync::Notify);
impl ScheduleChanged {
    /// Compare consecutive samples so a busy runtime, a backward adjustment or
    /// a clock that keeps ticking during suspend does not look like a wake.
    pub(crate) fn check_clock(&self, last: &mut (u64, std::time::Instant), now: (u64, std::time::Instant)) {
        let (wall, elapsed) = std::mem::replace(last, now);
        if now.0.saturating_sub(wall) as u128 > now.1.duration_since(elapsed).as_millis() + 60_000 {
            self.0.notify_one();
        }
    }
}
impl crate::api::Observer for ScheduleChanged {
    fn committed(&self, _: &Arc<crate::hub::Hub>, events: &[Value], _: u32) {
        if events.iter().any(|e| matches!(e["$"].as_str(), Some("RoutineSet" | "RoutinePlan" | "RoutineDeleted"))) {
            // A stored permit also covers a commit racing the scan or the sleep.
            self.0.notify_one();
        }
    }
}

impl Bots {
    // A cold rule cache is not evidence of a typo. Resolve an explicit name
    // before taking the world read lock, including aliases installed by the OS.
    pub(super) async fn ensure_zone(&self, arg: &str) -> Result<(), String> {
        let name = arg.trim();
        if matches!(name, "" | "person" | "machine") || !Zones::valid(name) { return Ok(()) }
        if (Zones { settings: &self.world_read().await.settings }).rule(name).is_some() { return Ok(()) }
        let zone = name.to_owned();
        let rule = tokio::task::spawn_blocking(move || crate::settings::zone::rule(&zone)).await.map_err(|e| e.to_string())?;
        if TzRule::parse(&rule).is_none() {
            return Err(unknown_zone(name, &self.hub.setting("lang").await.unwrap_or_default()));
        }
        self.hub.commit(&json!({"$":"SettingSet","key":format!("tz.rule.{name}"),"value":rule,"at":now_s()}))
            .await.map(|_| ()).map_err(|e| e.to_string())
    }

    /// bots.routine {bot, routine?, name, schedule|cron | at, tz?, prompt, on?, keep?}
    pub(super) async fn routine(&self, id: &Value, p: &Value) -> Vec<Value> {
        if p["keep"] != true {
            if let Err(e) = self.ensure_zone(gs(p, "tz")).await { return vec![err(id, &e)] }
        }
        let bot = gs(p, "bot");
        let _tx = self.tx_lock().await;
        let evs = {
            let w = self.world_read().await;
            if !w.live(bot) { return vec![err(id, "no such bot")] }
            let now = now_s(); let rid_in = gs(p, "routine");
            let rid = if rid_in.is_empty() { self.hub_id("o", now) } else { rid_in.to_string() };
            let name = p.get("name").and_then(Value::as_str).unwrap_or("routine");
            let prompt = gs(p, "prompt"); let on = p.get("on").and_then(Value::as_bool).unwrap_or(true);
            let ex = w.routines.get(rid_in).filter(|r| !r.deleted);
            if p.get("keep").and_then(Value::as_bool).unwrap_or(false) { // a toggle keeps the plan and the schedule as they are: only RoutineSet
                let cron = w.routines.get(rid_in).map_or("", |r| r.cron.as_str());
                w.also(now, vec![json!({"$":"RoutineSet","id":rid_in,"bot":bot,"name":name,"cron":cron,"prompt":prompt,"on":on,"at":now})])
            } else {
                let sch = if gs(p, "cron").is_empty() { gs(p, "schedule") } else { gs(p, "cron") };
                let z = Zones { settings: &w.settings };
                match plan(&z, now, gs(p, "tz"), sch, gs(p, "at"), ex) {
                    Pick::Bad(m) => return vec![err(id, &m)],
                    Pick::Plan { cron, once, tz } => {
                        let kind = w.routines.get(rid_in).map_or("", |r| r.kind.as_str());
                        w.also(now, vec![json!({"$":"RoutineSet","id":rid,"bot":bot,"name":name,"cron":cron,"prompt":prompt,"on":on,"at":now}),
                            edited_plan(json!({"$":"RoutinePlan","id":rid,"once":once,"tz":tz,"kind":kind,"at":now}), ex, &cron, on)])
                    }
                }
            }
        };
        self.commit_reply_pub(id, evs).await
    }

    /// The events a routine firing logs, and the message its bot hears. `Bots.fire`: a reminder is delivered to the person, a routine wakes its bot at hop 0.
    fn fire(&self, w: &World, r: &Routine, now: u64, i: usize, alert_prev: &str, notify_reminders: &str) -> Option<(Vec<Value>, Option<Wake>, Option<Filing>)> {
        let z = Zones { settings: &w.settings };
        let more = if r.once > 0 { vec![json!({"$":"RoutineDone","id":r.id,"at":now})] } else { let wall = plan_of(r).wall(&z, now); if wall > 0 { vec![json!({"$":"RoutineSlot","id":r.id,"slot":wall,"at":now})] } else { vec![] } };
        let fired = std::iter::once(json!({"$":"RoutineFired","id":r.id,"at":now})).chain(more);
        let bot = w.bot(&r.bot).filter(|b| !b.deleted);
        if r.kind == "remind" {
            let mut ev: Vec<Value> = vec![];
            if let Some(b) = bot { ev.push(json!({"$":"Reminded","id":r.id,"bot":b.id,"thread":b.thread,"text":r.prompt,"at":now})) }
            ev.extend(fired);
            let thread = bot.map_or("", |b| b.thread.as_str());
            let on = !matches!(notify_reminders, "off"); // Policy.on "reminders": default on
            let memory = alert_prev.split('\t').nth(2).unwrap_or("");
            let stamp = format!("{now}.{}", self.hub.store.len());
            let line = if on { format!("reminder\tremind-{}\t{memory}\t{stamp}\t{}", r.id, alert_text(&r.prompt, 500)) } else { format!("\t\t{memory}\t{stamp}\t") };
            ev.push(json!({"$":"SettingSet","key":format!("alert.{thread}"),"value":line,"at":now}));
            if let (true, Some(s)) = (on, crate::push::Source::reminder(w, r)) { ev.push(s.order(&format!("remind-{}-{now}", r.id), "reminder", thread, "", &r.prompt, now)) }
            return Some((ev, None, None));
        }
        let mut ev: Vec<Value> = fired.collect();
        if w.setting("mail.on", "off") == "on" || w.triage_owner(&r.bot) { // Bots.wake.origin: the mailroom files it, with the routine's id as its reference
            let filing = bot.map(|b| { ev.push(json!({"$":"BotWoke","bot":b.id,"hop":0,"at":now}));
                Filing { origin: super::mail::Origin::new(&format!("routine:{}", r.id), "routine", &r.id), to: format!("bot:{}", b.id), text: format!("[routine: {}]\n{}", r.name, r.prompt), msg: format!("m{now}-{}.{i}", self.hub.store.len()) } });
            return Some((ev, None, filing));
        }
        let wake = bot.map(|b| {
            ev.push(json!({"$":"BotWoke","bot":b.id,"hop":0,"at":now}));
            let text = format!("[routine: {}]\n{}", r.name, r.prompt);
            let k = Wake { thread: b.thread.clone(), msg: format!("m{now}-{}.{i}", self.hub.store.len()), origin: Some((format!("routine:{}", r.name), "routine".into(), r.name.clone())), text };
            // owed from the commit that says the routine ran: a hub that ends before the bot has it delivers it at its next start (agents/first.rs)
            ev.push(Words { origin: k.origin.clone(), ..Words::new(&k.text) }.ev(&k.thread, &k.msg, now));
            k
        });
        Some((ev, wake, None))
    }

    /// The firing of one routine: serialized by `tx_lock()`, with `bots.world` dropped before any IO, `commit_many`, or mail filing.
    /// None: it does not fire. The bot's wake is the caller's to deliver (`wake_bot`), once it has let `tx_lock()` go: a bot that takes its time must hold up nobody's room.
    async fn fire_commit(&self, tx: &tokio::sync::MutexGuard<'_, ()>, r: &Routine, now: u64, i: usize, gate: Option<u64>) -> Result<Option<Fired<'_>>, String> {
        let th = if r.kind == "remind" {
            let w = self.world_read().await;
            w.bot(&r.bot).map(|b| b.thread.clone()).unwrap_or_default()
        } else {
            String::new()
        };
        let alert_prev = if r.kind == "remind" { self.hub.setting(&format!("alert.{th}")).await.unwrap_or_default() } else { String::new() };
        let nr = self.hub.setting("notify.reminders").await.unwrap_or_default();
        let (ev, wake, filing) = {
            let w = self.world_read().await;
            let Some((mut ev, wake, filing)) = self.fire(&w, r, now, i, &alert_prev, &nr) else { return Ok(None) };
            if let Some(slot) = gate { // the uberbot's routine: a "fired" op tells the other machines which slot ran (Bots.tick.uber)
                ev.extend(w.ops(now, &[super::uber::b_fired(&super::uber::gid(&w.me(), &r.id), slot)]));
            }
            (ev, wake, filing)
        };
        let mut ev = ev; if let Some(f) = &filing { ev.push(f.owed(now)) }
        self.hub.commit_many(&ev).await.map_err(|e| format!("{e:#}"))?;
        if let Some(f) = filing { self.file_fired(tx, now, &f).await }
        Ok(Some(wake.map(|k| (WakeUp::new(&self.waking_up, &k.thread), k))))
    }
    /// The mail of a routine that fired: filed, and owed no longer, in one commit. One that could not be filed stays owed for the next start.
    async fn file_fired(&self, tx: &tokio::sync::MutexGuard<'_, ()>, now: u64, f: &Filing) {
        match self.file_operational_tx(tx, now, &f.origin, &f.to, &f.text, &f.msg, "", vec![first::done(first::MAIL, &f.msg, now)]).await {
            Ok(true) => {}
            Ok(false) => { let _ = self.hub.commit(&first::done(first::MAIL, &f.msg, now)).await; } // it was filed before
            Err(e) => eprintln!("bots: could not file a mail: {e}"),
        }
    }
    /// The mails the last run of this hub fired and did not file.
    pub(crate) async fn file_owed(&self) {
        if crate::copy::on() || crate::guard::safe() { return }
        if !self.hub.setting("home.switching").await.unwrap_or_default().is_empty() { return } // a move cut short: whose they are is not known yet
        let prefix = first::key(first::MAIL, "");
        let owed = { let w = self.world_read().await; w.settings.entries_with_prefix(&prefix) };
        for (k, v) in owed.into_iter().filter(|(_, v)| !v.is_empty()) {
            let Some(msg) = k.strip_prefix(&prefix) else { continue }; let tx = self.tx_lock().await; let now = now_s();
            match Filing::read(msg, &v) {
                Some(f) if self.world_read().await.live(f.to.strip_prefix("bot:").unwrap_or("")) => self.file_fired(&tx, now, &f).await,
                _ => { let _ = self.hub.commit(&first::done(first::MAIL, msg, now)).await; }
            }
        }
    }
    async fn wake_bot(&self, f: Fired<'_>) { if let Some((_up, k)) = f { let _ = self.inbox_deliver(&k).await; } }

    /// Only the local Run again action supplies the last firing the person saw.
    pub(super) async fn routine_run(&self, id: &Value, routine: &str, again: Option<u64>) -> Vec<Value> {
        let tx = self.tx_lock().await;
        let now = now_s();
        let (r, is_uber, th) = {
            let w = self.world_read().await;
            let Some(r) = w.routines.get(routine).cloned().filter(|r| !r.deleted && match again {
                None => !r.done,
                // Under the firing lock, a second press cannot repeat the same slot.
                Some(last) => r.done && r.once > 0 && r.last == last && now != last,
            }) else { return vec![err(id, "That routine is done or removed; edit its time to schedule it again.")] };
            let th = w.bot(&r.bot).map(|b| b.thread.clone()).unwrap_or_default();
            let is_uber = w.uber_is(&r.bot);
            (r, is_uber, th)
        };
        // a second Run while its turn still runs: nothing more (the row says it is running); checked outside `bots.world` so `state.read` is never nested.
        // or its message is still on its way to the bot
        let up = super::api::turn_running(&th) || self.waking_up.lock().unwrap_or_else(|e| e.into_inner()).contains(&th);
        if !is_uber && super::api::routine_running(up, r.last, now) { return vec![ok(id)] } // (the uberbot's run in a mail lane of its own, and queues)
        let fired = self.fire_commit(&tx, &r, now, 0, None).await; drop(tx);
        match fired { Ok(f) => { if let Some(f) = f { self.wake_bot(f).await } vec![ok(id)] } Err(e) => vec![err(id, &e)] }
    }

    /// Bots.tick.routines: every routine due at `now` runs once. Each is decided on the world the one before it left (Bots.tick.state): an uberbot's op counter moves within a tick,
    /// and a routine overdue by hours is one firing: its `last` moves to now, and for the uberbot the slot it answers is the next after the last run, so it never fires per missed minute.
    pub async fn tick_at(&self, now: u64) -> usize {
        if crate::copy::on() { return 0 } // a hub on a copy of a log fires no routine, reminder or wake
        // Snapshot settings (`DiskMap`, cheap Arc clone) and live routines under a brief `world_read()` so all
        // `DiskMap` preads (`Zones::rule`) and cron evaluations run outside `bots.world`.
        let (settings, candidates): (crate::ckpt::DiskMap, Vec<(String, Routine)>) = {
            let w = self.world_read().await;
            let v = w.routines.iter()
                .filter(|(_, r)| !r.deleted && !r.done && r.on && (r.bot.is_empty() || w.live(&r.bot)))
                .map(|(k, r)| (k.clone(), r.clone()))
                .collect();
            (w.settings.clone(), v)
        };
        let mut ids: Vec<String> = {
            let z = Zones { settings: &settings }; let (mo, me) = machine_off(&z, now);
            candidates.into_iter()
                .filter(|(_, r)| plan_of(r).due(&z, now, mo, me))
                .map(|(k, _)| k)
                .collect()
        };
        ids.sort(); // Map.values: by id, pre-filtered to due routines so idle minutes acquire tx_lock zero times
        let mut n = 0;
        for (i, id) in ids.iter().enumerate() {
            let tx = self.tx_lock().await;
            let check = {
                let w = self.world_read().await;
                let Some(r) = w.routines.get(id).filter(|r| !r.deleted && !r.done && r.on).cloned() else { continue };
                if !r.bot.is_empty() && !w.live(&r.bot) { continue }
                let uber = w.uber_is(&r.bot);
                let gid = if uber { super::uber::gid(&w.me(), &r.id) } else { String::new() };
                (r, uber, gid, w.settings.clone())
            };
            let (r, uber, gid, cur_settings) = check;
            let (is_due, slot) = {
                let z = Zones { settings: &cur_settings }; let (mo, me) = machine_off(&z, now);
                if !plan_of(&r).due(&z, now, mo, me) { (false, 0) }
                else { (true, if uber { plan_of(&r).slot_next(&z, mo, me) } else { 0 }) }
            };
            if !is_due { continue }
            if uber && !self.world_read().await.fires(&gid, slot) { continue }
            let fired = self.fire_commit(&tx, &r, now, i, uber.then_some(slot)).await; drop(tx);
            if let Ok(Some(f)) = fired { self.wake_bot(f).await; n += 1 } // one after the other, as before: only the lock is free meanwhile
        }
        n
    }

    /// Mail.due: with the mailroom on, a snooze that is over reopens its conversation unread
    pub async fn mail_due(&self, now: u64) {
        if crate::copy::on() { return }
        // Skip the transaction when mail is off. It can also be switched off
        // while we wait for the transaction, so check again with the due list.
        let on = |settings: crate::ckpt::DiskMap| settings.get("mail.on").as_deref() == Some("on");
        let settings = { self.world_read().await.settings.clone() };
        if !on(settings) { return }
        let _tx = self.tx_lock().await;
        let (due, settings) = {
            let w = self.world_read().await;
            (w.mail.due(now), w.settings.clone())
        };
        if due.is_empty() || !on(settings) { return }
        let evs: Vec<Value> = due.into_iter().map(|m| json!({"$":"MailMarked","bot":m.bot,"conv":m.conv,"status":"unread","seen":m.seen,"until":0,"at":now})).collect();
        if let Err(e) = self.hub.commit_many(&evs).await { eprintln!("mail: {e:#}") }
    }
    /// The soonest instant after `now`, no later than `until`, a live routine is due (Sched.soon); 0: none
    pub async fn soon(&self, now: u64, until: u64) -> u64 {
        let (settings, routines): (crate::ckpt::DiskMap, Vec<Routine>) = {
            let w = self.world_read().await;
            let rs = w.routines.values().filter(|r| !r.deleted && !r.done && r.on).cloned().collect();
            (w.settings.clone(), rs)
        };
        let z = Zones { settings: &settings }; let (mo, me) = machine_off(&z, now);
        routines.iter().map(|r| plan_of(r).next(&z, now, mo, me)).filter(|t| *t > now && *t <= until).min().unwrap_or(0)
    }

    /// The minute tick, and a wake for a routine whose time comes between two ticks
    pub fn start_ticker(self: &Arc<Self>) {
        if crate::copy::on() || crate::guard::safe() { return } // nothing runs by itself on a copy of a log, or in safe mode
        self.start_ticker_with(now_s);
    }
    pub(super) fn start_ticker_with(self: &Arc<Self>, now_s: impl Fn() -> u64 + Send + 'static) {
        let changed = self.hub.schedule_changed.clone();
        self.hub.register_observer(changed.clone());
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut minute = (now_s() / 60 + 1) * 60;
            loop {
                let Some(b) = me.upgrade() else { return };
                let now = now_s();
                if minute > now + 60 { minute = (now / 60 + 1) * 60; }
                let at = match b.soon(now, minute).await { 0 => minute, t => t };
                drop(b);
                tokio::select! {
                    _ = changed.0.notified() => {}
                    _ = tokio::time::sleep(std::time::Duration::from_secs(at.saturating_sub(now_s()))) => {}
                }
                let Some(b) = me.upgrade() else { return };
                let now = now_s();
                // A deadline may already have passed during the commit.
                b.tick_at(now).await;
                // A jump of over a minute crosses this deadline too. If an edit
                // or the timer got here first, do the minute work only once.
                if now < minute { continue }
                minute = (now / 60 + 1) * 60;
                b.mail_due(now_s()).await;
                b.queues_due().await;
                b.done_tick().await;
                b.rooms_due(now_s()).await;
                b.swarm_tick(now_s()).await;
                { let b = b.clone(); tokio::spawn(async move { b.far_behind_tick().await }); } // (a machine that is away answers late or not at all)
                b.uber_heal(now_s()).await;
                b.uber_init(now_s()).await;
                b.focus_tick(now_s()).await;
            }
        });
    }
}

#[tokio::test]
async fn wake_soon_only_signals_once_for_excess_wall_time() {
    use std::time::{Duration, Instant};
    use futures_util::FutureExt;
    let changed = ScheduleChanged::default();
    let start = Instant::now();
    let mut last = (900_000, start);
    for (wall, elapsed, signalled) in [
        (800_000, 1, false), // set back
        (920_000, 121, false), // elapsed time kept going too
        (981_000, 122, false), // exactly 60 s beyond elapsed time
        (1_042_001, 123, true),
        (1_043_001, 124, false),
    ] {
        changed.check_clock(&mut last, (wall, start + Duration::from_secs(elapsed)));
        assert_eq!(changed.0.notified().now_or_never().is_some(), signalled);
    }
}
