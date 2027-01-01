//! `shown.thread` entries, as the helper draws them, from the
//! page rows the hub reads out of its index. Pure: rows in, JSON out. `None` is "not ported": anything this first cut does not reproduce
//! exactly (images, chat rows, reminders, thoughts, design steps, terminals, reviews, API errors, restart rows, attachments, other time zones,
//! stop/fail marks, rows sent to another thread) makes the caller fall to the helper, so a `Some` is always the helper's answer.
use crate::{md, stamp};
use crate::session::composer::mention::try_refs;
use super::tz::Rule;
use serde_json::{json, Value};
use std::collections::HashMap;

/// the page rows are [seq ord id thread src kind role akind text at], newest first
#[derive(Clone, Debug)]
pub struct Ent { pub id: String, pub msg: bool, pub role: String, pub akind: String, pub text: String, pub at: u64 }

/// the rows the page holds (the helper draws the newest 32), oldest first; None for a row this port does not draw
#[cfg(test)]
pub fn ents(rows: &[Value], thread: &str) -> Option<Vec<Ent>> {
    page_ents(&rows[..rows.len().min(32)], thread)
}
fn page_ents(rows: &[Value], thread: &str) -> Option<Vec<Ent>> {
    #[inline]
    fn cell_owned(r: &Value, i: usize) -> String {
        match r.get(i) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        }
    }
    #[inline]
    fn cell_eq(r: &Value, i: usize, want: &str) -> bool {
        match r.get(i) {
            Some(Value::String(s)) => s == want,
            Some(Value::Number(n)) => n.to_string() == want,
            _ => want.is_empty(),
        }
    }
    #[inline]
    fn cell_u64(r: &Value, i: usize) -> Option<u64> {
        match r.get(i) {
            Some(Value::Number(n)) => n.as_u64(),
            Some(Value::String(s)) => s.parse().ok(),
            _ => None,
        }
    }
    let cap = rows.len();
    let mut raw: Vec<(String, Ent)> = Vec::with_capacity(cap);
    for r in rows {
        if !cell_eq(r, 3, thread) { continue } // a row this thread sent into another thread: not shown here (a gap in a key, not a refused screen); one another thread sent here is
        // (its `src`): a subthread's, a bot's or the uberbot's message is a message of this thread, and it is what cut into the turn
        let msg = match r.get(5).and_then(Value::as_str) { Some("msg") => true, Some("act") => false, _ => return None };
        let at = cell_u64(r, 9)?;
        let id = cell_owned(r, 2);
        let text = if msg {
            match r.get(8) {
                Some(Value::String(s)) => crate::settings::order::pay_shown(s),
                Some(Value::Number(n)) => crate::settings::order::pay_shown(&n.to_string()),
                _ => String::new(),
            }
        } else {
            cell_owned(r, 8)
        };
        raw.push((cell_owned(r, 0), Ent { id, msg, role: cell_owned(r, 6), akind: cell_owned(r, 7), text, at }));
    }
    raw.reverse();
    let mut has_dup = false;
    let mut counts: HashMap<&str, usize> = HashMap::with_capacity(raw.len());
    for (_, e) in &raw {
        if !e.id.is_empty() {
            let n = counts.entry(e.id.as_str()).or_insert(0);
            *n += 1;
            if *n > 1 { has_dup = true; }
        }
    }
    let v = if !has_dup {
        drop(counts);
        raw.into_iter().map(|(_, e)| e).collect()
    } else {
        let dup_ids: std::collections::HashSet<String> = counts
            .into_iter()
            .filter_map(|(k, n)| (n > 1).then(|| k.to_string()))
            .collect();
        raw.into_iter().enumerate().map(|(idx, (seq, mut e))| {
            if !e.id.is_empty() && dup_ids.contains(&e.id) {
                let tag = if seq.is_empty() { idx.to_string() } else { seq };
                e.id = format!("{}@{tag}", e.id);
            }
            e
        }).collect()
    };
    Some(v)
}

/// Disambiguate any duplicate ids in `es` (defense in depth for callers that build `Ent`s without `ents()`).
fn dedup_ids(es: &mut [Ent]) {
    let mut has_dup = false;
    let mut counts: HashMap<&str, usize> = HashMap::with_capacity(es.len());
    for e in es.iter() {
        if !e.id.is_empty() {
            let n = counts.entry(e.id.as_str()).or_insert(0);
            *n += 1;
            if *n > 1 { has_dup = true; }
        }
    }
    if !has_dup { return }
    let dup_ids: std::collections::HashSet<String> = counts
        .into_iter()
        .filter_map(|(k, n)| (n > 1).then(|| k.to_string()))
        .collect();
    let mut seen: HashMap<String, usize> = HashMap::with_capacity(dup_ids.len());
    for e in es.iter_mut() {
        if !e.id.is_empty() && dup_ids.contains(&e.id) {
            let n = seen.entry(e.id.clone()).or_insert(0);
            *n += 1;
            e.id = format!("{}#{n}", e.id);
        }
    }
}

/// Structured presentation of a non-person incoming message (inter-thread relay, delegated task report, launched thread report, or system notice).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    pub category: &'static str,
    pub label: String,
    pub meta: String,
    pub from: String,
    pub tone: &'static str,
    pub body: String,
}

impl Incoming {
    pub fn mobile_label(&self) -> String {
        if self.meta.is_empty() { self.label.clone() } else { format!("{} · {}", self.label, self.meta) }
    }
}

/// Parse a delegated task report (`[Backplane] Delegated task <id> (<prov/model>) <word>:\n\n<summary>`).
fn parse_delegated_task(id: &str, text: &str) -> Option<Incoming> {
    let rest = text.strip_prefix("[Backplane] Delegated task ")?;
    let (head, body) = match rest.split_once('\n') {
        Some((h, b)) => (h.trim(), b.trim_start_matches(['\r', '\n']).to_string()),
        None => (rest.trim(), String::new()),
    };
    let head = head.strip_suffix(':').unwrap_or(head).trim();
    let (meta, word) = if let (Some(lp), Some(rp)) = (head.find('('), head.rfind(')')) {
        if rp > lp {
            (head[lp + 1..rp].trim().to_string(), head[rp + 1..].trim().to_string())
        } else { (String::new(), "finished".to_string()) }
    } else {
        (String::new(), "finished".to_string())
    };
    let word = if word.is_empty() { "finished".to_string() } else { word };
    let tone = if matches!(word.as_str(), "failed" | "interrupted") { "error" } else { "info" };
    let label = format!("Delegated task {word}");
    let body = if body.is_empty() { head.to_string() } else { body };
    Some(Incoming { category: "task", label, meta, from: crate::model::link_from(id).to_string(), tone, body })
}

/// Parse a launched thread report (`[Backplane] Launched thread "<title>" (<tid>) <status>:\n\n<body>`).
fn parse_launched_thread(id: &str, text: &str) -> Option<Incoming> {
    let rest = text.strip_prefix("[Backplane] Launched thread ")?;
    let (head, body) = match rest.split_once('\n') {
        Some((h, b)) => (h.trim(), b.trim_start_matches(['\r', '\n']).to_string()),
        None => (rest.trim(), String::new()),
    };
    let head = head.strip_suffix(':').unwrap_or(head).trim();
    let mut from = crate::model::link_from(id).to_string();
    let (title, status) = if let Some(after_q) = head.strip_prefix('"') {
        if let Some((t, tail)) = after_q.split_once('"') {
            let tail = tail.trim();
            if let Some(after_lp) = tail.strip_prefix('(') {
                if let Some((tid, st)) = after_lp.split_once(')') {
                    if from.is_empty() { from = tid.trim().to_string(); }
                    (t.to_string(), st.trim().to_string())
                } else { (t.to_string(), tail.to_string()) }
            } else { (t.to_string(), tail.to_string()) }
        } else { (String::new(), head.to_string()) }
    } else { (String::new(), head.to_string()) };
    let tone = if status.contains("failed") || status.contains("interrupted") { "error" } else { "info" };
    let label = if title.is_empty() { "Launched thread".to_string() } else { format!("Launched thread · {title}") };
    let body = if body.is_empty() { head.to_string() } else { body };
    Some(Incoming { category: "launch", label, meta: status, from, tone, body })
}

/// The person's code review as the Diff page sent it (files/rv.rs `review.code` send, review::packet): a card that says what it is, its
/// Markdown (each comment's `file:lines`, its diff lines, its text) rendered, with any note the person wrote before it.
fn parse_review_packet(text: &str) -> Option<Incoming> {
    let head = crate::files::kicad::review::PACKET_HEAD;
    let at = if text.starts_with(head) { 0 } else { text.find(&format!("\n\n{head}"))? + 2 };
    let (note, rest) = (text[..at].trim(), &text[at + head.len()..]);
    let (meta, body) = rest.split_once('\n').unwrap_or((rest, ""));
    let body = if note.is_empty() { body.trim().to_string() } else { format!("{note}\n\n{}", body.trim()) };
    Some(Incoming { category: "review", label: "Code review".to_string(), meta: meta.trim().to_string(), from: String::new(), tone: "info", body })
}

/// Classify a message as an incoming inter-thread / delegated-task / system card, or `None` for normal person & assistant messages.
pub fn incoming_info(id: &str, role: &str, text: &str) -> Option<Incoming> {
    if role == "assistant" { return None }
    if role == "user" && text.starts_with(CARRY) { return None }
    let from = crate::model::link_from(id);
    if role == "user" { if let Some(inc) = parse_review_packet(text) { return Some(inc) } }
    if role == "user" && crate::state::fam::ext::direct(id, text) { return None }
    if let Some(inc) = parse_delegated_task(id, text) { return Some(inc) }
    if let Some(inc) = parse_launched_thread(id, text) { return Some(inc) }
    let kind = crate::state::fam::ext::classify_kind(from, id, text);
    if role == "system" {
        let clean = text.strip_prefix("[Backplane] ").unwrap_or(text).trim().to_string();
        let label = match kind {
            "task" => "Delegated task",
            "launch" => "Launched thread",
            "lock" => "Lock",
            "wake" => "Wake",
            _ => "System",
        }.to_string();
        let tone = if clean.contains("failed") || clean.contains("error") { "error" } else { "info" };
        return Some(Incoming { category: "system", label, meta: String::new(), from: from.to_string(), tone, body: clean });
    }
    // Non-person `role == "user"` (e.g. `thread_send` from a subthread/delegated task, bot, routine, hook, room, peer)
    let (label, body) = if let Some(rest) = text.strip_prefix("[message from ") {
        if let Some((who, b)) = rest.split_once(']') {
            (format!("From {}", who.trim()), b.trim_start_matches([' ', '\r', '\n']).to_string())
        } else { ("From subthread".to_string(), text.to_string()) }
    } else {
        let lbl = match kind {
            "thread" => "From subthread",
            "bot" => "From bot",
            "room" => "From room",
            "routine" => "Routine",
            "hook" => "Webhook",
            "wake" => "Wake",
            "lock" => "Lock",
            "deploy" => "Deploy",
            "peer" => "From peer",
            _ => "System",
        };
        (lbl.to_string(), text.to_string())
    };
    let cat = match kind {
        "thread" | "bot" | "room" | "peer" => "thread",
        "task" => "task",
        "launch" => "launch",
        _ => "system",
    };
    Some(Incoming { category: cat, label, meta: String::new(), from: from.to_string(), tone: "info", body })
}

fn tool(e: &Ent) -> bool { !e.msg && crate::model::fold_member(&e.role, &e.akind) }
/// A steer's own row (agents/rules.rs `steer_summary`: "Steered: <the message that cut in>"). It is the turn's bookkeeping, not what was said, so it sits in
/// the run of tool calls around it (or a run of its own), shut until the person opens it (Nov 30: two of them stood whole in Bub's chat and ran off its edge).
pub(crate) fn is_steer(e: &Ent) -> bool { !e.msg && e.role == "info" && e.akind == "steer" }
/// A steer's row of a log from before the hub left a private message's words out of it, in a bot's chat: what it says instead.
pub(crate) fn steer_said<'a>(role: &str, akind: &str, text: &'a str) -> &'a str {
    if role == "info" && akind == "steer" && text.strip_prefix("Steered: ").is_some_and(|t| bot_private("", "user", t)) { "Steered: the turn starts again" } else { text }
}
/// Run.detail: the most of one call's text an open run shows. The log keeps a call's summary (a command, a path, a steer's words), short by its writers'
/// own cuts; an older or another provider's row may be any size, and a row is laid out whole, so what is past this is counted, not drawn.
pub const DETAIL_MAX: usize = 4000;
/// `text` as an open run shows it: whole up to `DETAIL_MAX` characters, then how many were left out.
pub(crate) fn detail(text: &str) -> String {
    // (bytes first: a text of fewer bytes has fewer characters, and nearly every one does)
    if text.len() <= DETAIL_MAX { return text.to_string() }
    let Some((cut, _)) = text.char_indices().nth(DETAIL_MAX) else { return text.to_string() };
    format!("{}\n… ({} more characters)", text[..cut].trim_end(), text[cut..].chars().count())
}
fn todo(k: &str) -> bool { matches!(k, "TodoWrite" | "TaskCreate" | "TaskUpdate") }
/// Tool.short: "mcp__backplane__viewer_show" -> "viewer_show". A parts-search tool (the pcbparts server) is named for what it does, not
/// for the supplier whose catalogue it reads: its first word gives way to "parts" ("<supplier>_search" -> "parts_search").
fn short(k: &str) -> String {
    match k.strip_prefix("mcp__") {
        Some(r) => match r.find("__") {
            Some(i) if !r[i + 2..].is_empty() => { let (server, tool) = (&r[..i], &r[i + 2..]); if server == "pcbparts" { format!("parts_{}", tool.split_once('_').map_or(tool, |x| x.1)) } else { tool.to_string() } }
            _ => k.to_string() },
        None => k.to_string() }
}
pub(crate) fn shown_name(k: &str) -> String { if todo(k) { "To-do".into() } else if k == "halt" { "Stopped".into() } else { short(k) } } // halt: a turn ended out of memory or context (agents/halt.rs); the phones draw it as a note

#[path = "../../../activity.rs"]
mod activity;

/// A thought ends the previous running call. Steps and steers remain separate counts.
fn summary_refs(run: &[&Ent], live: bool) -> activity::Summary {
    let mut result = activity::Summary::default();
    let mut current: Option<&Ent> = None;
    for &e in run {
        match e.role.as_str() {
            THINK => { result.thinking = true; current = None; }
            "tool" => {
                result.calls += 1;
                current = Some(e);
                if result.names.len() < 4 && !todo(&e.akind) { result.name(short(&e.akind)); }
            }
            "step" => result.steps += 1,
            _ if is_steer(e) => result.steers += 1,
            _ => {}
        }
    }
    if let Some(last) = current.filter(|_| live) {
        let first: String = last.text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(160).collect();
        result.running = Some(if todo(&last.akind) || first.is_empty() || last.text == last.akind { shown_name(&last.akind) } else { first });
    }
    result
}

#[cfg(test)]
fn label(run: &[Ent], live: bool) -> String { let refs: Vec<&Ent> = run.iter().collect(); summary_refs(&refs, live).label() }

fn is_step(e: &Ent) -> bool { !e.msg && e.role == "step" }
/// Step.base: the design as it was before the edits (a thread's first step taken at a turn's start, or an older record that says only that it is first) is no change
pub(crate) fn step_base(e: &Ent) -> bool {
    is_step(e) && e.text.contains("\"p\":\"\"") && (e.text.contains("\"w\":\"start\"") || !e.text.contains("\"w\":"))
}
/// Hist.row: "Design change · board.kicad_pcb (new), power.kicad_sch (removed)"; a thread's first step reads "Design before the edits · "
pub(crate) fn step_row(e: &Ent) -> String {
    let Ok(v) = serde_json::from_str::<Value>(&e.text) else { return "Design change".into() };
    let files: Vec<String> = v["f"].as_array().map(|a| a.iter().filter_map(|l| l.as_str()).filter_map(|l| {
        let mut p = l.splitn(2, '\t'); let (st, rel) = (p.next()?, p.next()?); if st.is_empty() || rel.is_empty() { return None }
        Some(format!("{}{}", rel.rsplit('/').next().unwrap_or(rel), match st { "D" => " (removed)", "A" => " (new)", _ => "" })) }).collect()).unwrap_or_default();
    format!("{}{}", if v["p"].as_str().unwrap_or("").is_empty() { "Design before the edits · " } else { "Design change · " }, files.join(", "))
}

// ---- time (UTC only: a person's zone makes the caller fall to the helper) ----
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// days since 1970-01-01 -> (year, month 1..12, day)
fn civil(z: i64) -> (i64, usize, i64) {
    let z = z.saturating_add(719468); let era = z.div_euclid(146097); let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as usize, d)
}
fn hm(w: u64) -> String { format!("{:02}:{:02}", (w % 86400) / 3600, (w % 3600) / 60) }
/// Stamp.clock: "14:05" on the day it is now, "Tue 14 Nov 14:05" on another day of the same year,
/// and "Tue 14 Nov 2026 14:05" in another year, all on the wall clock of the person's zone.
pub(crate) fn clock(at: u64, now: u64, zone: &Rule) -> String {
    let (w, wn) = (zone.wall(at), zone.wall(now));
    if w / 86400 == wn / 86400 { return hm(w) }
    clock_day(at, now, zone)
}
/// Like [`clock`], always including the calendar day (used for lists like Ring notes where today's entries still show the date).
pub(crate) fn clock_day(at: u64, now: u64, zone: &Rule) -> String {
    let (w, wn) = (zone.wall(at), zone.wall(now));
    let days = (w / 86400) as i64; let (y, m, d) = civil(days);
    let (yn, _, _) = civil((wn / 86400) as i64);
    let dow = DAYS[(days.saturating_add(3).rem_euclid(7)) as usize];
    let mon = MONS[m.saturating_sub(1).min(11)];
    if now > 0 && y != yn {
        format!("{dow} {d} {mon} {y} {}", hm(w))
    } else {
        format!("{dow} {d} {mon} {}", hm(w))
    }
}
/// Restart.row: the row a turn the restart cut and carried on stands for, with when (the carry's own time, a moment after the hub came back)
/// The hub's own note that a turn the restart cut carries on (agents::carry_on), its row shown as `carry_row`
pub(crate) fn restart_note(e: &Ent) -> bool { !e.msg && e.akind == "restart" && e.text == "Continuing after the restart" }
pub(crate) fn carry_row(clock: &str) -> String { if clock.is_empty() { "Interrupted by a restart, picking up again".into() } else { format!("Interrupted by a restart at {clock}, picking up again") } }
fn took(s: u64) -> String {
    if s < 60 { format!("{s}s") } else if s < 3600 { format!("{}m {}s", s / 60, s % 60) } else { format!("{}h {}m", s / 3600, (s % 3600) / 60) }
}

static KEPT: std::sync::LazyLock<std::sync::Mutex<Blocks>> = std::sync::LazyLock::new(Default::default);

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
pub(crate) fn census(meter: &crate::memory_meter::Run) {
    timeline_cache().lock().unwrap().clear();
    meter.sample("without_timeline");
    *processed_blocks_cache().lock().unwrap() = Default::default();
    meter.sample("without_processed");
    *KEPT.lock().unwrap() = Default::default();
    meter.sample("without_markdown");
}


/// A message's Markdown as blocks. Every picture of a thread draws its page of messages again, and a posted message never changes, so the blocks of the
/// texts drawn lately are kept (`Blocks`): rendering them was half of the hub's work for one picture of a long thread, at every update and key press.
pub(crate) fn md_blocks(text: &str) -> Vec<Value> {
    let key = Blocks::key(text);
    if let Some(b) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).get(key) { return b }
    let b = md_fresh(text);
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).put(key, text.len(), &b);
    b
}
/// Parse markdown without consulting the block cache.
fn md_fresh(text: &str) -> Vec<Value> { md::nodes_json(&md::render(text)) }

/// The rendered blocks of the texts drawn lately, by the text's length and hash. Two generations: a text asked for again moves to the new one, and when
/// the new one is full (`MAX` texts or `MAX_BYTES` charged for rendered nodes) the old one is dropped, so what is kept is bounded and what is on show stays.
#[derive(Default)]
pub struct Blocks(crate::retained::Cache<(usize, u64), std::sync::Arc<[u8]>, { Blocks::MAX }, { Blocks::MAX_BYTES }>);
impl Blocks {
    pub const MAX: usize = 512;
    pub const MAX_BYTES: usize = 512 << 10;
    pub fn key(text: &str) -> (usize, u64) { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); text.hash(&mut h); (text.len(), h.finish()) }
    pub fn get(&mut self, key: (usize, u64)) -> Option<Vec<Value>> {
        let bytes = self.0.get(key)?;
        serde_json::from_slice(&bytes).ok()
    }
    pub fn put(&mut self, key: (usize, u64), len: usize, blocks: &[Value]) {
        self.0.evict(&key);
        if len > Self::MAX_BYTES || crate::json_budget::array_weight(blocks) > Self::MAX_BYTES {
            return;
        }
        if let Ok(bytes) = serde_json::to_vec(blocks) {
            let cost = len.max(bytes.len() + 32);
            self.0.put(key, bytes.into(), cost);
        }
    }
    #[cfg(test)]
    pub fn len(&self) -> usize { self.0.len() }
}

pub(crate) const CARRY: &str = "Backplane restarted while you were working. Continue where you left off.";
fn api_err(x: &str) -> bool { x.starts_with("API Error") }
fn white(s: &str) -> bool { s.chars().all(|c| matches!(c, ' ' | '\n' | '\r' | '\t')) }
/// A message only the agent reads: the hub's note to a buy thread's agent about the quote it posted (or could not), which the person sees as the
/// quote itself, and the note that a secret was saved (`/secret`, or an agent's request): the person saved it in a box, they posted nothing.
/// The window leaves it out; data/1 marks it `agentOnly` so the phones leave it out too, without reading its words.
/// What the agent is told once a secret is saved (settings/secret.rs), after the secret's handle `{"secret":…,"set":true}`.
pub const SAVED_NOTE: &str = " The person saved this secret in Backplane's vault. Use it by name with secret_run; you will never see its value.";
/// A `/give` handoff (commands/handoff.rs): the first words of the message the agent reads, the tone and kind of the activity that carries the card, and the card
/// back from that activity's text (None when it is not one).
pub const HANDOFF_HEAD: &str = "[Backplane] The user hands you work from the thread ";
pub const HANDOFF_TONE: &str = "handoff";
pub fn handoff_card(text: &str) -> Option<Value> { let v: Value = serde_json::from_str(text).ok()?; (v["from"].is_string() && v["refs"].is_array()).then_some(v) }
pub fn agent_only(role: &str, text: &str) -> bool {
    // a `/give` handoff: the agent reads the message, the person sees its card (the activity that carries it)
    (role == "user" && text.starts_with(HANDOFF_HEAD)) ||
    // a halt card's Resume (agents/halt.rs): the card says "Resumed"; the note is the agent's
    ((role == "user" || role == "system") && text == crate::agents::halt::RESUME_TEXT) ||
    (role == "user" && text.starts_with("{\"secret\":") && text.ends_with(SAVED_NOTE))
        || (role == "system" && text.strip_prefix("[Backplane] ").is_some_and(|r| [
            "The quote is posted in this thread. ",
            "The quote could not be worked out: ",
            "The files were not taken: ",
            "The person chose not to send the files (Not now).",
        ].iter().any(|h| r.starts_with(h))))
}
/// Bot.private: in a bot's conversation (the uberbot's chat, thread `bot_threads_has`), what the hub hands the bot is the bot's input, not the person's
/// chat: launched-thread and delegated-task reports, watched-work ends, mailroom and triage input, wake, routine and webhook prompts, messages from other
/// threads and bots, the hub's `[Backplane]` notes (retries, provider handovers, the mailroom's "told the person" note) and every system note. The
/// person sees their own messages (`classify_kind` "person", a peer, a room) and the bot's replies; and a launched thread that waits on them
/// (`launch::ask_note`) stays, since that one is theirs to answer. Marked `agentOnly` like `agent_only`: the window, shown.thread and the phones leave it out.
pub fn bot_private(id: &str, role: &str, text: &str) -> bool {
    if role == "assistant" { return false }
    let first = text.lines().next().unwrap_or("");
    if first.starts_with("[Backplane] Launched thread ") && first.contains(") needs the person: ") { return false }
    if role == "system" { return true }
    if ["[Backplane]", "[mail ", "[mailroom "].iter().any(|h| text.starts_with(h)) { return true }
    !matches!(crate::state::fam::ext::classify_kind(crate::model::link_from(id), id, text), "person" | "peer" | "room")
}
/// The hub's routine bookkeeping in a thread, which every client leaves out of the timeline (the log keeps it; agents read it with thread_read):
/// the snapshot before each turn (agents/snapguard.rs, files/snapshot.rs `Snap::line`; the user message's Restore to before this carries it
/// instead), a folder made a git repository, and the design files committed or recorded at a turn's end (agents/design.rs). A warning or an
/// error is never quiet, nor a commit line that says its push failed. Also the delivery bookkeeping of waiting messages (agents/codex.rs `ride_done`: "Delivered
/// with a new turn: N waiting message(s)", "Delivered with the steer: …"; Nov 20, a "ride Delivered with a new turn: 41 waiting message(s)" row in Bub's chat).
pub fn quiet_act(role: &str, akind: &str, text: &str) -> bool {
    if akind.starts_with("ride") && role == "info" { return text.starts_with("Delivered ") }
    if akind != "git" || role != "info" { return false }
    if snap_line(text).is_some() || text.starts_with("Made this folder a git repository") || text.starts_with("The snapshot of this project is taking more than") { return true }
    (text.starts_with("Committed ") || text.starts_with("Recorded ")) && text.contains(" design file") && !text.contains("not pushed")
}
/// What the timeline shows of the activities: quiet ones (`quiet_act`) left out, and a warning that says word for word what the last warning of its
/// kind said, with nothing else of that kind between (a snapshot line aside), left out too (a commit that fails the same way every turn warns once).
/// Error rows are never suppressed so failed turns and retries always show their failure.
#[derive(Default)]
pub struct Noise { last: HashMap<String, String> }
impl Noise {
    /// Whether this row shows (oldest first).
    pub fn shown(&mut self, msg: bool, role: &str, akind: &str, text: &str) -> bool {
        if msg || akind == "order" { return true } // what became of a Send: each is of its own
        if role == "warn" {
            let same = self.last.get(akind).is_some_and(|t| t == text);
            self.last.insert(akind.to_string(), text.to_string());
            return !same
        }
        if role == "error" {
            self.last.remove(akind);
            return true
        }
        // (a turn's snapshot comes between every two turns: it says nothing of the warning, so the warning stays said)
        if snap_line(text).is_none() { self.last.remove(akind); }
        !quiet_act(role, akind, text)
    }
}
/// A snapshot line's short info: the turn (0 in a line from before it was said), the short commit, where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapLine { pub turn: u64, pub commit: String, pub place: String }
/// The snapshot a `Snap::line` names; None for any other text.
pub fn snap_line(text: &str) -> Option<SnapLine> {
    let turn_of = |r: &str| -> Option<(u64, String)> {
        if let Some(r) = r.strip_prefix("this turn: ") { return Some((0, r.to_string())) }
        let r = r.strip_prefix("turn ")?; let (n, r) = r.split_once(": ")?; Some((n.parse().ok()?, r.to_string()))
    };
    if let Some(r) = text.strip_prefix("Snapshot before ") {
        let (turn, r) = turn_of(r)?; let (commit, r) = r.split_once(" (")?; let (place, _) = r.split_once(')')?;
        return Some(SnapLine { turn, commit: commit.to_string(), place: place.to_string() })
    }
    let r = text.strip_prefix("Nothing uncommitted before ")?;
    let (turn, r) = turn_of(r)?; let c = r.strip_prefix("it starts from ")?; let commit = c.split(['.', ' ']).next()?.to_string();
    Some(SnapLine { turn, commit, place: "nothing uncommitted: the last commit".into() })
}
/// Restore to before this, on the person's messages: each snapshot line goes to the newest message of the person's since the snapshot before it
/// (the message that started the turn; a follow-up queued during a turn starts the next). `rows` oldest first: (id, message, role, kind, text).
/// Answers message id -> `{turn, commit, info}` (`turn` 0: a line from before it named its turn; `thread.restore` finds it by `commit`).
pub fn restore_points<'a>(rows: impl IntoIterator<Item = (&'a str, bool, &'a str, &'a str, &'a str)>) -> HashMap<String, Value> {
    let (mut out, mut open) = (HashMap::new(), None::<&str>);
    for (id, msg, role, akind, text) in rows {
        if msg { if role == "user" && !agent_only(role, text) && !text.starts_with(CARRY) && crate::state::fam::ext::direct(id, text) { open = Some(id) } continue }
        if akind != "git" { continue }
        let Some(s) = snap_line(text) else { continue };
        if let Some(m) = open.take() {
            let info = format!("{}{} · {}", if s.turn > 0 { format!("Turn {} · ", s.turn) } else { String::new() }, s.commit, s.place);
            out.insert(m.to_string(), json!({"turn": s.turn, "commit": s.commit, "info": info}));
        }
    }
    out
}
/// Bot.backend: what starts a bot's turn that is not the person's (or a person's on a linked machine): the hub's notes, a restart's wake, a launched thread's
/// report, another bot, a room, a routine, a webhook, mail. The replies of such a turn are backend: no row of the person's chat, no alert. The bot speaks to
/// the person from it only through notify_person, whose text lands as a message of its own (id `tell:`).
pub fn input_backend(id: &str, role: &str, text: &str) -> bool {
    if role == "system" { return true }
    if role != "user" { return false }
    if ["[Backplane]", "[mail ", "[mailroom "].iter().any(|h| text.starts_with(h)) { return true }
    crate::state::fam::ext::classify_kind(crate::model::link_from(id), id, text) != "person"
}
/// Bot.told: a message the bot speaks to the person from a backend turn: notify_person's (`tell:<id>`) and the private mailroom's tell_person (`tell:<id>`, and
/// before Nov 11 `tell<digits>`, which the backend filter hid: those tells reached no one's screen). It always shows.
pub fn told_row(id: &str) -> bool { id.strip_prefix("tell").map_or(false, |r| r.starts_with(':') || r.starts_with(|c: char| c.is_ascii_digit())) }
/// The backend replies among `rows` (oldest first: (id, is a message, role, kind, text)); `before`: the turn running when the first row was written.
/// Whose a turn is: what the hub wrote on the input (`model::audience`). An older log has only the rows, and there a turn is the person's when any of the inputs that
/// started or steered it since the last reply is (several can run as one turn). A reply of `tell:` always shows.
pub fn backend_replies<'a>(rows: impl IntoIterator<Item = (&'a str, bool, &'a str, &'a str, &'a str)>, before: Turnk) -> std::collections::HashSet<String> {
    let (mut out, mut t) = (std::collections::HashSet::new(), before);
    for (id, msg, role, akind, text) in rows { if t.step(id, msg, role, akind, text) && msg && role == "assistant" && !told_row(id) { out.insert(id.to_string()); } }
    out
}
/// A row as the walk takes it.
pub fn turn_row(r: &crate::model::Row) -> (&str, bool, &str, &str, &str) { (&r.id, r.kind == "msg", &r.role, &r.akind, &r.text) }
/// The backend replies among `es` (oldest first, with disambiguated ids),
/// advancing `Turnk` across the page's lookahead rows (newest first) first so a user or
/// system message in the 17-row lookahead is never in a blind spot between `backendBefore` and `es`.
/// Answers also whether the turn after the last of them is a backend one, whose reply will be hidden too.
fn backend_replies_for_page(rows: &[Value], thread: &str, es: &[Ent], before: bool) -> (std::collections::HashSet<String>, bool) {
    let mut t = Turnk { backend: before, ..Default::default() };
    for r in rows.iter().rev() {
        if r.get(3).and_then(Value::as_str) != Some(thread) { continue }
        let cell = |i: usize| r.get(i).and_then(Value::as_str).unwrap_or("");
        t.step(cell(2), cell(5) == "msg", cell(6), cell(7), cell(8));
    }
    let mut out = std::collections::HashSet::new();
    for e in es {
        if t.step(&e.id, e.msg, &e.role, &e.akind, &e.text) && e.msg && e.role == "assistant" && !told_row(&e.id) {
            out.insert(e.id.clone());
        }
    }
    (out, t.backend)
}
/// The bot's replies on a desktop's page, and whether each shows
#[cfg(test)]
pub(crate) fn page_shows(page: &Value, thread: &str, before: bool) -> Vec<(String, bool)> {
    let rows = page["rows"].as_array().unwrap(); let n = (page["pageSize"].as_u64().unwrap() as usize).min(rows.len());
    let es = page_ents(&rows[..n], thread).unwrap(); let (hidden, _) = backend_replies_for_page(&rows[n..], thread, &es, before);
    es.iter().filter(|e| e.msg && e.role == "assistant").map(|e| (e.id.clone(), !hidden.contains(&e.id))).collect()
}
/// The state of that walk: whether the turn being written is a backend one, and whether a reply came since its last input.
/// `join`, right after an unmarked input of Backplane's: whether the turn that ran before it was a backend one. A steer's row behind it says that it joined that turn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turnk { pub backend: bool, pub fresh: bool, pub join: Option<bool> }
impl Turnk {
    /// Only poll the history read if the first message needs the prior state.
    pub(crate) async fn first_step(id: &str, role: &str, akind: &str, text: &str, history: impl std::future::Future<Output = Self>) -> Self {
        if let Some(person) = crate::model::audience(akind) { return Self { backend: !person, ..Self::default() } }
        // A person's input makes both branches of step's backend assignment false.
        if role == "user" && !text.starts_with(CARRY) && !input_backend(id, role, text) {
            return Self::default();
        }
        let mut prior = history.await;
        prior.step(id, true, role, akind, text);
        prior
    }

    /// one row; answers whether the turn is a backend one after it. What the hub wrote on it goes first: a worker's report that joined the person's turn after the
    /// bot had said something looks the same here as one that began a turn, and the answer to the person was hidden with it (#3950). The restart's carry (agents::carry_on) starts no turn of its own: it goes on
    /// with the turn the restart cut, so that turn stays whose it was (Dec 2: a person's turn that had already replied once was cut by a restart, and
    /// the carried turn's reply was hidden from Bub's chat as a backend one).
    pub fn step(&mut self, id: &str, msg: bool, role: &str, akind: &str, text: &str) -> bool {
        let join = self.join.take();
        if let Some(person) = crate::model::audience(akind) { self.backend = !person; self.fresh = false }
        else if !msg { if let Some(was) = join.filter(|_| role == "info" && akind == "steer") { self.backend = was } }
        else if role == "user" && text.starts_with(CARRY) { self.fresh = false }
        else if role == "user" || role == "system" { let b = input_backend(id, role, text); self.join = b.then_some(self.backend); self.backend = if self.fresh { b } else { self.backend && b }; self.fresh = false }
        else if role == "assistant" { self.fresh = true }
        self.backend
    }
}
#[tokio::test]
async fn bot_batch_first_message_matches_step_from_every_state() {
    let cases = [
        ("m", "user", "hello", true),
        ("m", "user", "", true),
        ("m", "user", "[message from person@peer] hello", true),
        ("m", "user", CARRY, false),
        ("m", "user", "[Backplane] note", false),
        ("m", "user", "[mail inbox] hello", false),
        ("m", "user", "[routine: daily]", false),
        ("t:thread:1", "user", "hello", false),
        ("m", "system", "hello", false),
        ("m", "assistant", "reply", false),
        ("m", "other", "hello", false),
    ];
    let (mut before, mut after) = (0, 0);
    for (id, role, text, skip) in cases {
        for backend in [false, true] {
            for fresh in [false, true] {
                let mut old = async { before += 1; Turnk { backend, fresh, join: None } }.await;
                old.step(id, true, role, "", text);
                let count = after;
                let history = async { after += 1; Turnk { backend, fresh, join: None } };
                let mut new = Turnk::first_step(id, role, "", text, history).await;
                assert_eq!(after - count, if skip { 0 } else { 1 }, "{id} {role} {text}");
                assert_eq!((new.backend, new.fresh), (old.backend, old.fresh));
                for (id, role, text, _) in cases.into_iter().rev() {
                    assert_eq!(new.step(id, true, role, "", text), old.step(id, true, role, "", text));
                    assert_eq!(new.fresh, old.fresh);
                }
            }
        }
    }
    assert_eq!((before, after), (44, 32));
}

/// Whether the turn being written now (the newest rows, newest first) is a backend one (false when no input is among them).
pub fn last_input_backend(rows: &[crate::model::Row]) -> bool { turn_of(rows).backend }
/// The walk's state after the newest rows (newest first).
pub fn turn_of(rows: &[crate::model::Row]) -> Turnk {
    turn_from(Turnk { fresh: true, ..Default::default() }, rows)
}
/// The walk goes on from `t` over the rows since (newest first).
pub fn turn_from(mut t: Turnk, rows: &[crate::model::Row]) -> Turnk {
    for (id, msg, role, akind, text) in rows.iter().rev().map(turn_row) { t.step(id, msg, role, akind, text); }
    t
}
/// Whether `rows` (newest first) say whose turn follows them, whatever came before: one has it written on it, or is the person's own message, or is another input after a
/// reply. (An unmarked report with no reply before it may have joined the person's turn.) A restart's carry goes on with what was before it.
pub fn names_turn(rows: &[crate::model::Row]) -> bool {
    let (mut said, mut began) = (false, false); // a reply since the last input; an input after one, which began a turn unless a steer's row follows it
    rows.iter().rev().map(turn_row).any(|(id, msg, role, akind, text)| {
        if crate::model::audience(akind).is_some() || (std::mem::take(&mut began) && (msg || akind != "steer")) { return true }
        if !msg { return false } if role == "assistant" { said = true; return false } if role != "user" && role != "system" { return false }
        let had = std::mem::take(&mut said); if role == "user" && text.starts_with(CARRY) { return false }
        began = had; !input_backend(id, role, text)
    })
}
/// `turn` at the start of a page, in the one word a desktop gets of it: whether its replies there are backend ones. What the word leaves out (a reply since the last input,
/// an input just before) counts for the page's first input alone, so with no reply ahead of that, the word is the state after it; the page's own walk then agrees.
pub fn backend_at(turn: Turnk, thread: &str, page: &[crate::model::Row]) -> bool {
    let mut rows: Vec<&crate::model::Row> = page.iter().filter(|r| r.thread == thread).collect(); rows.sort_by_key(|r| r.seq);
    let (mut t, mut input) = (turn, false);
    for (id, msg, role, akind, text) in rows.into_iter().map(turn_row) {
        if input && (msg || akind != "steer") { break }
        if msg && role == "assistant" { break }
        t.step(id, msg, role, akind, text); if input { break }
        input = msg || crate::model::audience(akind).is_some();
    }
    t.backend
}
/// The rows of `thread` older than `from`, newest first, as far back as they name the turn: a turn of a few dozen tool calls is longer than any page, and its reply must
/// not show for want of the report it began with. `read`: the rows before one, a page of them.
pub fn back_to_input(thread: &str, mut from: crate::model::Ent, mut read: impl FnMut(crate::model::Ent) -> Vec<crate::model::Row>) -> Vec<crate::model::Row> {
    let mut out: Vec<crate::model::Row> = vec![];
    while from.ord > 1 {
        let mut got = read(from); got.retain(|r| r.seq < from.seq as u64);
        let Some(oldest) = got.iter().min_by_key(|r| r.seq) else { break };
        from = crate::model::Ent { seq: oldest.seq as u32, ord: oldest.ord as u32 };
        got.retain(|r| r.thread == thread); got.sort_by(|a, b| b.seq.cmp(&a.seq)); let named = names_turn(&got); out.append(&mut got);
        if named { break }
    }
    out.sort_by(|a, b| b.seq.cmp(&a.seq)); out
}
/// `agent_only`, and in a bot's conversation `bot_private` too
pub fn hidden(bot: bool, id: &str, role: &str, text: &str) -> bool { agent_only(role, text) || (bot && bot_private(id, role, text)) }
/// Hub.order.note: Backplane's own note of an order's progress in its buy thread (settings/order.rs `progress`, ids "o:<order>:<status>")
fn hub_note(e: &Ent) -> bool { e.msg && e.role == "assistant" && e.id.starts_with("o:") }
fn blank(e: &Ent) -> bool { e.msg && ((e.role == "assistant" && white(&e.text)) || agent_only(&e.role, &e.text)) }
fn fold_shown_refs<'a>(es: &'a [Ent]) -> Vec<&'a Ent> {
    let (mut out, mut p, mut noise) = (Vec::with_capacity(es.len()), String::new(), Noise::default());
    for e in es {
        // A review card already contains its comments. Their hidden rows
        // cannot separate two otherwise adjacent activities.
        if !e.msg && crate::files::kicad::review::in_card(&e.role, &e.akind, &e.text) { continue }
        let b = blank(e);
        if !noise.shown(e.msg, &e.role, &e.akind, &e.text) { continue } // routine bookkeeping, a repeated warning (`Noise`)
        let dup = !e.msg && ((e.akind == "restart" && e.text == "Continuing after the restart" && p.starts_with(CARRY))
            || (api_err(&p) && e.role == "error" && e.akind == "result" && (e.text.trim().is_empty() || e.text.trim() == p.trim())));
        if !(b || dup) { out.push(e) }
        p = if b { p } else if e.msg && e.role == "assistant" { if api_err(&e.text) { e.text.clone() } else { String::new() } } else if e.msg && e.role == "user" { if e.text.starts_with(CARRY) { e.text.clone() } else { String::new() } } else { String::new() };
    }
    out
}
/// FO.ApiErr.say: a provider's API error as one sentence (English)
fn api_say(x: &str) -> String {
    let r = x[9..].trim(); let r = r.strip_prefix(':').map(str::trim).unwrap_or(r);
    let code: String = if r.chars().take(3).count() == 3 && r.chars().take(3).all(|c| c.is_ascii_digit()) { r.chars().take(3).collect() } else { String::new() };
    let body = r[code.len()..].trim();
    let o: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let ty = o["error"]["type"].as_str().unwrap_or("");
    let kind = if ty == "overloaded_error" || code == "529" { "overloaded" } else if ty == "rate_limit_error" || code == "429" { "rate" } else if ty == "api_error" || code.starts_with('5') { "server" } else if ty == "authentication_error" || code == "401" { "auth" } else { "other" };
    let msg = o["error"]["message"].as_str().or_else(|| o["message"].as_str()).map(str::to_string).unwrap_or_else(|| if body.starts_with('{') { String::new() } else { body.to_string() });
    let msg = msg.trim();
    let why = if kind == "other" && !msg.is_empty() { format!(": {}", msg.strip_suffix('.').unwrap_or(msg)) } else { String::new() };
    let head = match kind { "overloaded" => "Claude's API was overloaded", "rate" => "Claude's API hit its rate limit", "server" => "Claude's API had an internal error", "auth" => "Claude's API refused the sign-in", _ => "Claude's API answered with an error" };
    format!("{head}{} and ended the turn{why}.", if code.is_empty() { String::new() } else { format!(" ({code})") })
}


// ---- attachments and images ----
/// Att.split: the lines at the end of a message that are `[attachment: <path>]` (blank lines between them allowed) are its attachments; the rest is the body
pub(crate) fn att_split(text: &str) -> (String, Vec<String>) {
    let (body, paths) = crate::agents::inputs::split_attachments(text);
    (body.to_owned(), paths)
}
fn enc(s: &str) -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_') { (b as char).to_string() } else { format!("%{b:02X}") }).collect() }
/// Mob.chip: an attachment as a chip (its name without the upload key, whether it is an image, where the hub serves it)
pub(super) fn chip(path: &str) -> Value {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let parts: Vec<&str> = base.split('-').collect();
    let label = if parts.len() >= 2 { parts[1..].join("-") } else { base.to_string() };
    let ext = base.rsplit('.').next().unwrap_or("").to_lowercase();
    json!({"label": label, "path": path, "image": matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp"), "url": format!("/img?path={}", enc(path))})
}
pub(crate) fn images_for_paths(entry: &str, paths: &[String]) -> Vec<Value> {
    paths.iter().map(|p| json!({"path": p, "url": format!("/message-image?entry={}&path={}", enc(entry), enc(p))})).collect()
}
pub(crate) fn images(entry: &str, text: &str) -> Vec<Value> {
    images_for_paths(entry, &crate::files::mimg::paths_for_present(text))
}

/// `entries` of shown.thread for a plain page; `running`: the thread's turn runs; `open`: runs the person opened (the "fold:<id>" choices = "1");
/// `now_ms`: the request's clock.
/// `waiting`: the turn has ended but the thread still waits on work it started (subagents, background shells, watched jobs): its last reply says
/// "Waiting since", never "Finished" before it is.
#[cfg(test)]
pub fn entries(es: &[Ent], running: bool, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8) -> Option<Vec<Value>> { entries_w(es, running, false, "", open, now_ms, zone, marks, end) }
/// `unread`: the person's messages the agent has not read yet (the setting `wait.<thread>`, ids apart by spaces; agents/mod.rs Wait.line).
#[cfg(test)]
pub fn entries_w(es: &[Ent], running: bool, waiting: bool, unread: &str, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8) -> Option<Vec<Value>> {
    entries_w_with_blocks(es, None, running, waiting, unread, open, now_ms, zone, marks, end, &|t, _| md_blocks(t))
}
#[cfg(test)]
fn entries_w_with_blocks(es: &[Ent], boundary: Option<&str>, running: bool, waiting: bool, unread: &str, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8, render_blocks: &dyn Fn(&str, bool) -> Vec<Value>) -> Option<Vec<Value>> {
    // Hist.seen: the design as it was before is no row
    let mut seen: Vec<Ent> = es.iter().filter(|e| !step_base(e)).cloned().collect();
    dedup_ids(&mut seen);
    entries_w_with_blocks_deduped(seen.as_slice(), boundary, running, waiting, unread, open, now_ms, zone, marks, end, render_blocks)
}
#[derive(Clone, Copy, Default)]
struct SplitSliceCtx {
    intra_prefix: bool,
    is_tail: bool,
    tail_turn_start: Option<(u64, u8)>,
}

fn entries_w_with_blocks_deduped(es: &[Ent], boundary: Option<&str>, running: bool, waiting: bool, unread: &str, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8, render_blocks: &dyn Fn(&str, bool) -> Vec<Value>) -> Option<Vec<Value>> {
    entries_w_with_blocks_deduped_ctx(es, boundary, running, waiting, unread, open, now_ms, zone, marks, end, render_blocks, SplitSliceCtx::default())
}

fn entries_w_with_blocks_deduped_ctx(es: &[Ent], boundary: Option<&str>, running: bool, waiting: bool, unread: &str, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8, render_blocks: &dyn Fn(&str, bool) -> Vec<Value>, ctx: SplitSliceCtx) -> Option<Vec<Value>> {
    let restore = restore_points(es.iter().map(|e| (e.id.as_str(), e.msg, e.role.as_str(), e.akind.as_str(), e.text.as_str())));
    let vis: Vec<&Ent> = fold_shown_refs(es);
    let now = now_ms / 1000;
    // Stamp.ends over the page, oldest first in, walked newest first
    // a note Backplane posts in a buy thread (its order's progress: Paid, Ordered, Shipped) is no reply of the agent's: it ends no turn and says only its time
    let sx: Vec<stamp::E> = vis.iter().map(|e| if e.msg && (e.role == "user" || e.role == "system") { stamp::E::User { id: e.id.clone(), at: e.at } } else if e.msg && !hub_note(e) { stamp::E::Assistant { id: e.id.clone(), at: e.at } } else { stamp::E::Other }).collect();
    let ends: HashMap<String, u64> = if ctx.intra_prefix {
        stamp::ends_intra_prefix(&sx)
    } else if let Some((turn_at, _)) = ctx.tail_turn_start {
        stamp::ends_with_start(&sx, running, turn_at)
    } else {
        stamp::ends(&sx, running)
    };
    let tail_mark = ctx.tail_turn_start.map_or(0, |(_, m)| m);
    let stops = stops_refs(&vis, running || ctx.intra_prefix, if ctx.intra_prefix { 0 } else { end }, marks, tail_mark);
    // Stamp.waits.last: the newest reply, when it ends the last turn and the thread waits on its work
    let waits: Option<String> = if waiting && !running { vis.iter().rev().find(|e| e.msg && !hub_note(e)).filter(|e| e.role == "assistant" && stops.get(&e.id).copied().unwrap_or(0) == 0 && ends.contains_key(&e.id)).map(|e| e.id.clone()) } else { None };
    // Mob.imgs.seen: the images of the newest 30 replies are found
    let newest_replies: std::collections::HashSet<&str> = es.iter().rev().filter(|e| e.msg && e.role == "assistant").take(30).map(|e| e.id.as_str()).collect();
    let mut out = Vec::new(); let mut i = 0;
    let mut prior_open = false;
    while i < vis.len() {
        let e = vis[i];
        if tool(e) {
            let mut j = i + 1; while j < vis.len() && tool(vis[j]) && boundary != Some(vis[j].id.as_str()) { j += 1 }
            // the turn's newest run is live while the turn runs, follow-ups the person sent after it notwithstanding
            let run = &vis[i..j]; let live = running && vis[j..].iter().all(|e| e.msg && e.role == "user"); let id = &run[0].id;
            // The window keeps block anchors for paging. A new block at the
            // streaming tail inherits the open state of the preceding block.
            let continuation = i > 0 && tool(vis[i - 1]);
            let o = open(id) || (continuation && prior_open);
            prior_open = o;
            let counts = summary_refs(run, live);
            let mut head = json!({"id": format!("fold:{id}"), "kind": "fold", "text": counts.label(), "open": o, "live": live, "value": format!("{}{}", if o { "0" } else { "1" }, id)});
            // Only edge runs or a run split by the block boundary can meet
            // more activity when GPUI lays a new page over the rows it holds.
            if (!ctx.is_tail && i == 0) || j == vis.len() || continuation || tool(vis[j]) { head["activity"] = json!(counts) }
            out.push(head);
            if o {
                for (k, r) in run.iter().enumerate() {
                    let mut a = if r.role == THINK {
                        let mut thought = plain_act_with_blocks(r, render_blocks);
                        thought["run"] = json!(id);
                        fold_thought_with_blocks(thought, open, render_blocks)
                    } else { act(r, id) };
                    if live && k + 1 == run.len() && r.role == "tool" { a["now"] = json!(true) }
                    out.push(a);
                }
            }
            i = j; continue;
        }
        // a zone that cannot be known degrades the time stamps (empty), not the screen
        let c = zone.map(|z| clock(e.at, now, z));
        if !e.msg { let mut a = plain_act_with_blocks(e, render_blocks); if restart_note(e) { a["text"] = json!(carry_row(c.as_deref().unwrap_or(""))) } out.push(a); i += 1; continue }
        if e.role == "user" && e.text.starts_with(CARRY) {
            out.push(json!({"id": e.id, "kind": "act", "tone": "info restart", "label": "restart", "text": carry_row(c.as_deref().unwrap_or(""))}));
        } else if let Some(inc) = incoming_info(&e.id, &e.role, &e.text) {
            let blocks = render_blocks(&inc.body, inc.body.contains('#'));
            let mut row = json!({
                "id": e.id,
                "kind": "incoming",
                "category": inc.category,
                "label": inc.label,
                "meta": inc.meta,
                "from": inc.from,
                "tone": inc.tone,
                "text": inc.body,
                "blocks": blocks,
                "stamp": c.unwrap_or_default(),
            });
            let f = crate::files::share::linkable(&inc.body);
            if !f.is_empty() { row["files"] = json!(f); }
            out.push(row);
        } else if e.role == "user" {
            // Rto.of: a reply's quote block is the agent's; every client shows the body and an "In reply to" line naming the message
            let (reply, shown) = match crate::session::composer::reply_split(&e.text) { Some((id, q, b)) => (Some((id, q)), b), None => (None, e.text.clone()) };
            let (body, paths) = att_split(&shown);
            // r05 (Stamp.unread): a message sent while the agent works that it has not read yet says so, until it does
            let waits = running && !e.id.is_empty() && unread.split(' ').any(|w| w == e.id);
            let stamp = c.unwrap_or_default(); let stamp = if waits { if stamp.is_empty() { "not read yet".to_string() } else { format!("not read yet · {stamp}") } } else { stamp };
            let mut row = json!({"id": e.id, "kind": "user", "text": body, "attachments": paths.iter().map(|p| chip(p)).collect::<Vec<_>>(), "stamp": stamp});
            if waits { row["unread"] = json!(true) }
            // Restore to before this: the snapshot taken before the turn this message started (`restore_points`)
            if let Some(r) = restore.get(&e.id) { row["restore"] = r.clone() }
            // spoken (voice/mark.rs): the mic mark, with the engine and its confidence for the hover
            if let Some(v) = e.akind.strip_prefix("voice").and_then(|j| serde_json::from_str::<Value>(j).ok()) { row["voice"] = v }
            if let Some((rid, q)) = reply { row["replyTo"] = json!({"id": rid, "quote": q.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")}); }
            out.push(row);
        } else {
            let push_card = if !e.id.starts_with("@live:") { super::mailpush::card(&e.id, &e.akind, &e.text, e.at) } else { None };
            let is_push = push_card.is_some();
            let st = ends.get(&e.id).copied().unwrap_or(0);
            // Stamp.mid: a reply inside a turn (not its last, not the newest of a running one) keeps its time for hover only (`hover`); push notifications always keep their own crisp clock
            let mid = !hub_note(e) && !is_push && stamp::mid(&ends, &stamp::E::Assistant { id: e.id.clone(), at: e.at });
            // Stamp.reply.s / .f / reply: how the turn ended says the word; push cards show only their wall clock
            let s = if is_push {
                c.clone().unwrap_or_default()
            } else {
                match c.clone() { None => String::new(), Some(c) => {
                    let took_s = |w: &str| if st > 1 { format!("{w} {c} · {}", took(e.at.saturating_sub(st))) } else { format!("{w} {c}") };
                    if waits.as_deref() == Some(e.id.as_str()) { took_s("Waiting since") } else {
                    match stops.get(&e.id).copied().unwrap_or(0) { 1 => took_s("Stopped"), 3 => if st == 0 { c } else { took_s("Failed") }, _ => if st == 0 { c } else { took_s("Finished") } } } } }
            };
            // a synthetic "@live:" row is the agent still working; an API error reply reads as one sentence, its raw text kept for Copy
            let has_hash = e.text.contains('#');
            let (text, blocks, s) = if e.id.starts_with("@live:") {
                ("Working".to_string(), render_blocks("Working", false), String::new())
            } else if api_err(&e.text) {
                (e.text.clone(), render_blocks(&api_say(&e.text), has_hash), s)
            } else {
                (e.text.clone(), render_blocks(&e.text, has_hash), s)
            };
            let imgs = if newest_replies.contains(e.id.as_str()) { images(&e.id, &e.text) } else { vec![] };
            let mut row = json!({"id": e.id, "kind": "assistant", "text": text, "blocks": blocks, "images": imgs, "stamp": if mid { String::new() } else { s.clone() }});
            // the files it names that every client may open or download (files/share.rs)
            if !e.id.starts_with("@live:") { let f = crate::files::share::linkable(&e.text); if !f.is_empty() { row["files"] = json!(f) } }
            if let Some(mut p) = push_card { super::mailpush::with_blocks(&mut p, &|md| render_blocks(md, has_hash)); row["push"] = p }
            if mid && !s.is_empty() { row["hover"] = json!(s) }
            out.push(row);
        }
        i += 1;
    }
    Some(out)
}

/// Stamp.stops + Stamp.ended.last: the turns' last replies that were stopped (1) or failed (3): by the marks the hub set on the person's message, and
/// the thread's current turn when it ended that way (`end`: 1 stopped, 3 failed; 0 while it runs)
fn stops_refs(es: &[&Ent], running: bool, end: u8, marks: &dyn Fn(&str) -> u8, tail_mark: u8) -> HashMap<String, u8> {
    let (mut open, mut held, mut m) = (!running, String::new(), HashMap::new());
    for &e in es.iter().rev() {
        if !e.msg { continue }
        if e.role == "user" { let k = marks(&e.id); if k > 0 && !held.is_empty() { m.insert(held.clone(), k); } open = true; held.clear(); }
        else if e.role == "assistant" { let a = e.id.ends_with(":before"); if !a && open { held = e.id.clone(); } open = open && a; }
    }
    if tail_mark > 0 && !held.is_empty() {
        m.insert(held, tail_mark);
    }
    // Stamp.last.go: the newest message, when it is a reply
    let last = es.iter().rev().copied().find(|e| e.msg && !hub_note(e)).filter(|e| e.role == "assistant").map(|e| e.id.clone());
    let kind = if running { 0 } else { end };
    if let (true, Some(id)) = (kind > 0, last) { m.insert(id, kind); }
    m
}

/// A chat terminal's key and its entry's summary "title\nCOLSxROWS\ncommand", as term/emb.rs has them (this file is also built without the
/// term lane, by screen-audit; term/tests.rs holds the two to the same answers).
pub fn term_key(thread: &str, id: &str) -> String { format!("x:{thread}:{id}") }
pub fn term_summary(s: &str) -> (String, u32, u32, String) {
    let num = |s: &str| s.bytes().filter(u8::is_ascii_digit).fold(0u32, |a, b| (a * 10 + (b - b'0') as u32).min(100000));
    let clamp = |n: u32, lo: u32, hi: u32, d: u32| if n == 0 { d } else { n.clamp(lo, hi) };
    let mut it = s.split('\n'); let title = it.next().unwrap_or("").to_string(); let mut xy = it.next().unwrap_or("").split('x');
    let (c, r) = (clamp(num(xy.next().unwrap_or("")), 20, 200, 80), clamp(num(xy.next().unwrap_or("")), 3, 60, 24));
    (title, c, r, it.collect::<Vec<_>>().join("\n"))
}
// Keep the provider's detail, and leave the event used by retry and account selection alone.
fn error_hint(kind: &str, text: &str) -> Option<&'static str> {
    match kind {
        "exit" if text == "agent exited with code 1" => Some("The agent stopped without giving a reason. Retry after checking that the agent runs in a terminal."),
        "exit" if text.starts_with("agent exited with code 1: error: unknown option") => Some("The agent rejected a launch option. Check its version and update it if needed."),
        "result" | "api" if text.starts_with("API Error: 401 OAuth token has expired") => Some("Sign in again under Settings → Accounts on the computer running the agent, then retry."),
        "result" | "api" if text.starts_with("Invalid API key · Please run /login") => Some("Check the selected account in Settings → Accounts on the computer running the agent."),
        "result" | "api" if text.starts_with("API Error: 403 Your account is not authorized to use this model")
            || (text.starts_with("API Error: 404 ") && text.contains("not_found_error") && text.contains("model: ")) =>
            Some("This model is unavailable to this account. Choose another in the model picker."),
        "result" | "api" if text.starts_with("API Error: getaddrinfo ENOTFOUND") || text.starts_with("API Error: Connection error. connect ENETUNREACH") =>
            Some("Check your network connection and the provider address, then retry."),
        _ => None,
    }
}
/// Mob.act.k for an activity that does not fold: its tone, its name and what it says
pub(crate) fn plain_act(e: &Ent) -> Value {
    plain_act_with_blocks(e, &|t, _| md_blocks(t))
}
fn plain_act_with_blocks(e: &Ent, render_blocks: &dyn Fn(&str, bool) -> Vec<Value>) -> Value {
    // a chat terminal (term/emb.rs): a card in the timeline, its screen streamed by `term` frames under `key` (set by thread_object_checked)
    if e.role == "term" && e.akind == "terminal" { let (title, cols, rows, cmd) = term_summary(&e.text);
        return json!({"id": e.id, "kind": "term", "text": title, "title": title, "cols": cols, "rows": rows, "cmd": cmd}) }
    // a `/give` or cross-machine move handoff received: the summary, what the work touched and the way back to its source (commands/handoff.rs)
    if e.role == HANDOFF_TONE { if let Some(c) = handoff_card(&e.text) {
        let mut out = json!({"id": e.id, "kind": "handoff", "text": c["summary"], "title": c["title"], "from": c["from"], "note": c["note"], "refs": c["refs"]});
        for (src_k, dst_k) in [("from_machine", "fromMachine"), ("to_machine", "toMachine"), ("git_branch", "gitBranch"), ("git_status", "gitStatus"), ("patch_path", "patchPath")] {
            if let Some(v) = c.get(src_k).and_then(Value::as_str).filter(|s| !s.is_empty()) { out[dst_k] = json!(v); }
        }
        return out } }
    let text = if e.akind == "result" && e.text.trim().is_empty() { "The turn ended with an error; the agent gave no reason.".to_string() } else if e.role != THINK && e.text == e.akind { String::new() } else { e.text.clone() };
    let text = match (e.role.as_str(), error_hint(&e.akind, &text)) {
        ("error", Some(hint)) => format!("{hint}\n\n{text}"),
        _ => text,
    };
    let tone = if e.akind == "restart" { "info restart".to_string() } else { e.role.clone() };
    // a review act's summary is JSON for the fold (files/rv.rs): the row says it in words ("Comment", "src/a.rs:12-14: why?")
    let rv = e.role == crate::files::kicad::review::TONE;
    let (label, text) = if rv { (crate::files::kicad::review::label(&e.role, &e.akind, &e.text), crate::files::kicad::review::say(&e.role, &e.akind, &e.text)) } else { (shown_name(&e.akind), text) };
    let mut a = json!({"id": e.id, "kind": "act", "tone": tone, "label": label, "text": text});
    // a notice's code (an error naming a command to run, a path): the clients draw copy buttons for it (md/copy.rs)
    let copy = crate::md::copy::spans(&text); if !copy.is_empty() { a["copy"] = json!(copy) }
    if e.role != THINK && !text.is_empty() && (!copy.is_empty() || text.contains('`')) { a["blocks"] = json!(render_blocks(&text, text.contains('#'))) }
    // a thought (Fold.think): shown folded to its first line, opened to the whole of it with a tap (the setting agent.thinking says "folded")
    if e.role == THINK && !text.is_empty() { a["folds"] = json!(true) }
    a
}
/// The tone of a thought the agent sent (agents/lines.rs, codex.rs).
pub const THINK: &str = "thinking";
/// The first thought can also be the run's anchor. Give its Markdown disclosure
/// a separate choice so opening the thought never toggles its parent.
fn fold_thought_with_blocks(mut a: Value, open: &dyn Fn(&str) -> bool, render_blocks: &dyn Fn(&str, bool) -> Vec<Value>) -> Value {
    if a["folds"] != true { return a }
    let id = format!("thought:{}", a["id"].as_str().unwrap_or("")); let o = open(&id);
    a["open"] = json!(o); a["value"] = json!(format!("{}{id}", if o { "0" } else { "1" }));
    if o {
        let t = a["text"].as_str().unwrap_or("");
        a["blocks"] = json!(render_blocks(t, t.contains('#')));
    }
    a
}

/// Mob.act for a row in an open run: a design step shows as a step (its value opens it in the viewer), a tool call as an activity. `run` (the run's id) tells
/// the client the row is one of an opened run: it draws the whole of `text` there, wrapped (`detail`: the call's stored text, bounded), where a row of the
/// timeline itself keeps to one line. Made only for an open run: a shut one is its one `fold` row, whatever it holds.
fn act(e: &Ent, run: &str) -> Value {
    if is_step(e) { return json!({"id": e.id, "kind": "step", "text": step_row(e), "value": e.id, "run": run}) }
    // a steer says what cut in; its name beside it already says it steered
    if is_steer(e) { return json!({"id": e.id, "kind": "act", "tone": e.role, "label": "steer", "text": detail(e.text.strip_prefix("Steered: ").unwrap_or(&e.text)), "run": run}) }
    let text = if e.text == e.akind { String::new() } else { detail(&e.text) };
    let mut a = json!({"id": e.id, "kind": "act", "tone": e.role, "label": shown_name(&e.akind), "text": text, "run": run});
    // an Agent or Task call opens its subagent's own view (panels.rs `sub_view`)
    let sub = super::panels::sub_key(&e.akind, &e.id); if e.role == "tool" && !sub.is_empty() { a["sub"] = json!(sub) }
    a
}


// ---- the whole shown.thread of a plain, idle thread ----
use crate::state::{State, Turn};

/// The keys of `thread_static.json` are NOT ported: each is a table value that holds only under `plain_thread`'s gate (which is why the gate is strict). Per
/// PRESENTER-PORT.md a key is computed or left out, so every one of these comes out of the template as it is computed (src named):
///   tools      menu (Mob.menu.loc: snoozed, Fab.mini.tools, running)
///   permissions (PM.Permissions.json: the thread's runtime mode `rt`)                   picker (Mob.picker.ctx.loc: provider, model, effort, usage, models info)
///   state (Mob.state: turn)   working/phase (SG.Signal.display: signal)   send/sendAct (U.Follow: draft, running, attachments)   boat (UZ.Chip.of)
///   canChild (U.ThreadTree.can_route)   viewer (VW.View.json: the viewer's kind/panes/review/files/hist/mech)   voice (Mob.voice: dictation state)
///   skills (the hub's skills info; parity-session)   chunk/cap (AT.Att, setting files.max.mb)   replying (draft keys)   attaching/uploading (session)
///   parent/subs/asks/order/queued/queue/todos/live/btw/diff/term/embs/sending (null/empty only while the gate's conditions hold)
const STATIC: &str = include_str!("thread_static.json");

/// Whether this thread is the one configuration whose static keys (tools, menu, permissions, picker, viewer, voice ...) were checked against the
/// helper: idle, not pinned/archived/snoozed, Claude with the default model, no worktree, no task links, no open ask, nothing queued, and none of the
/// settings that change those keys. Anything else is None (the helper draws it) until a dump of that case is matched.
/// First refusal gate, with fixed labels only: never a thread id, title, setting value or body.
pub fn metadata_refusal(st: &State, id: &str) -> Option<&'static str> {
    let Some(t)=st.threads.get(id) else { return Some("thread.missing") };
    // thoughts are shown or hidden by the setting agent.thinking: a lean State must keep it
    if st.lean && !crate::state::fam::policy::lean_keeps("agent.thinking") { return Some("state.gate-key-not-retained") }
    if t.deleted { return Some("thread.deleted") }
    if t.title.trim().is_empty() { return Some("thread.title-empty") }
    // settings this view reads (files.max.mb for the attachment limit, the person's zone, agent.thinking): a lean State must keep them, else their absence proves nothing.
    // effort, wait, stop, fail and permissions.default no longer refuse: the effort chip reads effort.<id>; the others change nothing drawn here.
    for key in ["files.max.mb","person.tz","person.tz.device","tz.machine"] {
        if st.lean && !crate::state::fam::policy::lean_keeps(key) { return Some("state.gate-key-not-retained") }
    }
    None
}
fn state_keys_refusal(st: &State,id: &str) -> &'static str {
    if st.threads.get(id).map_or(false,|t|t.pending>0) { return "thread.pending" }
    if crate::signal::stalled(st,id) { return "thread.stalled" }
    if st.lean && !crate::state::fam::policy::lean_keeps(&format!("fork.{id}")) { return "state.fork-not-retained" }
    for (key,reason) in [("bg","setting.bg"),("watch","setting.watch"),("auth.wait","setting.auth.wait"),("order.wait","setting.order.wait"),("launch","setting.launch")] {
        if st.settings.get(&format!("{key}.{id}")).map_or(false,|v|!v.is_empty()) { return reason }
    }
    "thread.signal-or-turn"
}

/// Zone.person / Sched.person: the person's zone as a rule. UTC names are built in; any other is the rule the hub stored (`tz.rule.<name>`);
/// a zone with no usable rule reads as UTC, as Sched.person.k does. None: a lean State may have dropped the rule, so the time stamps degrade.
pub(crate) fn person_zone(st: &State) -> Option<Rule> {
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let name = ["person.tz", "person.tz.device", "tz.machine"]
        .into_iter()
        .map(get)
        .find(|v| !v.is_empty())
        .unwrap_or("UTC");
    if matches!(name, "UTC" | "Etc/UTC" | "Etc/UCT" | "UCT") { return Some(Rule::utc()) }
    let mut key = String::with_capacity(8 + name.len());
    key.push_str("tz.rule.");
    key.push_str(name);
    if st.lean && !crate::state::fam::policy::lean_keeps(&key) { return None }
    let raw = get(&key);
    if raw.is_empty() { return Some(Rule::utc()) }
    thread_local! {
        static RULE_CACHE: std::cell::RefCell<Vec<(String, Rule)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    Some(RULE_CACHE.with(|cell| {
        let mut g = cell.borrow_mut();
        if let Some(pos) = g.iter().position(|(k, _)| k == raw) {
            return g[pos].1.clone();
        }
        let parsed = Rule::parse(raw).unwrap_or_else(Rule::utc);
        if g.len() >= 8 { g.remove(0); }
        g.push((raw.to_string(), parsed.clone()));
        parsed
    }))
}

/// #1305: the review bar over the message box, while the thread is read-only (`review.ro.<thread>` "1": a review asked, or the person switched it on)
/// or just after the person switched it off ("0", until their next message): what it says, its one button and the value that button sends
/// (`thread.review {on}`); null otherwise.
/// Settings › CAD › Mech tab: "backplane" when set so, else "solidcraft".
pub fn mech_view(st: &State) -> &'static str { if st.settings.get("viewer.mech").map(String::as_str) == Some("backplane") { "backplane" } else { "solidcraft" } }
pub fn kicad_engine(st: &State) -> &'static str {
    match st.settings.get("kicad.engine").map(String::as_str) {
        Some("blood") => "blood",
        Some("legacy") => "legacy",
        _ => "auto",
    }
}
pub fn review_json(st: &State, thread: &str) -> Value {
    let mut kbuf = String::with_capacity(10 + thread.len());
    kbuf.push_str("review.ro.");
    kbuf.push_str(thread);
    crate::agents::review_mode::bar(st.settings.get(kbuf.as_str()).map_or("", String::as_str))
}

/// Sbox.asks: the secrets the agents asked for and the person has not answered: `(name, purpose, thread)`, oldest key first.
pub fn secret_asks(st: &State) -> Vec<(String, String, String)> {
    if !st.pebble.has_any_secret_ask() { return Vec::new(); }
    st.settings_prefix("secret.ask.").filter_map(|(k, v)| { let n = k.strip_prefix("secret.ask.")?; if v.is_empty() { return None } let b: Value = serde_json::from_str(v).ok()?;
        Some((n.to_string(), b["purpose"].as_str().unwrap_or("").to_string(), b["thread"].as_str().unwrap_or("").to_string())) }).collect()
}

/// The page's rows and the unread list with the person's messages on their way in (`params.incoming`) after them: each once (one the agent
/// logged already is its own row), oldest first, never before the newest row.
fn with_incoming(mut es: Vec<Ent>, unread: &str, inc: &Value) -> (Vec<Ent>, String) {
    let mut unread = unread.to_string();
    let last_at = es.last().map_or(0, |e| e.at);
    for m in inc.as_array().into_iter().flatten() {
        let (Some(id), Some(text)) = (m["id"].as_str(), m["text"].as_str()) else { continue };
        if id.is_empty() || es.iter().any(|e| e.id == id) { continue }
        es.push(Ent { id: id.to_string(), msg: true, role: "user".into(), akind: String::new(), text: text.to_string(), at: m["at"].as_u64().unwrap_or(0).max(last_at) });
        if !unread.split(' ').any(|u| u == id) { if !unread.is_empty() { unread.push(' '); } unread.push_str(id); }
    }
    (es, unread)
}

/// shown.thread for a plain idle thread, from the page rows. `hub` is the request's hub key (the id is `<hub>|<thread>`), `draft` the composer's text.
/// None unless every key is derived.
#[cfg(test)]
pub fn thread_object(st: &State, hub: &str, thread: &str, params: &Value, draft: &str) -> Option<Value> {
    thread_object_checked(st,hub,thread,params,draft).ok()
}

/// Mob.order: a buy thread's Order card, from its open asks, the quote on its way and the quote the hub keeps; null for any other thread.
pub(crate) fn order_json(st: &State, thread: &str, running: bool) -> Value {
    let mut kbuf = String::with_capacity(14 + thread.len());
    kbuf.push_str("buy.");
    kbuf.push_str(thread);
    if st.settings.get(kbuf.as_str()).map_or(true, |v| v.is_empty()) { return Value::Null }
    let mine = || st.ask_data.iter().filter(|a| a.1 == thread);
    let (asked, files) = (mine().any(|a| a.3.starts_with("order_ask")), mine().any(|a| a.3 == "order_quote"));
    let waiting = st.settings.get(&format!("order.wait.{thread}")).map_or(false, |v| !v.is_empty());
    let name = st.threads.get(thread).and_then(|t| st.projects.get(&t.project)).map_or("", |p| p.title.as_str());
    let quote = st.settings.get(&format!("order.quote.{thread}")).map_or("", String::as_str);
    let design_fp = if !files && !waiting && crate::settings::order::quote_needs_fingerprint(quote) {
        let root = super::viewer::root_of(st, thread);
        if root.is_empty() { String::new() } else {
            let droot = crate::files::kicad::canonical::design_root(&root);
            let key = droot.clone();
            super::offdisk::kept("order", &key, super::offdisk::LATE, move || crate::settings::order::cached_fingerprint(std::path::Path::new(&droot))).unwrap_or_default()
        }
    } else { String::new() };
    let card = crate::settings::order::card(name, asked, files, waiting, running, quote, &design_fp);
    crate::settings::order::with_specs(card, st.settings.get(&format!("order.specs.{thread}")).map_or("", String::as_str))
}
/// Mob.needs.q: a buy thread's question: its choices as buttons (the earlier answer sent without its mark), a box whose text goes as `pre` and the text, and Dismiss.
fn needs_json(id: &str, kind: &str, tool: &str, detail: &str, options: &str, off: &str) -> Value {
    // the list of what would be ordered: every item a tick (a tap flips it: the hub draws the card again), Continue orders what is ticked, and the box
    // adds parts of the project (its text goes with the ticked list)
    if tool == crate::settings::order::PICK_TOOL {
        let offs = crate::settings::order::pick_off(off);
        let mut chips: Vec<Value> = options.split('\n').map(str::trim).filter(|l| !l.is_empty()).enumerate().map(|(i, l)| { let on = !offs.contains(&i);
            json!({"label": format!("{} {l}", if on { "\u{2713}" } else { "\u{2717}" }), "value": format!("{id}|toggle:{i}"), "primary": false, "on": on}) }).collect();
        chips.push(json!({"label": "Continue", "value": format!("{id}|go"), "primary": true}));
        return json!({"id": id, "kind": kind, "needs": true, "head": "Backplane needs", "detail": detail, "blocks": [], "typed": false, "pre": format!("{id}|"), "placeholder": "More parts of the project (optional)",
            "go": "Add and continue", "skip": {"label": "Dismiss", "value": format!("{id}|"), "primary": false}, "buttons": chips, "pick": true})
    }
    let typed = tool == "order_ask.typed";
    let chips: Vec<Value> = options.split('\n').map(str::trim).filter(|l| !l.is_empty()).enumerate().map(|(i, l)| json!({"label": l, "value": format!("{id}|{}", crate::settings::order::ask_value(l)), "primary": i == 0 && !typed})).collect();
    json!({"id": id, "kind": kind, "needs": true, "head": "Backplane needs", "detail": detail, "blocks": [], "typed": typed, "pre": format!("{id}|"), "placeholder": if typed { "Type it here" } else { "Or type an answer" },
        "go": "Continue", "skip": {"label": "Dismiss", "value": format!("{id}|"), "primary": false}, "buttons": chips})
}
/// Mob.asks / Mob.ask.std: the thread's open asks (newest first) as cards with their buttons (English). A buy thread's are "Backplane needs" cards (Mob.needs); a browser task's has its own card: not drawn here.
fn asks_json(st: &State, thread: &str, draft: &str) -> Result<Vec<Value>, &'static str> {
    if st.ask_data.is_empty() || !st.pebble.has_open_ask(thread) { return Ok(vec![]) }
    let mine: Vec<_> = st.ask_data.iter().rev().filter(|a| a.1 == thread).collect();
    if mine.is_empty() { return Ok(vec![]) }
    // a browser task's own card is drawn as an ordinary ask card (buttons by the ask's kind)
    let buying = st.settings.get(&format!("buy.{thread}")).map_or(false, |v| !v.is_empty());
    let btn = |l: &str, v: String, primary: bool| json!({"label": l, "value": v, "primary": primary});
    let mut out = Vec::new();
    for (id, _, kind, tool, detail, options) in mine {
        if buying && tool.starts_with("order_ask") { out.push(needs_json(id, kind, tool, detail, options, st.settings.get(&crate::settings::order::pick_key(id)).map(String::as_str).unwrap_or(""))); continue }
        if kind == "input" {
            if let Some(spec) = crate::agents::ask::parse_stored(options) {
                let head = if spec.header.is_empty() { "The agent asks".to_string() } else { format!("The agent asks · {}", spec.header) };
                let buttons: Vec<Value> = if spec.multi {
                    let sel = crate::agents::ask::sel_indices(st.settings.get(&crate::agents::ask::sel_key(id)).map(String::as_str).unwrap_or(""));
                    let mut v: Vec<Value> = spec.choices.iter().enumerate().map(|(i, c)| {
                        let mut b = json!({"label": c.label, "value": format!("{id}|toggle:{i}"), "primary": false, "selected": sel.contains(&i)});
                        if !c.description.is_empty() { b["description"] = json!(c.description); }
                        b
                    }).collect();
                    v.push(btn("Submit", format!("{id}|submit"), !sel.is_empty()));
                    v
                } else {
                    spec.choices.iter().enumerate().map(|(i, c)| {
                        let mut b = json!({"label": c.label, "value": format!("{id}|{}", c.label), "primary": i == 0 && !spec.choices.is_empty()});
                        if !c.description.is_empty() { b["description"] = json!(c.description); }
                        b
                    }).collect()
                };
                let mut card = json!({
                    "id": id, "kind": kind, "head": head, "detail": detail, "blocks": [],
                    "buttons": buttons,
                    "skip": {"label": "Dismiss", "value": format!("{id}|"), "primary": false},
                });
                if spec.multi { card["multi"] = json!(true); }
                if spec.other || spec.choices.is_empty() {
                    card["inlineInput"] = json!(true);
                    card["pre"] = json!(if spec.multi { format!("{id}|submit:") } else { format!("{id}|") });
                    card["placeholder"] = json!(if spec.multi { "Or type another answer" } else if spec.choices.is_empty() { "Type your answer" } else { "Or type an answer" });
                    card["go"] = json!(if spec.multi { "Submit" } else { "Answer" });
                }
                out.push(card);
                continue;
            }
        }
        let is_mcp_oauth = tool.starts_with("mcp_oauth:");
        let head = if is_mcp_oauth {
            "Sign in required".to_string()
        } else {
            match kind.as_str() {
                "plan" => "Proposed plan".to_string(), "input" => "The agent asks".to_string(),
                _ => match tool.as_str() {
                    "gmail_send" => if detail.starts_with("Draft:") { "Send this draft?".into() } else { "Send this email?".into() },
                    "calendar_create" => "Create this event?".into(), "calendar_update" => "Change this event?".into(), "calendar_delete" => "Delete this event?".into(),
                    "order_quote" => "Send these files for a quote?".into(), t => format!("Allow {t}?") } }
        };
        let bkind = if kind == "approval" && matches!(tool.as_str(), "order_quote" | "gmail_send") { "send" } else { kind.as_str() };
        let buttons: Vec<Value> = if tool == "settings_proposal" { vec![btn("Approve", format!("{id}|accept"), true), btn("Reject", format!("{id}|decline"), false)] } else if is_mcp_oauth {
            options.split('\n').map(str::trim).filter(|l| !l.is_empty()).enumerate().map(|(idx, l)| btn(l, format!("{id}|{l}"), idx == 0)).collect()
        } else {
            match bkind {
                "plan" => vec![btn("Implement", format!("{id}|implement"), true), btn("Dismiss", format!("{id}|dismiss"), false)],
                "input" => { let mut v: Vec<Value> = options.split('\n').map(str::trim).filter(|l| !l.is_empty()).map(|l| btn(l, format!("{id}|{l}"), false)).collect();
                    if !draft.trim().is_empty() { v.push(btn("Answer with draft", format!("{id}|{}", draft.trim()), true)) } v }
                "send" => vec![btn("Send", format!("{id}|accept"), true), btn("Not now", format!("{id}|decline"), false)],
                _ => vec![btn("Allow", format!("{id}|accept"), true), btn("Allow for session", format!("{id}|session"), false), btn("Deny", format!("{id}|decline"), false)],
            } };
        let files = buying && tool == "order_quote"; // Mob.needs.files: the files' approval keeps its buttons with the needs head
        let head = if files { format!("Backplane needs · {head}") } else { head };
        let mut card = json!({"id": id, "kind": kind, "head": head, "detail": if kind == "plan" { String::new() } else { detail.clone() },
            "blocks": if kind == "plan" { md_blocks(detail) } else { vec![] }, "buttons": buttons});
        if kind == "input" && !is_mcp_oauth { card["skip"] = btn("Dismiss", format!("{id}|"), false); }
        if kind == "plan" { card["revise"] = json!(true); card["revisePre"] = json!(format!("{id}|revise:")); card["raw"] = json!(detail); }
        if files { card["needs"] = json!(true) }
        // a settings proposal: the card's own picture (gpui screens/proposal_card.rs), each setting as current → proposed, and whether any moved since
        if tool == crate::settings::proposal::TOOL {
            let from = st.threads.get(thread).map(|t| t.title.clone()).unwrap_or_default();
            if let Some(p) = crate::settings::proposal::card_of(options, &from, &|k| crate::settings::registry::now(k, &|k| st.settings.get(k).cloned(), &|id| st.projects.get(id).filter(|p| !p.removed).map(|p| p.root.clone()))) { card["proposal"] = p; card["head"] = json!("Suggested settings"); }
        }
        out.push(card);
    }
    Ok(out)
}

#[allow(dead_code)] // used by screen-audit
pub fn thread_object_checked(st: &State, hub: &str, thread: &str, params: &Value, draft: &str) -> Result<Value,&'static str> {
    thread_object_checked_with_session(st, hub, thread, params, &params["session"], draft)
}
#[allow(dead_code)] // used by screen-audit
pub fn thread_object_checked_with_session(st: &State, hub: &str, thread: &str, params: &Value, session: &Value, draft: &str) -> Result<Value,&'static str> {
    thread_object_checked_with_session_and_info(st, hub, thread, params, session, &params["hubInfo"], draft)
}
#[allow(dead_code)] // used by screen-audit
pub fn thread_object_checked_with_session_and_info(st: &State, hub: &str, thread: &str, params: &Value, session: &Value, hub_info: &Value, draft: &str) -> Result<Value,&'static str> {
    thread_object_checked_with_session_and_info_defer(st, hub, thread, params, session, hub_info, draft, false, false).map(|(v, _, _, _)| v)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowsFingerprint {
    pub len: usize,
    pub bytes: usize,
    pub h1: u64,
    pub h2: u64,
}

impl RowsFingerprint {
    pub(crate) fn to_json(self) -> Value {
        json!([self.len as u64, self.bytes as u64, self.h1, self.h2])
    }
    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        let a = v.as_array()?;
        if a.len() != 4 { return None; }
        Some(Self {
            len: a[0].as_u64()? as usize,
            bytes: a[1].as_u64()? as usize,
            h1: a[2].as_u64()?,
            h2: a[3].as_u64()?,
        })
    }
}

pub(crate) fn fingerprint_rows(rows: &[Value], backend_before: bool) -> RowsFingerprint {
    // Single-pass word-at-a-time 128-bit fingerprint (two independent 64-bit lanes).
    // Avoids SipHash + byte-by-byte FNV-1a double-hashing over megabytes of row text.
    let mut h1: u64 = 0x243f_6a88_85a3_08d3;
    let mut h2: u64 = 0xcbf2_9ce4_8422_2325;
    let mut bytes: usize = 0;
    #[inline(always)]
    fn mix_u64(h1: &mut u64, h2: &mut u64, v: u64) {
        const K1: u64 = 0x517c_c1b7_2722_0a95;
        const K2: u64 = 0x9e37_79b9_7f4a_7c15;
        const K3: u64 = 0xbf58_476d_1ce4_e5b9;
        *h1 = (h1.rotate_left(5) ^ v).wrapping_mul(K1);
        *h2 = (h2.rotate_left(7) ^ v.wrapping_add(K2)).wrapping_mul(K3);
    }
    #[inline]
    fn mix_bytes(h1: &mut u64, h2: &mut u64, s: &[u8]) {
        let mut chunks = s.chunks_exact(8);
        for c in &mut chunks {
            let w = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
            mix_u64(h1, h2, w);
        }
        let rem = chunks.remainder();
        if !rem.is_empty() {
            let mut buf = [0u8; 8];
            buf[..rem.len()].copy_from_slice(rem);
            mix_u64(h1, h2, u64::from_le_bytes(buf));
        }
        // Domain-separate length so `["ab", "c"]` != `["a", "bc"]` and trailing zeros differ.
        mix_u64(h1, h2, (s.len() as u64) ^ 0xff00_0000_0000_00ff);
    }
    #[inline]
    fn finalize(mut x: u64) -> u64 {
        x ^= x >> 30;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
    mix_u64(&mut h1, &mut h2, u64::from(backend_before));
    mix_u64(&mut h1, &mut h2, rows.len() as u64);
    for r in rows {
        if let Some(arr) = r.as_array() {
            mix_u64(&mut h1, &mut h2, arr.len() as u64);
            for cell in arr {
                match cell {
                    Value::String(s) => {
                        mix_u64(&mut h1, &mut h2, 1);
                        mix_bytes(&mut h1, &mut h2, s.as_bytes());
                        bytes += s.len();
                    }
                    Value::Number(n) => {
                        mix_u64(&mut h1, &mut h2, 2);
                        if let Some(u) = n.as_u64() {
                            mix_u64(&mut h1, &mut h2, u);
                        } else if let Some(i) = n.as_i64() {
                            mix_u64(&mut h1, &mut h2, i as u64);
                        } else {
                            let s = n.to_string();
                            mix_bytes(&mut h1, &mut h2, s.as_bytes());
                            bytes += s.len();
                        }
                    }
                    _ => {
                        mix_u64(&mut h1, &mut h2, 0);
                    }
                }
            }
        }
    }
    RowsFingerprint { len: rows.len(), bytes, h1: finalize(h1), h2: finalize(h2) }
}

fn collect_fold_opens_borrowed(session: &Value) -> Vec<&str> {
    let mut out: Vec<&str> = session.get("info")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(k, v)| k.starts_with("fold:") && v.as_str() == Some("1"))
        .map(|(k, _)| k.as_str())
        .collect();
    out.sort_unstable();
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TimelineCacheKey {
    thread: String,
    hub: String,
    rows_fp: RowsFingerprint,
    page_size: usize,
    fold_boundary: Option<String>,
    think_on: bool,
    bot: bool,
    zone: Option<Rule>,
    running: bool,
    waiting: bool,
    end: u8,
    unread: String,
    now_day: Option<u64>,
    fold_opens: Vec<String>,
    fold_override: Option<String>,
    ack_all_at: u64,
    repo: String,
    unbound: bool,
    rel_roots: Vec<String>,
}

struct TimelineCacheLookup<'a> {
    thread: &'a str,
    hub: &'a str,
    rows_fp: RowsFingerprint,
    page_size: usize,
    fold_boundary: Option<&'a str>,
    think_on: bool,
    bot: bool,
    zone: Option<&'a Rule>,
    running: bool,
    waiting: bool,
    end: u8,
    unread: &'a str,
    now_day: Option<u64>,
    fold_opens: Vec<&'a str>,
    fold_override: Option<&'a str>,
    ack_all_at: u64,
    repo: &'a str,
    unbound: bool,
    rel_roots: &'a [&'a str],
}

impl TimelineCacheLookup<'_> {
    /// Context that affects the rendered prefix `es[..u]` (before the last plain user message `es[u]`).
    /// `running`, `waiting`, `end`, and `unread` are intentionally excluded because `find_prefix_split`
    /// guarantees `es[..u]` is independent of them and renders `es[..u]` with `(false, false, "", 0)`,
    /// so turn start/end and wait/stop/fail transitions reuse the prefix `Packed` base in O(1).
    fn matches_prefix_context(&self, key: &TimelineCacheKey) -> bool {
        key.thread == self.thread
            && key.hub == self.hub
            && key.fold_boundary.as_deref() == self.fold_boundary
            && key.think_on == self.think_on
            && key.bot == self.bot
            && key.now_day == self.now_day
            && key.ack_all_at == self.ack_all_at
            && key.unbound == self.unbound
            && key.repo == self.repo
            && key.fold_override.as_deref() == self.fold_override
            && key.zone.as_ref() == self.zone
            && key.fold_opens.len() == self.fold_opens.len()
            && key.fold_opens.iter().zip(self.fold_opens.iter()).all(|(a, b)| a == b)
            && key.rel_roots.len() == self.rel_roots.len()
            && key.rel_roots.iter().zip(self.rel_roots.iter()).all(|(a, b)| a == b)
    }

    fn matches(&self, key: &TimelineCacheKey) -> bool {
        key.rows_fp == self.rows_fp
            && key.page_size == self.page_size
            && key.running == self.running
            && key.waiting == self.waiting
            && key.end == self.end
            && key.unread == self.unread
            && self.matches_prefix_context(key)
    }

    fn into_owned(self) -> TimelineCacheKey {
        TimelineCacheKey {
            thread: self.thread.to_string(),
            hub: self.hub.to_string(),
            rows_fp: self.rows_fp,
            page_size: self.page_size,
            fold_boundary: self.fold_boundary.map(str::to_owned),
            think_on: self.think_on,
            bot: self.bot,
            zone: self.zone.cloned(),
            running: self.running,
            waiting: self.waiting,
            end: self.end,
            unread: self.unread.to_string(),
            now_day: self.now_day,
            fold_opens: self.fold_opens.into_iter().map(str::to_string).collect(),
            fold_override: self.fold_override.map(str::to_string),
            ack_all_at: self.ack_all_at,
            repo: self.repo.to_string(),
            unbound: self.unbound,
            rel_roots: self.rel_roots.iter().map(|s| (*s).to_string()).collect(),
        }
    }
}

static NEXT_TIMELINE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[inline]
fn next_timeline_id() -> u64 {
    NEXT_TIMELINE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Deferred timeline entries payload: immutable cached base array (`base_id`, `base`) plus optional
/// working indicator (`tail`). Avoids deep-cloning `base` on every view update and
/// allows `delta::diff_with_snaps` to skip the shared `base` prefix in O(1) when `base_id` matches.
#[derive(Clone, Debug)]
pub struct DeferredEntries {
    pub base_id: u64,
    pub base: std::sync::Arc<crate::retained::Packed>,
    pub tail: Vec<std::sync::Arc<Value>>,
}

impl DeferredEntries {
    #[cfg(test)]
    pub fn base_only(base_id: u64, base: std::sync::Arc<Value>) -> Self {
        Self::with_tail(base_id, base, Vec::new())
    }
    #[cfg(test)]
    pub fn with_tail(base_id: u64, base: std::sync::Arc<Value>, tail: Vec<std::sync::Arc<Value>>) -> Self {
        Self { base_id, base: std::sync::Arc::new(std::sync::Arc::unwrap_or_clone(base).into()), tail }
    }
    pub fn base_hot(&self) -> crate::retained::PackedRef<'_> { self.base.get_hot() }
    pub fn materialize(&self) -> Value {
        let mut base = self.base_hot().into_owned();
        if !self.tail.is_empty() {
            if let Some(rows) = base.as_array_mut() {
                rows.reserve(self.tail.len());
                rows.extend(self.tail.iter().map(|v| (**v).clone()));
            }
        }
        base
    }
}

/// The reply being written, as far as its paragraphs are finished (paras.rs): drawn as its message will be, without what comes with the message (stamp, files, pictures).
fn paras_entry(id: &str, text: &str, blocks: Vec<Value>) -> Value {
    json!({"id": id, "kind": "assistant", "text": text, "blocks": blocks, "images": [], "stamp": "", "partial": true})
}

/// `compacting`: the agent sums up its conversation, which can take minutes. The window draws the word, in its language, where it is another than "Working".
fn working_entry_for(thread: &str, compacting: bool) -> Value {
    static BLOCKS: std::sync::LazyLock<[Value; 2]> = std::sync::LazyLock::new(|| ["Working", "Compacting"].map(|w| Value::Array(md_blocks(w))));
    json!({"id": format!("@working:{thread}"), "kind": "assistant", "text": if compacting { "Compacting" } else { "Working" }, "blocks": BLOCKS[usize::from(compacting)].clone(), "images": [], "stamp": ""})
}

/// Fast single-pass 128-bit hash of a byte slice (word-at-a-time mixer, matching `fingerprint_rows`).
#[inline]
fn hash_bytes_128(s: &[u8]) -> (u64, u64) {
    let mut h1: u64 = 0x243f_6a88_85a3_08d3;
    let mut h2: u64 = 0xcbf2_9ce4_8422_2325;
    #[inline(always)]
    fn mix(h1: &mut u64, h2: &mut u64, v: u64) {
        const K1: u64 = 0x517c_c1b7_2722_0a95;
        const K2: u64 = 0x9e37_79b9_7f4a_7c15;
        const K3: u64 = 0xbf58_476d_1ce4_e5b9;
        *h1 = (h1.rotate_left(5) ^ v).wrapping_mul(K1);
        *h2 = (h2.rotate_left(7) ^ v.wrapping_add(K2)).wrapping_mul(K3);
    }
    #[inline]
    fn fin(mut x: u64) -> u64 {
        x ^= x >> 30;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
    let mut chunks = s.chunks_exact(8);
    for c in &mut chunks {
        mix(&mut h1, &mut h2, u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]));
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        let mut buf = [0u8; 8];
        buf[..rem.len()].copy_from_slice(rem);
        mix(&mut h1, &mut h2, u64::from_le_bytes(buf));
    }
    mix(&mut h1, &mut h2, (s.len() as u64) ^ 0xff00_0000_0000_00ff);
    (fin(h1), fin(h2))
}

/// A presenter cache: one per process in the hub. Under `cargo test` each test thread gets its own (leaked) instance instead, so a
/// parallel test that fills the slots or calls `clear_timeline_cache_for_test` cannot evict what another test is asserting a hit on.
macro_rules! presenter_cache {
    ($name:ident : $ty:ty = $init:expr) => {
        #[cfg(not(test))]
        fn $name() -> &'static std::sync::Mutex<$ty> {
            static C: std::sync::LazyLock<std::sync::Mutex<$ty>> = std::sync::LazyLock::new(|| std::sync::Mutex::new($init));
            &C
        }
        #[cfg(test)]
        fn $name() -> &'static std::sync::Mutex<$ty> {
            // The standalone workload runs real view requests on Tokio workers. As in
            // production, all those workers must hit the same cache.
            #[cfg(all(feature = "memory-bench", target_os = "linux"))]
            if crate::memory_bench::SHARED.load(std::sync::atomic::Ordering::Relaxed) {
                static SHARED: std::sync::LazyLock<std::sync::Mutex<$ty>> = std::sync::LazyLock::new(|| std::sync::Mutex::new($init));
                return &SHARED;
            }
            thread_local!(static C: &'static std::sync::Mutex<$ty> = Box::leak(Box::new(std::sync::Mutex::new($init))));
            C.with(|c| *c)
        }
    };
}

#[derive(Clone, PartialEq)]
struct WatchedRefMsg {
    sigil_text: String,
    resolved: Vec<Value>,
}

struct CachedTimeline {
    key: TimelineCacheKey,
    entries_id: u64,
    entries: std::sync::Arc<crate::retained::Packed>,
    prefix_fp: Option<(usize, u64, u64)>,
    tail_entries: Vec<std::sync::Arc<Value>>,
    tail_bytes: usize,
    push_summary: Option<Value>,
    why: String,
    newest_id: Option<String>,
    /// the reply to come is a bot's to itself (`Turnk::backend`)
    backend: bool,
    watched_settings: Vec<(String, String)>,
    watched_titles: Vec<(String, String)>,
    watched_launches: Vec<(String, Option<super::launched::Live>)>,
    /// the references the messages name and what they were called (reflabel.rs)
    watched_labels: Vec<(md::refs::Ref, Option<super::reflabel::Label>)>,
    label_rev: std::sync::atomic::AtomicU64,
    watched_projects: Vec<super::mailpush::ProjectWatch>,
    watched_refs: Vec<WatchedRefMsg>,
    has_machine_refs: bool,
    has_model_refs: bool,
    ref_rev: std::sync::atomic::AtomicU64,
    machines_ptr: std::sync::atomic::AtomicUsize,
    models_ptr: std::sync::atomic::AtomicUsize,
    watched_skill_scope: Option<(String, String, String, String, bool, String)>,
    watched_linkable_ver: Option<u64>,
    watched_skills_ver: Option<u64>,
    watched_rel_ver: Option<u64>,
    watched_mimg_ver: Option<u64>,
    watched_rel_hrefs: Vec<String>,
    last_rel_poke: std::sync::Mutex<std::time::Instant>,
}

impl CachedTimeline {
    #[inline]
    fn live_bytes(&self) -> usize {
        self.entries.packed_budget_bytes().saturating_add(self.tail_bytes)
    }
}

const TIMELINE_CACHE_CAP: usize = 96;
const TIMELINE_PACKED_BYTES: usize = 1536 << 10;
const TIMELINE_IO_TTL: std::time::Duration = std::time::Duration::from_secs(30);

presenter_cache!(timeline_cache: Vec<std::sync::Arc<CachedTimeline>> = Vec::with_capacity(TIMELINE_CACHE_CAP));

fn ref_versions(machine: bool, model: bool) -> Option<(usize, usize)> {
    use crate::session::composer::mention;
    try_refs(|| (
        if machine { mention::machines_ptr() } else { 0 },
        if model { mention::models_catalog_ptr() } else { 0 },
    ))
}

fn cached_refs_valid(e: &CachedTimeline, st: &State) -> bool {
    if let Some(ref scope) = e.watched_skill_scope {
        if crate::session::composer::mention::skill_facts(st, &e.key.thread) != *scope {
            return false;
        }
    }
    if !e.watched_refs.is_empty() {
        let rev_ok = e.ref_rev.load(std::sync::atomic::Ordering::Relaxed) == st.ref_rev;
        let cur_mptr = if e.has_machine_refs { crate::session::composer::mention::machines_ptr() } else { 0 };
        let cur_modptr = if e.has_model_refs { crate::session::composer::mention::models_catalog_ptr() } else { 0 };
        let mach_ok = !e.has_machine_refs || e.machines_ptr.load(std::sync::atomic::Ordering::Relaxed) == cur_mptr;
        let mod_ok = !e.has_model_refs || (cur_modptr != 0 && e.models_ptr.load(std::sync::atomic::Ordering::Relaxed) == cur_modptr);
        if !(rev_ok && mach_ok && mod_ok) {
            let idx = crate::session::composer::mention::RefIndex::new(st);
            for w in &e.watched_refs {
                if idx.refs_in(&e.key.hub, &w.sigil_text) != w.resolved {
                    return false;
                }
            }
            e.ref_rev.store(st.ref_rev, std::sync::atomic::Ordering::Relaxed);
            if e.has_machine_refs {
                e.machines_ptr.store(cur_mptr, std::sync::atomic::Ordering::Relaxed);
            }
            if e.has_model_refs {
                e.models_ptr.store(cur_modptr, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    true
}

/// Conservative O(1) stamp over every state field that `reflabel::Names::label` can read
/// (local + far `state_id`, `ref_rev`, `rooms_rev`, `bots_meta_rev`, far machine names, and `here_gen`).
/// Any create/rename/move/delete of a thread, project, room, or bot bumps `ref_rev` (plus `rooms_rev` /
/// `bots_meta_rev`), so when `label_stamp` matches `CachedTimeline::label_rev`, `watched_labels` is
/// guaranteed unchanged in O(1) with zero locks and zero allocations.
#[inline]
fn label_stamp(projects: &super::mailpush::Projects) -> u64 {
    #[inline(always)]
    fn mix(h: u64, v: u64) -> u64 {
        (h.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95)
    }
    let mut h: u64 = 0x9e37_79b9_7f4a_7c15;
    let l = projects.local;
    h = mix(h, l.state_id.0);
    h = mix(h, l.ref_rev);
    h = mix(h, l.rooms_rev);
    h = mix(h, l.bots_meta_rev);
    h = mix(h, super::reflabel::here_gen());
    h = mix(h, projects.far.len() as u64);
    for (m, f) in projects.far {
        let (a, b) = hash_bytes_128(m.as_bytes());
        h = mix(h, a);
        h = mix(h, b);
        h = mix(h, f.state_id.0);
        h = mix(h, f.ref_rev);
        h = mix(h, f.rooms_rev);
        h = mix(h, f.bots_meta_rev);
    }
    h
}

fn cached_timeline_valid(e: &CachedTimeline, cur_rel_ver: u64, st: &State, projects: &super::mailpush::Projects) -> bool {
    if e.watched_rel_ver.is_some_and(|v| v != cur_rel_ver) { return false; }
    if e.watched_mimg_ver.is_some_and(|v| v != crate::files::mimg::paths_version()) { return false; }
    if e.watched_linkable_ver.is_some_and(|v| v != crate::files::share::linkable_version()) { return false; }
    if e.watched_skills_ver.is_some_and(|v| v != crate::agents::skills::popup_cache_gen()) { return false; }
    if try_refs(|| cached_refs_valid(e, st)) != Some(true) { return false; }
    if !e.watched_projects.iter().all(|w| projects.unchanged(w)) { return false; }
    for (sk, sv) in &e.watched_settings {
        if st.settings.get(sk).map(String::as_str).unwrap_or("") != sv.as_str() {
            return false;
        }
    }
    if !e.watched_labels.is_empty() {
        let cur_stamp = label_stamp(projects);
        if e.label_rev.load(std::sync::atomic::Ordering::Relaxed) != cur_stamp {
            let here = super::reflabel::here();
            let names = super::reflabel::Names { local: projects.local, far: projects.far, here: &here };
            if e.watched_labels.iter().any(|(r, l)| names.label(r, &e.key.thread) != *l) { return false; }
            e.label_rev.store(cur_stamp, std::sync::atomic::Ordering::Relaxed);
        }
    }
    if !e.watched_launches.iter().all(|(id, old)| super::launched::unchanged(st, id, old.as_ref())) { return false }
    for (tid, title) in &e.watched_titles {
        if st.threads.get(tid).map(|t| t.title.as_str()).unwrap_or("") != title.as_str() {
            return false;
        }
    }
    true
}

fn timeline_cache_get(lookup: &TimelineCacheLookup<'_>, st: &State, projects: &super::mailpush::Projects) -> Option<std::sync::Arc<CachedTimeline>> {
    let cur_rel_ver = md::links::rel_cache_version();
    let mut guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
    let idx = guard.iter().rposition(|e| {
        lookup.matches(&e.key) && cached_timeline_valid(e, cur_rel_ver, st, projects)
    })?;
    let hit = std::sync::Arc::clone(&guard[idx]);
    let last = guard.len() - 1;
    if idx != last {
        let item = guard.remove(idx);
        guard.push(item);
    }
    drop(guard);
    let needs_rel_poke = hit.watched_rel_ver.is_some() && !hit.watched_rel_hrefs.is_empty();
    let needs_skill_poke = hit.watched_skills_ver.is_some() && hit.watched_skill_scope.is_some();
    if needs_rel_poke || needs_skill_poke {
        let should_poke = {
            let mut lp = hit.last_rel_poke.lock().unwrap_or_else(|e| e.into_inner());
            if lp.elapsed() >= TIMELINE_IO_TTL {
                *lp = std::time::Instant::now();
                true
            } else {
                false
            }
        };
        if should_poke {
            if needs_rel_poke {
                md::links::poke_rel_cache(&hit.key.rel_roots, &hit.watched_rel_hrefs);
            }
            if needs_skill_poke {
                if let Some((ref cwd, ..)) = hit.watched_skill_scope {
                    let _nb = crate::agents::skills::NonblockingSkillsGuard::enter();
                    let _ = try_refs(|| crate::agents::skills::popup_index(cwd));
                }
            }
        }
    }
    Some(hit)
}

fn timeline_cache_get_prefix(
    lookup: &TimelineCacheLookup<'_>,
    prefix_fp: (usize, u64, u64),
    st: &State,
    projects: &super::mailpush::Projects,
) -> Option<std::sync::Arc<CachedTimeline>> {
    let cur_rel_ver = md::links::rel_cache_version();
    let guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.iter().rev().find(|e| {
        e.prefix_fp == Some(prefix_fp)
            && lookup.matches_prefix_context(&e.key)
            && cached_timeline_valid(e, cur_rel_ver, st, projects)
    }).cloned()
}

fn fingerprint_ents(es: &[Ent]) -> (usize, u64, u64) {
    let mut h1: u64 = 0x243f_6a88_85a3_08d3;
    let mut h2: u64 = 0xcbf2_9ce4_8422_2325;
    #[inline(always)]
    fn mix(h1: &mut u64, h2: &mut u64, v: u64) {
        const K1: u64 = 0x517c_c1b7_2722_0a95;
        const K2: u64 = 0x9e37_79b9_7f4a_7c15;
        const K3: u64 = 0xbf58_476d_1ce4_e5b9;
        *h1 = (h1.rotate_left(5) ^ v).wrapping_mul(K1);
        *h2 = (h2.rotate_left(7) ^ v.wrapping_add(K2)).wrapping_mul(K3);
    }
    for e in es {
        let (a, b) = hash_bytes_128(e.id.as_bytes());
        mix(&mut h1, &mut h2, a); mix(&mut h1, &mut h2, b);
        mix(&mut h1, &mut h2, u64::from(e.msg));
        let (a, b) = hash_bytes_128(e.role.as_bytes());
        mix(&mut h1, &mut h2, a); mix(&mut h1, &mut h2, b);
        let (a, b) = hash_bytes_128(e.akind.as_bytes());
        mix(&mut h1, &mut h2, a); mix(&mut h1, &mut h2, b);
        let (a, b) = hash_bytes_128(e.text.as_bytes());
        mix(&mut h1, &mut h2, a); mix(&mut h1, &mut h2, b);
        mix(&mut h1, &mut h2, e.at);
    }
    (es.len(), h1, h2)
}

enum PrefixSplit<'a> {
    UserBoundary(usize),
    IntraTurn { u: usize, turn_at: u64, turn_user_id: &'a str },
}

fn prefix_split_safe_common(es: &[Ent], u: usize, running: bool, unread: &str) -> bool {
    // `newest_replies` only attaches `images` to the newest 30 assistant replies. If `es[u..]` has
    // `tail_asst` assistant replies, only the `<= 30` replies in `es[..u]` displaced out of the
    // newest-30 window could differ between rendering `es[..u]` alone vs full `es`.
    let tail_asst = es[u..].iter().filter(|e| e.msg && e.role == "assistant").count();
    if tail_asst > 0 {
        let displaced_has_img = es[..u].iter().rev()
            .filter(|e| e.msg && e.role == "assistant")
            .skip(30usize.saturating_sub(tail_asst))
            .take(tail_asst.min(30))
            .any(|e| crate::files::mimg::may(&e.text));
        if displaced_has_img { return false; }
    }
    // A warning in `es[u..]` could dedup against an identical warning in `es[..u]` via `Noise`.
    if es[u..].iter().any(|e| !e.msg && e.role == "warn") { return false; }
    // If running and an unread user message sits in `es[..u]`, its "not read yet" stamp depends on `running`/`unread`.
    if running && !unread.is_empty() && es[..u].iter().any(|e| e.msg && e.role == "user" && !e.id.is_empty() && unread.split(' ').any(|w| w == e.id)) {
        return false;
    }
    true
}

/// Find a safe prefix split boundary (`UserBoundary` or `IntraTurn`) where `es[..u]` is
/// 100% independent of any changes in `es[u..]` (streaming updates, new tool calls, new replies,
/// and `running`/`waiting`/`end`/`unread` transitions), so `TimelineCache` misses can reuse
/// `es[..u]`'s packed base array in O(1).
fn find_prefix_split<'a>(es: &'a [Ent], running: bool, waiting: bool, unread: &str) -> Option<PrefixSplit<'a>> {
    if es.len() < 4 { return None; }
    // Skip split when push cards are present so `mailpush::fold_bursts` / `push_summary` run over the whole page.
    if es.iter().any(|e| e.msg && !e.id.starts_with("@live:") && super::mailpush::card(&e.id, &e.akind, &e.text, e.at).is_some()) {
        return None;
    }
    // First try an intra-turn split inside the current turn: right after the latest completed
    // non-tool assistant message `es[u - 1]` that is already followed by another non-hub-note,
    // non-`:before` assistant message in `es[u..]`. During long agent turns with dozens of tool
    // calls and intermediate assistant messages, this avoids re-rendering the entire turn on every tool call.
    if let Some(last_u) = es.iter().rposition(|e| e.msg && (e.role == "user" || e.role == "system")) {
        if es[last_u].role == "user" && last_u + 2 < es.len() {
            let is_solid_asst = |e: &Ent| -> bool {
                e.msg
                    && e.role == "assistant"
                    && !hub_note(e)
                    && !e.id.ends_with(":before")
                    && !e.id.starts_with("@live:")
                    && !api_err(&e.text)
                    && !blank(e)
            };
            let mut seen_later_asst = false;
            let mut seen_tail_git = false;
            for u in (last_u + 2..es.len()).rev() {
                if !es[u].msg && es[u].akind == "git" {
                    seen_tail_git = true;
                }
                if is_solid_asst(&es[u]) {
                    seen_later_asst = true;
                }
                if seen_later_asst && !seen_tail_git && is_solid_asst(&es[u - 1]) {
                    if prefix_split_safe_common(es, u, running, unread) {
                        return Some(PrefixSplit::IntraTurn {
                            u,
                            turn_at: es[last_u].at,
                            turn_user_id: es[last_u].id.as_str(),
                        });
                    }
                    break;
                }
            }
        }
    }
    let u = (2..es.len()).rev().find(|&i| {
        let e = &es[i];
        e.msg
            && e.role == "user"
            && !e.text.starts_with(CARRY)
            && !agent_only(&e.role, &e.text)
            && incoming_info(&e.id, &e.role, &e.text).is_none()
            && !tool(&es[i - 1])
    })?;
    if !prefix_split_safe_common(es, u, running, unread) {
        return None;
    }
    // If waiting && !running, `waits` attaches to the newest assistant reply; require one in `es[u..]`.
    if waiting && !running && !es[u..].iter().any(|e| e.msg && e.role == "assistant" && !hub_note(e)) {
        return None;
    }
    // If running and `es[u..]` has only user messages, a tool fold in `es[..u]` could have `live = true`.
    if running && es[u..].iter().all(|e| e.msg && e.role == "user") && es[..u].iter().any(tool) {
        return None;
    }
    Some(PrefixSplit::UserBoundary(u))
}

fn timeline_cache_put(entry: std::sync::Arc<CachedTimeline>) {
    let mut guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|e| e.key != entry.key);
    let entry_bytes = entry.live_bytes();
    if entry_bytes > TIMELINE_PACKED_BYTES { return; }
    let mut total = entry_bytes + guard.iter().map(|e| e.live_bytes()).sum::<usize>();
    while !guard.is_empty() && (guard.len() >= TIMELINE_CACHE_CAP || total > TIMELINE_PACKED_BYTES) {
        let evicted = guard.remove(0);
        total = total.saturating_sub(evicted.live_bytes());
    }
    guard.push(entry);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ProcessedBlocksKey {
    len: usize,
    h1: u64,
    h2: u64,
    link_issues: bool,
    repo_h: u64,
    unbound: bool,
    rel_roots_h: u64,
}

const PROCESSED_HOT_CAP: usize = 512;
const PROCESSED_HOT_BYTES: usize = 8 << 20;
const PROCESSED_HOT_ITEM_MAX: usize = 512 << 10;

#[derive(Default)]
struct ProcessedBlocksCache {
    /// Bounded hot-decoded tier (cleared by `crate::retained::release_buffers()` / `trim_when_idle()`)
    /// so active/streaming pages avoid repeating `serde_json::from_slice` on unchanged entries during
    /// `TimelineCache` misses. Validated by `md::links::rel_cache_version()` instead of 30 s hard TTL.
    hot: crate::retained::Cache<ProcessedBlocksKey, (std::sync::Arc<Vec<Value>>, Option<u64>, std::sync::Arc<[String]>), PROCESSED_HOT_CAP, PROCESSED_HOT_BYTES>,
    /// Compact cold byte tier kept across idle trims.
    cold: crate::retained::Cache<ProcessedBlocksKey, (std::sync::Arc<[u8]>, Option<u64>, std::sync::Arc<[String]>), 1024, { 4 << 20 }>,
}

impl ProcessedBlocksCache {
    fn get_hot(&mut self, key: ProcessedBlocksKey) -> Option<(std::sync::Arc<Vec<Value>>, Option<u64>, std::sync::Arc<[String]>)> {
        let cur_ver = md::links::rel_cache_version();
        self.hot.get_if(key, |(_, rel_ver, _)| rel_ver.is_none_or(|v| v == cur_ver))
    }
    fn get_cold(&mut self, key: ProcessedBlocksKey) -> Option<(std::sync::Arc<[u8]>, Option<u64>, std::sync::Arc<[String]>)> {
        let cur_ver = md::links::rel_cache_version();
        self.cold.get_if(key, |(_, rel_ver, _)| rel_ver.is_none_or(|v| v == cur_ver))
    }
    fn put_hot(&mut self, key: ProcessedBlocksKey, blocks: std::sync::Arc<Vec<Value>>, weight: usize, rel_ver: Option<u64>, rel_hrefs: std::sync::Arc<[String]>) {
        self.hot.evict(&key);
        let cost = key.len.max(weight);
        if cost <= PROCESSED_HOT_ITEM_MAX {
            self.hot.put(key, (blocks, rel_ver, rel_hrefs), cost);
        }
    }
    fn put_cold(&mut self, key: ProcessedBlocksKey, bytes: Option<Vec<u8>>, rel_ver: Option<u64>, rel_hrefs: std::sync::Arc<[String]>) {
        self.cold.evict(&key);
        if let Some(bytes) = bytes {
            let cost = key.len.max(bytes.len() + 32);
            if cost <= 512 << 10 {
                self.cold.put(key, (bytes.into(), rel_ver, rel_hrefs), cost);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LiveParaKey {
    id_h: u64,
    text_len: usize,
    text_h1: u64,
    text_h2: u64,
    repo_h: u64,
    unbound: bool,
    is_far: bool,
    rel_roots_h: u64,
}

#[derive(Clone)]
struct LiveParaEntry {
    id: std::sync::Arc<str>,
    rel_ver: Option<u64>,
    value: std::sync::Arc<Value>,
}

const LIVE_PARA_CACHE_CAP: usize = 256;
const LIVE_PARA_CACHE_BYTES: usize = 4 << 20;
const LIVE_PARA_ITEM_MAX: usize = 512 << 10;

presenter_cache!(live_para_cache: crate::retained::Cache<LiveParaKey, LiveParaEntry, LIVE_PARA_CACHE_CAP, LIVE_PARA_CACHE_BYTES> = crate::retained::Cache::default());

presenter_cache!(processed_blocks_cache: ProcessedBlocksCache = ProcessedBlocksCache::default());

/// Release the hot-decoded `ProcessedBlocksCache` and `LiveParaCache` tiers (called by
/// `crate::retained::release_buffers()` / `trim_when_idle()`), keeping the compact cold byte tier intact.
#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
pub(crate) fn release_hot_processed_blocks() {
    let old = {
        let mut g = processed_blocks_cache().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut g.hot)
    };
    drop(old);
    let old_live = {
        let mut g = live_para_cache().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *g)
    };
    drop(old_live);
}

fn processed_blocks(
    text: &str,
    link_issues: bool,
    repo: &str,
    repo_h: u64,
    unbound: bool,
    rel_roots_h: u64,
    filter_blocks: &impl Fn(&mut Vec<Value>) -> (Option<u64>, Vec<String>),
) -> (Vec<Value>, Option<u64>, std::sync::Arc<[String]>) {
    let (h1, h2) = hash_bytes_128(text.as_bytes());
    let key = ProcessedBlocksKey {
        len: text.len(),
        h1,
        h2,
        link_issues,
        repo_h,
        unbound,
        rel_roots_h,
    };
    let cold_hit = {
        let mut g = processed_blocks_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((hit, rel_ver, rel_hrefs)) = g.get_hot(key) {
            return ((*hit).clone(), rel_ver, rel_hrefs);
        }
        g.get_cold(key)
    };
    if let Some((bytes, rel_ver, rel_hrefs)) = cold_hit {
        if let Ok(blocks) = serde_json::from_slice::<Vec<Value>>(&bytes) {
            let weight = crate::json_budget::array_weight(&blocks);
            if text.len().max(weight) <= PROCESSED_HOT_ITEM_MAX {
                let mut g = processed_blocks_cache().lock().unwrap_or_else(|e| e.into_inner());
                g.put_hot(key, std::sync::Arc::new(blocks.clone()), weight, rel_ver, std::sync::Arc::clone(&rel_hrefs));
            }
            return (blocks, rel_ver, rel_hrefs);
        }
    }
    // The processed cache owns these nodes. Going through md_blocks would
    // retain a second, unfiltered tree for every entry presented on desktop.
    let mut b = md_fresh(text);
    if link_issues {
        md::issues::link_nodes(&mut b, repo);
    }
    let (rel_ver, rel_hrefs_vec) = filter_blocks(&mut b);
    let rel_hrefs: std::sync::Arc<[String]> = rel_hrefs_vec.into();
    {
        let weight = crate::json_budget::array_weight(&b);
        let pack_cold = text.len() <= 512 << 10 && weight <= 512 << 10;
        let put_in_hot = text.len().max(weight) <= PROCESSED_HOT_ITEM_MAX;
        if put_in_hot || pack_cold {
            let shared = std::sync::Arc::new(b.clone());
            if put_in_hot {
                let mut g = processed_blocks_cache().lock().unwrap_or_else(|e| e.into_inner());
                g.put_hot(key, std::sync::Arc::clone(&shared), weight, rel_ver, std::sync::Arc::clone(&rel_hrefs));
            }
            if pack_cold {
                // Keep `serde_json::to_vec` off `state.read` when a Tokio runtime is active.
                // Under `cfg(test)` `processed_blocks_cache()` is thread-local (except under `memory-bench`
                // shared mode), so only offload when targeting the process-wide cache.
                #[cfg(not(test))]
                let can_offload = true;
                #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                let can_offload = crate::memory_bench::SHARED.load(std::sync::atomic::Ordering::Relaxed);
                #[cfg(all(test, not(all(feature = "memory-bench", target_os = "linux"))))]
                let can_offload = false;
                let cold_hrefs = std::sync::Arc::clone(&rel_hrefs);
                if can_offload {
                    if let Ok(h) = tokio::runtime::Handle::try_current() {
                        #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                        let pending = crate::memory_bench::Pending::new();
                        h.spawn_blocking(move || {
                            let bytes = serde_json::to_vec(&*shared).ok();
                            let mut g = processed_blocks_cache().lock().unwrap_or_else(|e| e.into_inner());
                            g.put_cold(key, bytes, rel_ver, cold_hrefs);
                            drop(g);
                            drop(shared);
                            #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                            drop(pending);
                        });
                    } else {
                        let bytes = serde_json::to_vec(&*shared).ok();
                        let mut g = processed_blocks_cache().lock().unwrap_or_else(|e| e.into_inner());
                        g.put_cold(key, bytes, rel_ver, cold_hrefs);
                    }
                } else {
                    let bytes = serde_json::to_vec(&*shared).ok();
                    let mut g = processed_blocks_cache().lock().unwrap_or_else(|e| e.into_inner());
                    g.put_cold(key, bytes, rel_ver, cold_hrefs);
                }
            }
        }
    }
    (b, rel_ver, rel_hrefs)
}

/// Lazy or pre-loaded source for `page_json` bound on the presenter thread via `CachedPageGuard`.
/// On a `TimelineCache` hit, `Lazy` never inflates or JSON-parses `page_json`.
#[derive(Clone)]
pub(crate) struct CachedPageSource {
    thread: String,
    loaded: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<Value>>>,
    loader: Option<std::sync::Arc<dyn Fn() -> std::sync::Arc<Value> + Send + Sync>>,
}

impl CachedPageSource {
    pub(crate) fn from_arc(page: std::sync::Arc<Value>) -> Self {
        let thread = page["thread"].as_str().unwrap_or("").to_string();
        let loaded = std::sync::Arc::new(std::sync::OnceLock::new());
        let _ = loaded.set(page);
        Self { thread, loaded, loader: None }
    }
    pub(crate) fn lazy(thread: String, loader: impl Fn() -> std::sync::Arc<Value> + Send + Sync + 'static) -> Self {
        Self {
            thread,
            loaded: std::sync::Arc::new(std::sync::OnceLock::new()),
            loader: Some(std::sync::Arc::new(loader)),
        }
    }
    #[inline]
    pub(crate) fn thread_matches(&self, thread: &str) -> bool {
        self.thread == thread
    }
    #[inline]
    pub(crate) fn try_loaded(&self) -> Option<std::sync::Arc<Value>> {
        self.loaded.get().map(std::sync::Arc::clone)
    }
    pub(crate) fn load(&self) -> std::sync::Arc<Value> {
        if let Some(v) = self.loaded.get() {
            return std::sync::Arc::clone(v);
        }
        let v = self.loader.as_ref().expect("CachedPageSource loader")();
        let _ = self.loaded.set(std::sync::Arc::clone(&v));
        v
    }
}

std::thread_local! {
    static CACHED_PAGE_JSON: std::cell::RefCell<Option<CachedPageSource>> = const { std::cell::RefCell::new(None) };
}


/// Schedules a single background task for any uncached message rows in the already-loaded
/// `CACHED_PAGE_JSON` and calls `on_changed` when any newly resolved message contains linkable files.
pub(crate) fn warm_cached_page_linkable_if_loaded_async(thread: &str, on_changed: impl FnOnce() + Send + 'static) {
    let loaded = CACHED_PAGE_JSON.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|s| s.thread_matches(thread))
            .and_then(|s| s.try_loaded())
    });
    if let Some(pj) = loaded {
        if let Some(rows) = pj.get("rows").and_then(Value::as_array) {
            crate::files::share::warm_linkable_page_rows_async(rows, on_changed);
        }
    }
}

/// RAII guard binding a cached `page_json` source on the presenter thread so `present.timeline`
/// avoids cloning (and on cold `WindowPageCache` hits, avoids even decompressing) 32 rows on
/// `TimelineCache` hits, and borrows them directly on misses.
pub(crate) struct CachedPageGuard {
    prev: Option<CachedPageSource>,
}

impl CachedPageGuard {
    pub(crate) fn set_source(page: Option<CachedPageSource>) -> Self {
        let prev = CACHED_PAGE_JSON.with(|c| std::mem::replace(&mut *c.borrow_mut(), page));
        Self { prev }
    }
}

impl Drop for CachedPageGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        CACHED_PAGE_JSON.with(|c| { *c.borrow_mut() = prev; });
    }
}

thread_local! {
    static CACHED_SUB_LOG: std::cell::RefCell<Option<std::sync::Arc<Value>>> = const { std::cell::RefCell::new(None) };
}

/// RAII guard binding a cached `subLog` `Arc<Value>` on the presenter thread so `rpc.view.update`
/// avoids deep-cloning the entire subagent log into `params["subLog"]` on every view update.
pub(crate) struct CachedSubLogGuard {
    prev: Option<std::sync::Arc<Value>>,
}

impl CachedSubLogGuard {
    pub(crate) fn set(sub_log: Option<std::sync::Arc<Value>>) -> Self {
        let prev = CACHED_SUB_LOG.with(|c| std::mem::replace(&mut *c.borrow_mut(), sub_log));
        Self { prev }
    }
}

impl Drop for CachedSubLogGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        CACHED_SUB_LOG.with(|c| { *c.borrow_mut() = prev; });
    }
}

/// Immutable `shown.thread` key bundle (`state`, `tools` when unmodified, `menu`, `working`,
/// `phase`, `permissions`, `picker`, `claude`, `planOnce`, `planMode`, `allowance`, `combo`)
/// deferred via `Arc` so `present.timeline` avoids deep-cloning them and `delta::diff_with_snaps`
/// skips them in O(1) when unchanged.
#[derive(Clone)]
pub(crate) struct DeferredThreadKeys {
    pub id: u64,
    pub map: std::sync::Arc<serde_json::Map<String, Value>>,
    pub defer_tools: bool,
}

/// Optional deferred `shown.thread` static/cached subtrees captured by `DeferredThreadGuard`
/// around `pr.view_presented(&params)` in `session/mod.rs` without changing `present/screen.rs`.
#[derive(Clone, Default)]
pub(crate) struct DeferredThreadParts {
    pub keys: Option<DeferredThreadKeys>,
    pub defer_commands: bool,
}

impl DeferredThreadParts {
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.keys.is_none() && !self.defer_commands
    }
}

thread_local! {
    static DEFERRED_THREAD_PARTS: std::cell::RefCell<Option<Option<DeferredThreadParts>>> = const { std::cell::RefCell::new(None) };
}

/// RAII guard enabling deferred `shown.thread` keys + static `commands` capture on the presenter thread.
pub(crate) struct DeferredThreadGuard {
    prev: Option<Option<DeferredThreadParts>>,
}

impl DeferredThreadGuard {
    pub(crate) fn enter() -> Self {
        let prev = DEFERRED_THREAD_PARTS.with(|c| c.borrow_mut().replace(None));
        Self { prev }
    }
    pub(crate) fn take(self) -> Option<DeferredThreadParts> {
        DEFERRED_THREAD_PARTS.with(|c| c.borrow_mut().as_mut().and_then(Option::take))
    }
}

impl Drop for DeferredThreadGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        DEFERRED_THREAD_PARTS.with(|c| { *c.borrow_mut() = prev; });
    }
}

#[inline]
fn defer_thread_parts_active() -> bool {
    DEFERRED_THREAD_PARTS.with(|c| c.borrow().is_some())
}

#[inline]
fn record_deferred_thread_parts(parts: DeferredThreadParts) {
    DEFERRED_THREAD_PARTS.with(|c| {
        if let Some(slot) = c.borrow_mut().as_mut() {
            *slot = Some(parts);
        }
    });
}

/// Hydrate deferred `shown.thread` `commands` and `keys` placeholders in place (preserving exact key order)
/// for full-body and long-draft replies.
pub(crate) fn hydrate_thread_parts_in_place(shown_map: &mut serde_json::Map<String, Value>, parts: &DeferredThreadParts) {
    let Some(tm) = shown_map.get_mut("thread").and_then(Value::as_object_mut) else { return };
    if parts.defer_commands && tm.get("commands").is_some_and(Value::is_null) {
        tm.insert("commands".into(), crate::session::composer::words());
    }
    if let Some(tk) = &parts.keys {
        for &k in super::keys::DEFERRED_KEYS_FIELDS {
            if k == "tools" && !tk.defer_tools { continue; }
            if tm.get(k).is_some_and(Value::is_null) {
                if let Some(v) = tk.map.get(k) {
                    tm.insert(k.into(), v.clone());
                }
            }
        }
    }
}

#[inline]
fn with_cached_sub_log<R>(fallback: &Value, f: impl FnOnce(&Value) -> R) -> R {
    if !fallback.is_null() {
        return f(fallback);
    }
    let arc = CACHED_SUB_LOG.with(|c| c.borrow().as_ref().cloned());
    match arc.as_deref() {
        Some(v) => f(v),
        None => f(fallback),
    }
}

#[cfg(test)]
pub(crate) fn clear_timeline_only_for_test() {
    if let Ok(mut guard) = timeline_cache().lock() {
        guard.clear();
    }
}

#[cfg(test)]
pub(crate) fn clear_timeline_cache_for_test() {
    clear_timeline_only_for_test();
    if let Ok(mut guard) = processed_blocks_cache().lock() {
        *guard = Default::default();
    }
}

#[allow(dead_code)] // used by screen-audit
pub fn thread_object_checked_with_session_and_info_defer(
    st: &State,
    hub: &str,
    thread: &str,
    params: &Value,
    session: &Value,
    hub_info: &Value,
    draft: &str,
    defer_picker_agents: bool,
    defer_entries: bool,
) -> Result<(Value, Option<(u64, std::sync::Arc<Value>)>, Option<DeferredEntries>, Option<super::viewer::DeferredViewerMech>), &'static str> {
    thread_object_checked_with_models_defer(
        st,
        hub,
        thread,
        params,
        session,
        hub_info,
        hub_info["models"].as_str(),
        draft,
        defer_picker_agents,
        defer_entries,
    )
}

#[allow(dead_code)] // used by screen-audit
pub fn thread_object_checked_with_models_defer(
    st: &State,
    hub: &str,
    thread: &str,
    params: &Value,
    session: &Value,
    hub_info: &Value,
    models_text: Option<&str>,
    draft: &str,
    defer_picker_agents: bool,
    defer_entries: bool,
) -> Result<(Value, Option<(u64, std::sync::Arc<Value>)>, Option<DeferredEntries>, Option<super::viewer::DeferredViewerMech>), &'static str> {
    let projects = super::mailpush::Projects { local: st, far: &[], joined: &HashMap::new() };
    thread_with_projects(st, hub, thread, params, session, hub_info, models_text, draft, defer_picker_agents, defer_entries, &projects)
}

pub(super) fn thread_with_projects(
    st: &State,
    hub: &str,
    thread: &str,
    params: &Value,
    session: &Value,
    hub_info: &Value,
    models_text: Option<&str>,
    draft: &str,
    defer_picker_agents: bool,
    defer_entries: bool,
    projects: &super::mailpush::Projects,
) -> Result<(Value, Option<(u64, std::sync::Arc<Value>)>, Option<DeferredEntries>, Option<super::viewer::DeferredViewerMech>), &'static str> {
    prof!("present.timeline");
    if let Some(reason)=metadata_refusal(st,thread) { return Err(reason) }
    let page = params.get("page").ok_or("page.missing")?;
    if page["thread"].as_str() != Some(thread) { return Err("page.owner") }
    let inline_rows = page.get("rows").and_then(Value::as_array).map(Vec::as_slice);
    let cached_page_source: Option<CachedPageSource> = if inline_rows.is_none() {
        CACHED_PAGE_JSON.with(|c| c.borrow().as_ref().filter(|s| s.thread_matches(thread)).cloned())
    } else {
        None
    };
    if inline_rows.is_none() && cached_page_source.is_none() {
        return Err("page.rows-missing");
    }
    // Keep `cached_page_source` lazy on `TimelineCache` hits when `params["page"]` carries
    // `pageSize` (and optional `foldBoundary`) plus precomputed `_fp`. Only inflate/load eagerly
    // if the stub lacks `pageSize` or `_fp` (legacy callers/tests).
    let mut cached_page_arc: Option<std::sync::Arc<Value>> = None;
    let t = st.threads.get(thread).ok_or("thread.missing")?;
    let is_chat = t.project == crate::sidebar::CHATS;
    // Mob.think.hide: a thought (tone "thinking") shows only while the setting `think` is on
    let think_on = st.settings.get("agent.thinking").map_or(false, |v| v == "on");
    // Bot.private: in a bot's conversation the hub's reports and notes to the bot are not rows
    let bot = st.bot_threads_has(thread);
    let backend_before = bot && page["backendBefore"] == true;
    let precomputed_fp = (page.get("_fpBb").and_then(Value::as_bool) == Some(backend_before))
        .then(|| page.get("_fp").and_then(RowsFingerprint::from_json))
        .flatten();
    let (fold_boundary_owned, page_size): (Option<std::borrow::Cow<'_, str>>, usize) = if let Some(rows) = inline_rows {
        let fb = page["foldBoundary"].as_str().map(std::borrow::Cow::Borrowed);
        let ps = page["pageSize"].as_u64().unwrap_or(32).min(rows.len() as u64) as usize;
        (fb, ps)
    } else if let (Some(ps), Some(_)) = (page.get("pageSize").and_then(Value::as_u64), precomputed_fp) {
        let fb = page["foldBoundary"].as_str().map(std::borrow::Cow::Borrowed);
        (fb, ps as usize)
    } else {
        let pj = cached_page_source.as_ref().unwrap().load();
        let rows_len = pj.get("rows").and_then(Value::as_array).ok_or("page.rows-missing")?.len();
        let fb = pj["foldBoundary"].as_str().map(|s| std::borrow::Cow::Owned(s.to_string()));
        let ps = pj["pageSize"].as_u64().unwrap_or(32).min(rows_len as u64) as usize;
        cached_page_arc = Some(pj);
        (fb, ps)
    };
    let fold_boundary = fold_boundary_owned.as_deref();
    let zone = person_zone(st);
    let running = t.turn == Turn::Running;
    let now_ms = params["now"].as_u64().unwrap_or(0);
    let end = match t.turn { Turn::Interrupted => 1, Turn::Failed => 3, _ => 0 };
    let subs = with_cached_sub_log(&params["subLog"], |sub_log| {
        super::panels::subs_at(st, thread, sub_log, now_ms / 1000)
    });
    // Signal.out: the turn ended but the thread waits on work it started (a subagent, a background shell, a watched job, a delegated task)
    let waiting = subs["live"].as_u64().unwrap_or(0) > 0 || st.pebble.has_active_task(thread);
    let mut kbuf = String::with_capacity(24 + thread.len());
    kbuf.push_str("wait.");
    kbuf.push_str(thread);
    let unread_raw = st.settings.get(kbuf.as_str()).map(String::as_str).unwrap_or("");
    kbuf.clear();
    kbuf.push_str("mail.push.ack_all.");
    kbuf.push_str(thread);
    let ack_all_at: u64 = st.settings.get(kbuf.as_str()).and_then(|v| v.parse().ok()).unwrap_or(0);
    // `#123` and `OWNER/REPO#123` in the messages' text link to GitHub's issues, in the project's repository on GitHub, or the default one for a project with none and a bot's conversation (md/issues.rs)
    let repo = if bot || is_chat { String::new() } else { st.projects.get(&t.project).and_then(|p| md::issues::repo_of(&crate::mirror::origin_of_root(&p.root))).unwrap_or_default() };
    let owner = crate::state::botplace::place_name([st], &t.project); // the bot whose own thread this is (bots/own.rs)
    let owned = crate::state::botplace::owned(&t.project);
    let unbound = bot || is_chat || owned || t.project == crate::sidebar::SCRATCH || t.project.is_empty() || st.runs.contains_key(thread);
    let proj_root = if unbound { "" } else { st.projects.get(&t.project).filter(|p| !p.removed).map(|p| p.root.as_str()).unwrap_or("") };
    let mut rel_roots: Vec<&str> = Vec::new();
    if !t.worktree.is_empty() { rel_roots.push(t.worktree.as_str()); }
    if !proj_root.is_empty() && !rel_roots.contains(&proj_root) { rel_roots.push(proj_root); }
    fn has_file_link(nodes: &[Value]) -> bool {
        nodes.iter().any(|n| {
            (n.get("tag").and_then(Value::as_str) == Some("a")
                && n.get("file").and_then(Value::as_bool) == Some(true)
                && n.get("ref").is_none())
                || n.get("kids").and_then(Value::as_array).is_some_and(|k| has_file_link(k))
        })
    }
    let filter_blocks = |b: &mut Vec<Value>| -> (Option<u64>, Vec<String>) {
        if !has_file_link(b) { return (None, Vec::new()) }
        if unbound || proj_root.is_empty() {
            md::links::filter_file_links(b, &|_| false);
            (None, Vec::new())
        } else if !thread.contains('~') {
            let ver = md::links::rel_cache_version();
            let hrefs: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
            md::links::filter_file_links(b, &|href| {
                let mut hs = hrefs.borrow_mut();
                if !hs.iter().any(|h| h == href) {
                    hs.push(href.to_string());
                }
                drop(hs);
                md::links::rel_exists_in_roots_cached(&rel_roots, href)
            });
            let hrefs = hrefs.into_inner();
            if hrefs.is_empty() { (None, hrefs) } else { (Some(ver), hrefs) }
        } else {
            (None, Vec::new())
        }
    };

    let compacting = params["compacting"] == true;
    let has_incoming = params["incoming"].as_array().is_some_and(|a| !a.is_empty());
    let cache_lookup = if !has_incoming {
        let rows_fp = match precomputed_fp {
            Some(fp) => fp,
            None => {
                let rows_ref: &[Value] = match inline_rows {
                    Some(a) => a,
                    None => {
                        let pj = cached_page_arc.get_or_insert_with(|| cached_page_source.as_ref().unwrap().load());
                        pj.get("rows").and_then(Value::as_array).map(Vec::as_slice).ok_or("page.rows-missing")?
                    }
                };
                fingerprint_rows(rows_ref, backend_before)
            }
        };
        let now_day = zone.as_ref().map(|z| z.wall(now_ms / 1000) / 86400);
        let fold_override = (params["action"] == "fold").then(|| params["value"].as_str().unwrap_or(""));
        Some(TimelineCacheLookup {
            thread,
            hub,
            rows_fp,
            page_size,
            fold_boundary,
            think_on,
            bot,
            zone: zone.as_ref(),
            running,
            waiting,
            end,
            unread: unread_raw,
            now_day,
            fold_opens: collect_fold_opens_borrowed(session),
            fold_override,
            ack_all_at,
            repo: &repo,
            unbound,
            rel_roots: &rel_roots,
        })
    } else {
        None
    };

    let mut ref_idx: Option<crate::session::composer::mention::RefIndex<'_>> = None;
    let mut skill_scope: Option<crate::session::composer::mention::SkillScope> = None;

    let repo_h = {
        let (a, b) = hash_bytes_128(repo.as_bytes());
        a ^ b.rotate_left(17)
    };
    let mut rel_roots_h: u64 = 0xcbf2_9ce4_8422_2325;
    for r in &rel_roots {
        let (a, b) = hash_bytes_128(r.as_bytes());
        rel_roots_h = (rel_roots_h.rotate_left(7) ^ a ^ b.rotate_left(13)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    // Only posted messages belong in the history. While a turn runs, append the finished paragraphs of the reply being
    // written and the same Working indicator on cache hits, misses and deferred views.
    let paras = |backend: bool| -> Vec<std::sync::Arc<Value>> {
        if backend { return vec![] }
        let Some(arr) = params["liveParas"].as_array().filter(|a| !a.is_empty()) else {
            return vec![];
        };
        let cur_ver = md::links::rel_cache_version();
        let eff_unbound = unbound || proj_root.is_empty();
        let is_far = thread.contains('~');
        arr.iter().filter_map(|p| {
            let (id, text) = (p["id"].as_str()?, p["text"].as_str()?);
            let (ia, ib) = hash_bytes_128(id.as_bytes());
            let (text_h1, text_h2) = hash_bytes_128(text.as_bytes());
            let key = LiveParaKey {
                id_h: ia ^ ib.rotate_left(17),
                text_len: text.len(),
                text_h1,
                text_h2,
                repo_h,
                unbound: eff_unbound,
                is_far,
                rel_roots_h,
            };
            {
                let mut g = live_para_cache().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(hit) = g.get_if(key, |e| {
                    e.id.as_ref() == id
                        && e.rel_ver.is_none_or(|v| v == cur_ver)
                        && e.value["text"].as_str() == Some(text)
                }) {
                    return Some(hit.value);
                }
            }
            let (blocks, rel_ver, _) = processed_blocks(text, text.contains('#'), &repo, repo_h, unbound, rel_roots_h, &filter_blocks);
            let val = std::sync::Arc::new(paras_entry(id, text, blocks));
            let cost = text.len().max(crate::json_budget::weight(&val));
            if cost <= LIVE_PARA_ITEM_MAX {
                let mut g = live_para_cache().lock().unwrap_or_else(|e| e.into_inner());
                g.evict(&key);
                g.put(key, LiveParaEntry {
                    id: std::sync::Arc::from(id),
                    rel_ver,
                    value: std::sync::Arc::clone(&val),
                }, cost);
            }
            Some(val)
        }).collect()
    };
    let here_cell: std::cell::OnceCell<String> = std::cell::OnceCell::new();
    let label_for = |r: &md::refs::Ref| -> Option<super::reflabel::Label> {
        let here = here_cell.get_or_init(super::reflabel::here);
        let names = super::reflabel::Names { local: projects.local, far: projects.far, here };
        names.label(r, thread)
    };
    // the reply being written names its references too (its paragraphs are kept by their text, so the names go on a copy)
    let paras = |backend: bool| -> Vec<std::sync::Arc<Value>> {
        paras(backend).into_iter().map(|p| {
            if !p["text"].as_str().is_some_and(super::reflabel::may) { return p }
            let mut v = std::sync::Arc::unwrap_or_clone(p);
            if let Some(b) = v.get_mut("blocks").and_then(Value::as_array_mut) { super::reflabel::apply(b, &mut |r| label_for(r)) }
            std::sync::Arc::new(v)
        }).collect()
    };
    let timeline = |cached: &CachedTimeline| {
        let paras = paras(cached.backend);
        let mut tail = Vec::with_capacity(cached.tail_entries.len() + paras.len() + usize::from(running));
        tail.extend(cached.tail_entries.iter().cloned());
        tail.extend(paras);
        if running { tail.push(std::sync::Arc::new(working_entry_for(thread, compacting))); }
        let entries = DeferredEntries { base_id: cached.entries_id, base: cached.entries.clone(), tail };
        if defer_entries { (Value::Null, Some(entries)) } else { (entries.materialize(), None) }
    };
    let (entries_val, deferred_entries, push_summary, why, newest_id) = if let Some(cached) =
        cache_lookup.as_ref().and_then(|k| timeline_cache_get(k, st, projects)) {
        let (ev, de) = timeline(&cached);
        (ev, de, cached.push_summary.clone(), cached.why.clone(), cached.newest_id.clone())
    } else {
        let rows_slice: &[Value] = match inline_rows {
            Some(a) => a,
            None => {
                let pj = cached_page_arc.get_or_insert_with(|| cached_page_source.as_ref().unwrap().load());
                pj.get("rows").and_then(Value::as_array).map(Vec::as_slice).ok_or("page.rows-missing")?
            }
        };
        let page_size = page_size.min(rows_slice.len());
        let mut es = page_ents(&rows_slice[..page_size], thread).ok_or("row.malformed-or-foreign")?;
        let newest_id = es.last().map(|e| e.id.clone()); // U.Hold.newest over the whole page (a hidden thought included)
        if !think_on {
            es.retain(|e| !(!e.msg && e.role == "thinking"));
        }
        let mut backend = false;
        if bot {
            for e in es.iter_mut().filter(|e| is_steer(e)) { let said = steer_said(&e.role, &e.akind, &e.text); if said != e.text { e.text = said.into(); } }
            let (hidden, after) = backend_replies_for_page(&rows_slice[page_size..], thread, &es, page["backendBefore"] == true);
            backend = after;
            es.retain(|e| !(e.msg && (bot_private(&e.id, &e.role, &e.text) || hidden.contains(&e.id))));
        }
        let linkable_ver_start = crate::files::share::linkable_version();
        let skills_ver_start = crate::agents::skills::popup_cache_gen();
        let mimg_ver_start = crate::files::mimg::paths_version();
        let _ = crate::files::share::take_cold_miss();
        let _ = crate::files::mimg::take_folder_used();
        let watched_settings: std::cell::RefCell<Vec<(String, String)>> = std::cell::RefCell::new(Vec::new());
        let record_setting = |k: String| -> String {
            let v = st.settings.get(&k).cloned().unwrap_or_default();
            watched_settings.borrow_mut().push((k, v.clone()));
            v
        };
        let mark = |msg: &str| -> u8 {
            let sv = record_setting(format!("stopped.{msg}"));
            if sv == "1" { return 1 }
            let fv = record_setting(format!("failed.{msg}"));
            if fv == "1" { 3 } else { 0 }
        };
        // the person's messages on their way in (the hub took them; the agent logs each when it takes it, after an account check or behind a turn):
        // at the end, in the order sent, as the person's own rows (a reply with its "In reply to" chip), "not read yet" while a turn runs
        let (mut es, unread) = with_incoming(es, unread_raw, &params["incoming"]);
        let unread = unread.as_str();
        // Filter step_base and dedup_ids once in place so `entries_w_with_blocks_deduped` never clones `es`.
        es.retain(|e| !step_base(e));
        dedup_ids(&mut es);
        let watched_rel_ver = std::cell::Cell::new(None::<u64>);
        let watched_rel_hrefs: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
        let render_blocks = |text: &str, link_issues: bool| -> Vec<Value> {
            let (b, rel_ver, rel_hrefs) = processed_blocks(text, link_issues, &repo, repo_h, unbound, rel_roots_h, &filter_blocks);
            if let Some(v) = rel_ver {
                watched_rel_ver.set(Some(match watched_rel_ver.get() {
                    Some(prev) => prev.min(v),
                    None => v,
                }));
            }
            if !rel_hrefs.is_empty() {
                let mut dst = watched_rel_hrefs.borrow_mut();
                for h in rel_hrefs.iter() {
                    if !dst.iter().any(|x| x == h) {
                        dst.push(h.clone());
                    }
                }
            }
            b
        };
        let fold_open_fn = |id: &str| super::window::fold_choice_with_session(params, session, id);
        let mut watched_launches = Vec::new();
        let mut watched_titles: Vec<(String, String)> = Vec::new();
        let mut watched_projects: Vec<super::mailpush::ProjectWatch> = Vec::new();
        let mut watched_labels: Vec<(md::refs::Ref, Option<super::reflabel::Label>)> = Vec::new();
        let mut watched_refs: Vec<WatchedRefMsg> = Vec::new();
        let mut has_machine_refs = false;
        let mut has_model_refs = false;
        let mut has_skill_word = false;
        let mut refs_failed = false;
        let mut watched_skill_scope: Option<(String, String, String, String, bool, String)> = None;
        let mut post_process = |entries: &mut Vec<Value>| {
            // Resolve sender thread titles on incoming inter-thread / delegated-task cards so the header names the thread cleanly
            for e in entries.iter_mut() {
                if e["kind"] == "incoming" {
                    if let Some(from) = e["from"].as_str().filter(|f| !f.is_empty()) {
                        let title = st.threads.get(from).map(|t| t.title.as_str()).unwrap_or("");
                        watched_titles.push((from.to_string(), title.to_string()));
                        if !title.is_empty() {
                            if e["category"] == "thread" && e["label"] == "From subthread" {
                                e["label"] = json!(format!("From {title}"));
                            } else if e["category"] == "task" && e["meta"].as_str().is_some_and(|m| !m.is_empty()) {
                                e["fromTitle"] = json!(title);
                            }
                        }
                    }
                }
            }
            // halt cards (agents/halt.rs): a turn ended out of memory or out of context, its row drawn as a card with its actions
            for e in entries.iter_mut() {
                if e["kind"] == "act" {
                    let id = e["id"].as_str().unwrap_or("").to_string();
                    let raw = record_setting(crate::agents::halt::key(thread, &id));
                    if let Some(c) = (!raw.is_empty()).then(|| serde_json::from_str::<Value>(&raw).ok()).flatten() {
                        let waits = c["why"] == "full" && crate::agents::halt::waits_for(&record_setting(crate::agents::halt::wait_key(thread))) == id;
                        *e = crate::agents::halt::entry(&id, e["text"].as_str().unwrap_or(""), &c, waits);
                    }
                }
            }
            crate::agents::halt::drop_echoes(entries);
            // the thread's skills and ref index, looked up once and only when a message names one
            for e in entries.iter_mut() {
                if let Some(push) = e.get_mut("push") {
                    projects.enrich(push, |w| {
                        if !watched_projects.iter().any(|prev: &super::mailpush::ProjectWatch| prev.same_target(&w)) {
                            watched_projects.push(w);
                        }
                    });
                }
                if e["kind"] == "term" { let id = e["id"].as_str().unwrap_or("").to_string(); e["key"] = json!(term_key(thread, &id)); }
                // a linked machine's reply: its pictures are files there, asked for through its thread (files/imgroutes.rs)
                if thread.contains('~') && e["kind"] == "assistant" && e["images"].is_array() {
                    let paths = crate::files::mimg::peer_paths(e["text"].as_str().unwrap_or(""));
                    e["images"] = json!(images_for_paths(&format!("{thread}|{}", e["id"].as_str().unwrap_or("")), &paths));
                }
                // a thread, project, room or bot the text names is shown by its name (reflabel.rs), looked up again when the cache is
                if e["text"].as_str().is_some_and(super::reflabel::may) {
                    let mut name = |r: &md::refs::Ref| {
                        if let Some((_, l)) = watched_labels.iter().find(|(k, _)| k == r) { return l.clone() }
                        let l = label_for(r);
                        watched_labels.push((r.clone(), l.clone()));
                        l
                    };
                    if let Some(b) = e.get_mut("blocks").and_then(Value::as_array_mut) { super::reflabel::apply(b, &mut name) }
                    else if e["kind"] == "user" {
                        let links = super::reflabel::links_with(e["text"].as_str().unwrap_or(""), &mut name);
                        if !links.is_empty() { e["links"] = Value::Array(links) }
                    }
                }
                if e["kind"] == "user" {
                    let text = e["text"].as_str().unwrap_or("");
                    let Some(refs) = try_refs(|| {
                        use crate::session::composer::mention;
                        let stxt = mention::sigil_text(text);
                        let mut refs = if !stxt.is_empty() {
                            let resolved = ref_idx.get_or_insert_with(|| mention::RefIndex::new(st)).refs_in(hub, &stxt);
                            if stxt.split(' ').any(|w| w.starts_with('~')) {
                                has_machine_refs = true;
                            }
                            if stxt.split(' ').any(|w| w.starts_with('&')) {
                                has_model_refs = true;
                            }
                            if !watched_refs.iter().any(|w| w.sigil_text == stxt) {
                                watched_refs.push(WatchedRefMsg { sigil_text: stxt, resolved: resolved.clone() });
                            }
                            resolved
                        } else { vec![] };
                        if mention::has_skill_word(text) {
                            has_skill_word = true;
                            let facts = watched_skill_scope.get_or_insert_with(|| mention::skill_facts(st, thread)).clone();
                            refs.extend(mention::skill_refs(skill_scope.get_or_insert_with(|| mention::skill_scope_of(facts)), text));
                        }
                        refs
                    }) else {
                        // Never reuse a partially decorated prefix on the next request.
                        refs_failed = true;
                        continue;
                    };
                    if !refs.is_empty() { e["refs"] = Value::Array(refs); }
                }
                let kind = e["kind"].as_str().unwrap_or("");
                if matches!(kind, "user" | "assistant") {
                    let id = e["id"].as_str().unwrap_or("").to_string();
                    if !id.is_empty() && !id.starts_with("@live:") && !id.starts_with("@working:") {
                        // the person's message a bot's answer closes the loop for
                        if kind == "assistant" { super::replyref::attach(e, &record_setting(super::replyref::key(thread, &id))) }
                        let raw = record_setting(super::launched::key(thread, &id));
                        if !raw.is_empty() {
                            let text = e["text"].as_str().unwrap_or("");
                            let push_urls = super::launched::push_urls(e.get("push"));
                            let items = super::launched::for_entry(&raw, text, &push_urls, |tid| {
                                let live = super::launched::live(st, tid);
                                watched_launches.push((tid.to_string(), live.clone()));
                                live
                            });
                            if !items.is_empty() {
                                e["launched"] = Value::Array(items);
                            }
                        }
                    }
                }
            }
        };
        // Signal.why: the first error of the thread's last turn (newest first, stopping at the person's message), at most 400 characters
        let why: String = es.iter().rev().take_while(|e| !(e.msg && e.role == "user")).find(|e| !e.msg && e.role == "error").map(|e| e.text.trim().chars().take(400).collect()).unwrap_or_default();
        let split_opt = cache_lookup.as_ref().and_then(|_| find_prefix_split(&es, running, waiting, unread));
        if let (Some(lookup), Some(split)) = (cache_lookup.as_ref(), split_opt) {
            let (u, intra_turn, tail_ctx, prefix_ctx) = match split {
                PrefixSplit::UserBoundary(u) => (
                    u,
                    false,
                    SplitSliceCtx { intra_prefix: false, is_tail: true, tail_turn_start: None },
                    SplitSliceCtx::default(),
                ),
                PrefixSplit::IntraTurn { u, turn_at, turn_user_id } => {
                    let turn_mark = mark(turn_user_id);
                    (
                        u,
                        true,
                        SplitSliceCtx { intra_prefix: false, is_tail: true, tail_turn_start: Some((turn_at, turn_mark)) },
                        SplitSliceCtx { intra_prefix: true, is_tail: false, tail_turn_start: None },
                    )
                }
            };
            let mut pfp = fingerprint_ents(&es[..u]);
            if intra_turn {
                pfp.1 ^= 0x9e37_79b9_7f4a_7c15;
            }
            let mut tail_ents = entries_w_with_blocks_deduped_ctx(&es[u..], fold_boundary, running, waiting, unread, &fold_open_fn, now_ms, zone.as_ref(), &mark, end, &render_blocks, tail_ctx).ok_or("rows.unsupported")?;
            post_process(&mut tail_ents);
            let (entries_id, entries_arc, prev_opt) = if let Some(prev) = timeline_cache_get_prefix(lookup, pfp, st, projects) {
                (prev.entries_id, std::sync::Arc::clone(&prev.entries), Some(prev))
            } else {
                let mut prefix_ents = entries_w_with_blocks_deduped_ctx(&es[..u], fold_boundary, false, false, "", &fold_open_fn, now_ms, zone.as_ref(), &mark, 0, &render_blocks, prefix_ctx).ok_or("rows.unsupported")?;
                post_process(&mut prefix_ents);
                (next_timeline_id(), std::sync::Arc::new(crate::retained::Packed::timeline(prefix_ents)), None)
            };
            let had_linkable_miss = crate::files::share::take_cold_miss();
            let had_mimg_folder = crate::files::mimg::take_folder_used();
            let mut watched_linkable_ver = (had_linkable_miss || tail_ents.iter().any(|e| e.get("files").is_some()) || prev_opt.is_none() && entries_arc.get_hot().as_array().is_some_and(|a| a.iter().any(|e| e.get("files").is_some())))
                .then_some(linkable_ver_start);
            let mut watched_mimg_ver = had_mimg_folder.then_some(mimg_ver_start);
            let mut watched_skills_ver = has_skill_word.then_some(skills_ver_start);
            let mut ws = watched_settings.into_inner();
            let mut rel_hrefs = watched_rel_hrefs.into_inner();
            let mut rel_ver_out = watched_rel_ver.get();
            if let Some(prev) = prev_opt {
                ws.extend(prev.watched_settings.iter().cloned());
                watched_launches.extend(prev.watched_launches.iter().cloned());
                watched_titles.extend(prev.watched_titles.iter().cloned());
                for w in &prev.watched_labels { if !watched_labels.contains(w) { watched_labels.push(w.clone()) } }
                for w in &prev.watched_refs {
                    if !watched_refs.iter().any(|cur| cur.sigil_text == w.sigil_text) {
                        watched_refs.push(w.clone());
                    }
                }
                has_machine_refs |= prev.has_machine_refs;
                has_model_refs |= prev.has_model_refs;
                if watched_skill_scope.is_none() { watched_skill_scope = prev.watched_skill_scope.clone(); }
                if watched_linkable_ver.is_none() { watched_linkable_ver = prev.watched_linkable_ver; }
                if watched_mimg_ver.is_none() { watched_mimg_ver = prev.watched_mimg_ver; }
                if watched_skills_ver.is_none() { watched_skills_ver = prev.watched_skills_ver; }
                if let Some(pv) = prev.watched_rel_ver {
                    rel_ver_out = Some(match rel_ver_out { Some(v) => v.min(pv), None => pv });
                }
                rel_hrefs.extend(prev.watched_rel_hrefs.iter().cloned());
            }
            ws.sort_unstable();
            ws.dedup();
            watched_launches.sort_unstable();
            watched_launches.dedup();
            watched_titles.sort_unstable();
            watched_titles.dedup();
            rel_hrefs.sort_unstable();
            rel_hrefs.dedup();
            let tail_bytes: usize = tail_ents.iter().map(|v| crate::json_budget::weight(v)).sum();
            let tail_arcs: Vec<std::sync::Arc<Value>> = tail_ents.into_iter().map(std::sync::Arc::new).collect();
            let key = cache_lookup.unwrap().into_owned();
            let now = std::time::Instant::now();
            let versions = ref_versions(has_machine_refs, has_model_refs);
            let (machines_ptr_now, models_ptr_now) = versions.unwrap_or_default();
            let cached = std::sync::Arc::new(CachedTimeline {
                key,
                entries_id,
                entries: entries_arc,
                prefix_fp: Some(pfp),
                tail_entries: tail_arcs,
                tail_bytes,
                push_summary: None,
                why: why.clone(),
                newest_id: newest_id.clone(),
                backend,
                watched_settings: ws,
                watched_titles,
                watched_launches,
                watched_labels,
                label_rev: std::sync::atomic::AtomicU64::new(label_stamp(projects)),
                watched_projects,
                watched_refs,
                has_machine_refs,
                has_model_refs,
                ref_rev: std::sync::atomic::AtomicU64::new(st.ref_rev),
                machines_ptr: std::sync::atomic::AtomicUsize::new(machines_ptr_now),
                models_ptr: std::sync::atomic::AtomicUsize::new(models_ptr_now),
                watched_skill_scope,
                watched_linkable_ver,
                watched_skills_ver,
                watched_rel_ver: rel_ver_out,
                watched_mimg_ver,
                watched_rel_hrefs: rel_hrefs,
                last_rel_poke: std::sync::Mutex::new(now),
            });
            if !refs_failed && versions.is_some() { timeline_cache_put(std::sync::Arc::clone(&cached)); }
            let (ev, de) = timeline(&cached);
            (ev, de, None, why, newest_id)
        } else {
            let mut entries = entries_w_with_blocks_deduped(&es, fold_boundary, running, waiting, unread, &fold_open_fn, now_ms, zone.as_ref(), &mark, end, &render_blocks).ok_or("rows.unsupported")?;
            let is_id_acked = |id: &str| {
                let v = record_setting(super::mailpush::ack_key(id));
                !v.is_empty() && v != "0"
            };
            // (before cards fold: two that answer different messages stay two)
            for e in entries.iter_mut().filter(|e| e["push"].is_object()) { let k = super::replyref::key(thread, e["id"].as_str().unwrap_or("")); super::replyref::attach(e, &record_setting(k)) }
            super::mailpush::fold_bursts(&mut entries, ack_all_at, &is_id_acked, super::mailpush::BURST_FOLD_SECS);
            let push_summary = super::mailpush::apply_acks_and_summary(&mut entries, ack_all_at, &is_id_acked);
            post_process(&mut entries);
            let had_linkable_miss = crate::files::share::take_cold_miss();
            let had_mimg_folder = crate::files::mimg::take_folder_used();
            let watched_linkable_ver = (had_linkable_miss || entries.iter().any(|e| e.get("files").is_some()))
                .then_some(linkable_ver_start);
            let watched_mimg_ver = had_mimg_folder.then_some(mimg_ver_start);
            let watched_skills_ver = has_skill_word.then_some(skills_ver_start);
            if let Some(lookup) = cache_lookup {
                let key = lookup.into_owned();
                let mut ws = watched_settings.into_inner();
                ws.sort_unstable();
                ws.dedup();
                watched_launches.sort_unstable();
                watched_launches.dedup();
                watched_titles.sort_unstable();
                watched_titles.dedup();
                let mut rel_hrefs = watched_rel_hrefs.into_inner();
                rel_hrefs.sort_unstable();
                rel_hrefs.dedup();
                let entries_id = next_timeline_id();
                let entries_arc = std::sync::Arc::new(crate::retained::Packed::timeline(entries));
                let now = std::time::Instant::now();
                let versions = ref_versions(has_machine_refs, has_model_refs);
                let (machines_ptr_now, models_ptr_now) = versions.unwrap_or_default();
                let cached = std::sync::Arc::new(CachedTimeline {
                    key,
                    entries_id,
                    entries: entries_arc,
                    prefix_fp: None,
                    tail_entries: Vec::new(),
                    tail_bytes: 0,
                    push_summary: push_summary.clone(),
                    why: why.clone(),
                    newest_id: newest_id.clone(),
                    backend,
                    watched_settings: ws,
                    watched_titles,
                    watched_launches,
                    watched_labels,
                    label_rev: std::sync::atomic::AtomicU64::new(label_stamp(projects)),
                    watched_projects,
                    watched_refs,
                    has_machine_refs,
                    has_model_refs,
                    ref_rev: std::sync::atomic::AtomicU64::new(st.ref_rev),
                    machines_ptr: std::sync::atomic::AtomicUsize::new(machines_ptr_now),
                    models_ptr: std::sync::atomic::AtomicUsize::new(models_ptr_now),
                    watched_skill_scope,
                    watched_linkable_ver,
                    watched_skills_ver,
                    watched_rel_ver: watched_rel_ver.get(),
                    watched_mimg_ver,
                    watched_rel_hrefs: rel_hrefs,
                    last_rel_poke: std::sync::Mutex::new(now),
                });
                if !refs_failed && versions.is_some() { timeline_cache_put(std::sync::Arc::clone(&cached)); }
                let (ev, de) = timeline(&cached);
                (ev, de, push_summary, why, newest_id)
            } else {
                // before the person's messages on their way in: a message that cuts the reply is logged after what was written of it
                let at = entries.iter().position(|e| params["incoming"].as_array().into_iter().flatten().any(|m| m["id"] == e["id"])).unwrap_or(entries.len());
                entries.splice(at..at, paras(backend).into_iter().map(std::sync::Arc::unwrap_or_clone));
                // Mob.pending: a thread that works shows the agent's "Working" row after its last entry
                if running {
                    entries.push(working_entry_for(thread, compacting));
                }
                (Value::Array(entries), None, push_summary, why, newest_id)
            }
        }
    };
    let (keys_id, state_keys_arc, agents_pair) = super::keys::keys_with_defer_arc(st, thread, now_ms / 1000, &why, models_text, zone.as_ref()).ok_or_else(||state_keys_refusal(st,thread))?;
    let deferred_picker_agents = if defer_picker_agents { Some(agents_pair.clone()) } else { None };
    let defer_parts = defer_picker_agents && defer_thread_parts_active();
    // Keep only the non-overwritten static defaults in `STATIC_BASE_MAP` and borrow `STATIC_VIEWER_TEMPLATE`
    // to avoid cloning & immediately dropping 20+ overwritten keys (`menu`, `permissions`, `picker`, `tools`, `viewer`, ...).
    static STATIC_PARTS: std::sync::LazyLock<(serde_json::Map<String, Value>, Value)> = std::sync::LazyLock::new(|| {
        let mut full: serde_json::Map<String, Value> = serde_json::from_str(STATIC).expect("thread_static.json");
        let viewer_tmpl = full.remove("viewer").expect("viewer in thread_static.json");
        let mut base = serde_json::Map::with_capacity(12);
        for k in ["boat", "canChild", "chunk", "embs", "live", "parent", "sending", "term", "voice"] {
            if let Some(v) = full.remove(k) {
                base.insert(k.to_string(), v);
            }
        }
        (base, viewer_tmpl)
    });
    let mut o: serde_json::Map<String, Value> = serde_json::Map::with_capacity(48);
    for (k, v) in &STATIC_PARTS.0 {
        o.insert(k.clone(), v.clone());
    }
    // the viewer panel the thread has open (Board, Schematic, 3D; other pages are not ported)
    let (mut viewer, deferred_viewer_mech) = {
        prof!("present.viewer");
        super::viewer::viewer_json_with_defer(st, &STATIC_PARTS.1, session, defer_entries).ok_or("viewer.page-not-ported")?
    };
    // the rail's live signals that the hub's info carries: the files the thread changed, a loaded browser page, its terminals (present/rail.rs)
    if viewer["rail"].is_array() {
        let (_, url) = super::identity_context::browser(hub_info, thread);
        super::rail::live(&mut viewer["rail"], super::rail::diff_files(hub_info, thread), !url.is_empty() && url != "about:blank", &super::rail::terminal(hub_info, thread));
    }
    // Placeholder until embed::runtime_picture(root, board_file) is available.
    viewer["runtime"] = json!({"support":"unknown"});
    if viewer["identity"]["page"] == "browser" {
        let (title, url) = super::identity_context::browser(hub_info, thread);
        if !url.is_empty() {
            viewer["identity"]["url"] = json!(url);
            if !title.is_empty() { viewer["identity"]["title"] = json!(title); }
        }
    }
    viewer["mode"] = super::viewer::surface_with_session(st, &viewer, params, session, thread);
    viewer["kicadEngine"] = json!(kicad_engine(st));
    // Local desktop compares this session's hub PID with credentials from
    // the accepted Unix socket. The PID alone never grants a human claim.
    viewer["kicadHubPid"] = json!(std::process::id());
    o.insert("viewer".into(), viewer);
    o.insert("diff".into(), crate::session::pages::diff_json(session, thread));
    o.insert("id".into(), json!(format!("{hub}|{thread}")));
    if let Some(ps) = push_summary { o.insert("pushSummary".into(), ps); }
    o.insert("title".into(), json!(t.title));
    // the header's crumb names the project (and opens its page): its raw id and title
    o.insert("project".into(), if let Some(name) = &owner { json!({"id": t.project, "title": name, "bot": crate::state::botplace::owner(&t.project)}) } else { json!({"id": t.project, "title": if is_chat { crate::sidebar::CHATS_TITLE } else { st.projects.get(&t.project).map(|p| p.title.as_str()).unwrap_or("") }}) });
    o.insert("branch".into(), json!(if is_chat { "" } else { t.branch.as_str() }));
    if is_chat {
        o.insert("chat".into(), json!(true));
        o.insert("canChild".into(), json!(false));
    }
    o.insert("readingSeen".into(), json!(newest_id.as_deref().unwrap_or("-")));
    o.insert("entries".into(), entries_val);
    // the agent's to-do list and its background work (null while there is none; the client opens and shuts them)
    o.insert("todos".into(), super::panels::todos(st, thread));
    o.insert("subs".into(), subs);
    // the OS sandbox its agent runs in (agents/sandbox/view.rs): the header's shield and the sheet behind it; absent until this machine was probed
    if let Some(v) = sandbox_of(st, &t.project, thread, hub_info) { o.insert("sandbox".into(), v); }
    // the subagent the window has open over this thread (session `sub`), its own timeline: the client draws it in place of the entries, with a way back
    o.insert("subView".into(), if params["subView"]["thread"].as_str() == Some(thread) { params["subView"].clone() } else { Value::Null });
    // Render.native_screen: thread.earlier = window.remaining when the host sent a window, else the page's own hidden count (0 on the newest page)
    let earlier = if params["window"].is_object() { params["window"]["remaining"].as_u64().unwrap_or(0) } else { 0 };
    o.insert("earlier".into(), json!(earlier));
    // AT.Att.max: the attachment limit in bytes from files.max.mb (default 512 MB, between 1 and 4000)
    let mb = st.settings.get("files.max.mb").and_then(|v| v.trim().parse::<u64>().ok()).map_or(512, |n| n.clamp(1, 4000));
    o.insert("cap".into(), json!(mb * 1048576));
    // The draft, send button and action remain available even if the reference popup fails.
    let lang = st.settings.get("lang").map(String::as_str).unwrap_or("");
    // Mob.chip: the attachments waiting in `@att:<thread>` and the file still uploading in `@att.up:<thread>`
    let drafts_obj = session.get("drafts").and_then(Value::as_object).filter(|m| !m.is_empty());
    let atts = if let Some(dm) = drafts_obj {
        kbuf.clear();
        kbuf.push_str("@att:");
        kbuf.push_str(thread);
        crate::session::composer::att_paths(dm.get(kbuf.as_str()).and_then(Value::as_str).unwrap_or(""))
    } else {
        Vec::new()
    };
    o.insert("attaching".into(), Value::Array(atts.iter().map(|p| chip(p)).collect()));
    // Rpl: the message being replied to, shown over the composer
    let rid = drafts_obj.and_then(|dm| {
        kbuf.clear();
        kbuf.push_str("@reply:");
        kbuf.push_str(thread);
        dm.get(kbuf.as_str()).and_then(Value::as_str)
    }).unwrap_or("");
    o.insert("replying".into(), if rid.is_empty() { Value::Null } else {
        let rq = drafts_obj.and_then(|dm| {
            kbuf.clear();
            kbuf.push_str("@reply.q:");
            kbuf.push_str(thread);
            dm.get(kbuf.as_str()).and_then(Value::as_str)
        }).unwrap_or("");
        json!({"id": rid, "text": rq})
    });
    let uploading = drafts_obj.and_then(|dm| {
        kbuf.clear();
        kbuf.push_str("@att.up:");
        kbuf.push_str(thread);
        dm.get(kbuf.as_str()).and_then(Value::as_str)
    }).unwrap_or("");
    o.insert("uploading".into(), json!(uploading));
    // the side question over the composer, the masked box, and the words a client must not draw as a message (Draft.preview)
    o.insert("btw".into(), crate::session::composer::btw_json(session, thread));
    o.insert("secretBox".into(), crate::session::composer::secret_box(session, thread, &t.title, &secret_asks(st)));
    o.insert("commands".into(), if defer_parts { Value::Null } else { crate::session::composer::words() });
    // the reference popup (`@bot >thread %project #room`), from this hub's own state at the composer caret
    let caret = crate::session::composer::caret_of(session, thread, draft);
    let refs = Value::Array(crate::session::composer::mention::rows_at(st, thread, draft, caret));
    let mut c = crate::session::composer::fields_at(draft, caret, running, !atts.is_empty(), t.provider == "claude", &refs, lang).ok_or("composer.language")?;
    if defer_parts {
        for k in state_keys_arc.keys() {
            o.insert(k.clone(), Value::Null);
        }
    } else {
        for (k, v) in state_keys_arc.iter() {
            if k == "pickerAgents" && !defer_picker_agents {
                o.insert(k.clone(), (*agents_pair.1).clone());
            } else {
                o.insert(k.clone(), v.clone());
            }
        }
    }
    if caret != draft.len() { o.insert("draftCaret".into(), json!(caret)); }
    let mut asks = asks_json(st, thread, draft)?;
    for a in asks.iter_mut() {
        if let Some(Value::Array(b)) = a.get_mut("blocks") { filter_blocks(b); }
    }
    o.insert("asks".into(), Value::Array(asks));
    // Optional per-task spend budget (agents/budget.rs; off by default): non-destructive prompt when paused at the cap, null otherwise
    let budgets_on = crate::agents::budget::enabled(st.settings.get(crate::agents::budget::ENABLED_KEY).map(String::as_str).unwrap_or(""));
    o.insert("budget".into(), if budgets_on {
        let tok_pre = { let ep = format!("{}{}", st.settings.get("tok.epoch").map(String::as_str).unwrap_or(""), st.settings.get("tok.recount").map(String::as_str).unwrap_or("")); if ep.is_empty() { "tok.".to_string() } else { format!("tok.{ep}.") } };
        let spent_nano = super::tokstats::totals(st.settings.get(&format!("{tok_pre}t.{thread}")).map(String::as_str).unwrap_or("")).1;
        crate::agents::budget::picture(
            st.settings.get(&crate::agents::budget::paused_key(thread)).map(String::as_str).unwrap_or(""),
            st.settings.get(crate::agents::budget::DEFAULT_KEY).map(String::as_str).unwrap_or(""),
            st.settings.get(&crate::agents::budget::thread_key(thread)).map(String::as_str).unwrap_or(""),
            spent_nano,
        )
    } else { Value::Null });
    // Optional unattended usage-window stop (agents/quota.rs; off by default): non-destructive prompt when paused, null otherwise
    let now_s = now_ms / 1000;
    o.insert("quota".into(), if budgets_on {
        crate::agents::quota::picture(
            st.settings.get(&crate::agents::quota::paused_key(thread)).map(String::as_str).unwrap_or(""),
            st.settings.get(crate::agents::quota::FIVE_HOUR_KEY).map(String::as_str).unwrap_or(""),
            st.settings.get(crate::agents::quota::WEEKLY_KEY).map(String::as_str).unwrap_or(""),
            st.settings.get(&crate::agents::quota::override_key(thread)).map(String::as_str).unwrap_or(""),
            now_s,
            &|r| zone.as_ref().map(|z| clock(r, now_s, z)).unwrap_or_default(),
        )
    } else { Value::Null });
    o.insert("order".into(), order_json(st, thread, running));
    o.insert("review".into(), review_json(st, thread));
    // which viewer the desktop's Mech page uses (Settings › CAD, `viewer.mech`): "solidcraft" (the default) or "backplane", its own 3D viewer
    o.insert("mechView".into(), json!(mech_view(st)));
    // the messages waiting for the agent, above the composer (session/composer.rs queue_json)
    let (mut queue, queued) = crate::session::composer::queue_json(st.queue.get(thread).map(Vec::as_slice).unwrap_or(&[]), running);
    // and first, a thread elsewhere's messages that have not reached its machine (net/farsend.rs: Sending, Unsent, Refused)
    if let Some(q) = queue.as_array_mut() { for (i, r) in crate::session::composer::unsent_rows(thread).into_iter().enumerate() { q.insert(i, r) } }
    o.insert("queue".into(), queue); o.insert("queued".into(), queued);
    // Buy it heads the thread's tools: in the window's header, and the first of the phones' overflow menu, which lists them
    let mut defer_tools = defer_parts;
    if !is_chat {
        if let Some(b) = super::ready::header(st, thread, session) {
            if defer_parts {
                let mut tl = state_keys_arc.get("tools").cloned().unwrap_or_else(|| Value::Array(Vec::new()));
                if let Some(arr) = tl.as_array_mut() { arr.insert(0, b); }
                o.insert("tools".into(), tl);
                defer_tools = false;
            } else if let Some(t) = o.get_mut("tools").and_then(Value::as_array_mut) {
                t.insert(0, b);
            }
        }
    }
    if defer_parts {
        record_deferred_thread_parts(DeferredThreadParts {
            keys: Some(DeferredThreadKeys {
                id: keys_id,
                map: state_keys_arc,
                defer_tools,
            }),
            defer_commands: true,
        });
    }
    // the next prompt its agent predicted, the empty box's ghost text (present/suggest.rs); no key without one
    if let Some(s) = super::suggest::shown(st, thread) { o.insert("suggest".into(), json!(s)); }
    for k in ["draft", "skills", "send", "sendAct"] {
        let v = c.as_object_mut().and_then(|m| m.remove(k)).unwrap_or(Value::Null);
        o.insert(k.into(), v);
    }
    // the draft's reference words (`@bot >thread %project #room &model ~machine $skill`), as a sent message's `refs`: the composer draws each as a pill in the word's place; no key for a draft with none
    let refs = try_refs(|| {
        use crate::session::composer::mention;
        let mut refs = if mention::has_ref_word(draft) {
            ref_idx.get_or_insert_with(|| mention::RefIndex::new(st)).refs_in(hub, draft)
        } else { vec![] };
        if mention::has_skill_word(draft) {
            refs.extend(mention::skill_refs(skill_scope.get_or_insert_with(|| mention::skill_scope(st, thread)), draft));
        }
        refs
    }).unwrap_or_default();
    if !refs.is_empty() { o.insert("draftRefs".into(), Value::Array(refs)); }
    Ok((Value::Object(o), deferred_picker_agents, deferred_entries, deferred_viewer_mech))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_agent_error_points_to_the_next_step_only_on_display() {
        for (kind, raw, hint) in [
            ("result", "API Error: getaddrinfo ENOTFOUND api.anthropic.com", "network"),
            ("result", "API Error: Connection error. connect ENETUNREACH", "network"),
            ("result", "API Error: 401 OAuth token has expired.", "Settings"),
            ("result", "Invalid API key · Please run /login", "Settings"),
            ("result", "API Error: 403 Your account is not authorized to use this model.", "model picker"),
            ("result", r#"API Error: 404 {"error":{"type":"not_found_error","message":"model: old-v1"}}"#, "model picker"),
            ("exit", "agent exited with code 1", "Retry"),
            ("exit", "agent exited with code 1: error: unknown option '--input-format'", "version"),
        ] {
            let mut e = Ent { role: "error".into(), akind: kind.into(), id: "e1".into(), msg: false, text: raw.into(), at: 1 };
            let row = plain_act(&e);
            let text = row["text"].as_str().unwrap();
            assert!(text.contains(hint) && text.contains(raw), "{text}");
            e.role = "info".into();
            assert_eq!(plain_act(&e)["text"], raw);
        }
    }

    #[test]
    fn multi_select_redraws_from_the_desktop_lean_state() {
        let mut st = State::new();
        st.lean = true;
        let (detail, spec) = crate::agents::ask::parse_input(&json!({"questions":[{
            "question":"Which items?", "multi_select":true, "options":["A","B","C","D","E","F","G"]
        }]})).unwrap();
        st.apply(&json!({"$":"AskOpened","id":"q1","thread":"t1","kind":"input","tool":"ask_user",
            "detail":detail,"options":spec.encode(),"at":1}));
        let key = crate::agents::ask::sel_key("q1");
        for (value, checked) in [("6", vec![6]), ("0,6", vec![0,6]), ("0", vec![0]), ("", vec![]), ("3", vec![3])] {
            st.apply(&json!({"$":"SettingSet","key":key,"value":value,"at":2}));
            let cards = asks_json(&st, "t1", "").unwrap();
            let buttons = cards[0]["buttons"].as_array().unwrap();
            for (i, button) in buttons[..7].iter().enumerate() {
                assert_eq!(button["value"], format!("q1|toggle:{i}"));
                assert_eq!(button["selected"], checked.contains(&i), "selection {value}, option {i}");
            }
            assert_eq!(buttons[7]["primary"], !checked.is_empty());
        }
        st.apply(&json!({"$":"AskClosed","id":"q1","answer":"","at":3}));
        assert!(!st.settings.contains_key(&key), "closing a card drops the selection even on cancellation");
        st.apply(&json!({"$":"SettingSet","key":key,"value":"","at":3}));
        assert!(!st.settings.contains_key(&key));
        assert!(asks_json(&st, "t1", "").unwrap().is_empty());
    }

    /// The recorded helper replies predate s04 (a reply inside a turn keeps its time for hover) and s03 (the running call marked): put those back as the helper drew them.
    fn as_helper(v: &Value) -> Value {
        let mut v = v.clone();
        if let Some(viewer) = v.get_mut("viewer").and_then(Value::as_object_mut) { assert_eq!(viewer.remove("mode").unwrap()["want"], "viewer"); assert!(viewer.get("tiled").is_none()); viewer.remove("runtime"); viewer.remove("rail"); viewer.remove("has"); viewer.remove("layout"); viewer.remove("tiles"); viewer.remove("showToken"); viewer.remove("kicadEngine"); assert_eq!(viewer.remove("kicadHubPid"), Some(json!(std::process::id()))); }
        let fix = |e: &mut Value| { if let Some(h) = e.as_object_mut().and_then(|o| o.remove("hover")) { e["stamp"] = h } if let Some(o) = e.as_object_mut() { o.remove("now"); o.remove("activity"); } };
        match &mut v { Value::Array(a) => a.iter_mut().for_each(fix), Value::Object(o) => {
            if let Some(Value::Array(a)) = o.get_mut("entries") { a.iter_mut().for_each(fix) }
            if let Some(Value::Array(asks)) = o.get_mut("asks") {
                for a in asks { if let Some(ao) = a.as_object_mut() { ao.remove("revise"); ao.remove("revisePre"); ao.remove("raw"); } }
            }
            if let Some(ord) = o.get_mut("order").and_then(Value::as_object_mut) {
                ord.remove("cancellable");
                ord.remove("dismissable");
            }
        }, _ => {} }
        super::super::reflabel::as_recorded(&mut v);
        v
    }
    fn fixture() -> Value { serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-pair.json")).unwrap()).unwrap() }
    #[test] fn a_plain_threads_whole_shown_thread_is_the_helpers() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let mut st = State::new();
        for l in std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap().lines() { st.apply_line(l); }
        let got = thread_object(&st, "h", th, &p["params"], "").expect("a plain idle thread is drawn here");
        let want = &p["out"]["shown"]["thread"];
        let got = as_helper(&got);
        for (k, w) in want.as_object().unwrap() { if k == "picker" { assert_eq!(&super::super::keys::as_helper(&got[k]), w); continue } assert_eq!(got.get(k), Some(w), "key {k}"); }
        // the Allowance chip's text (keys.rs `allowance`), the one chip (`combo`), the picker's other agents (`pickerAgents`) and the header's project (`project`) are Backplane's own: the recorded helper reply has no such keys
        assert_eq!(got.as_object().unwrap().keys().filter(|k| !matches!(k.as_str(), "allowance" | "combo" | "pickerAgents" | "secretBox" | "commands" | "project" | "subView" | "planOnce" | "planMode" | "review" | "budget" | "quota" | "mechView")).count(), want.as_object().unwrap().len());
    }
    // Diff opened on thread A leaves the session's panel on; a view of thread B (the + makes it and goes there) is accepted, not refused as an unported page
    #[test] fn a_view_of_another_thread_after_diff_on_one_is_accepted() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let mut st = State::new();
        for l in std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap().lines() { st.apply_line(l); }
        let mut params = p["params"].clone();
        params["session"]["sel"] = json!(th); params["session"]["panel"] = json!(true);
        params["session"]["info"] = json!({"view.kind:tA": "diff", "panel:tA": "1", "diff:tA": "diff --git a/x b/x\n"});
        let got = thread_object(&st, "h", th, &params, "").expect("thread B is drawn while A's Diff left the panel on");
        assert!(got["diff"].is_null(), "B has no Diff of its own on show");
    }
    fn m(id: &str, role: &str, text: &str, at: u64) -> Ent { Ent { id: id.into(), msg: true, role: role.into(), akind: String::new(), text: text.into(), at } }
    fn tl(id: &str, k: &str, x: &str, at: u64) -> Ent { Ent { id: id.into(), msg: false, role: "tool".into(), akind: k.into(), text: x.into(), at } }
    fn stamps(es: &[Ent], running: bool, waiting: bool) -> Vec<(String, String, String)> {
        entries_w(es, running, waiting, "", &|_| true, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap().iter().filter(|e| e["kind"] == "assistant" || e["kind"] == "user")
            .map(|e| (e["id"].as_str().unwrap().to_string(), e["stamp"].as_str().unwrap().to_string(), e["hover"].as_str().unwrap_or("").to_string())).collect()
    }
    // Nov 11: every text a turn writes shows, whole and in order, with its tool calls between them (Bub's 11:56 reply looked cut: its status
    // had been written only in the model's thinking, never as text; this keeps the rows that do exist from ever being dropped or merged)
    #[test] fn every_text_of_a_turn_shows_in_order_between_its_tool_calls() {
        let long = "Status:\n\n1. **Boat**: on today's build\n2. **Codex**: skipped\n\n".repeat(30);
        let es = [m("u", "user", "what's status", 1699999000), m("msg_A:0:aa", "assistant", &long, 1699999005), tl("t1", "mcp__backplane__thread_read", "thread_read", 1699999006),
            tl("t2", "mcp__backplane__thread_launch", "thread_launch", 1699999007), m("msg_B:0:bb", "assistant", "I've also started a thread.", 1699999010),
            tl("t3", "Bash", "ls", 1699999011), m("msg_C:0:cc", "assistant", "Done.", 1699999012)];
        for open in [true, false] {
            let out = entries_w(&es, false, false, "", &|_| open, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap();
            let seq: Vec<(String, String)> = out.iter().map(|e| (e["kind"].as_str().unwrap_or("").to_string(), e["id"].as_str().unwrap_or("").to_string())).collect();
            let texts: Vec<(&str, &str)> = out.iter().filter(|e| e["kind"] == "assistant").map(|e| (e["id"].as_str().unwrap(), e["text"].as_str().unwrap())).collect();
            assert_eq!(texts, [("msg_A:0:aa", long.as_str()), ("msg_B:0:bb", "I've also started a thread."), ("msg_C:0:cc", "Done.")], "every text whole, in order (folds open: {open})");
            let at = |id: &str| seq.iter().position(|(_, i)| i == id).unwrap();
            let tools_between = |a: usize, b: usize| seq[a + 1..b].iter().any(|(k, _)| k != "assistant" && k != "user");
            assert!(tools_between(at("msg_A:0:aa"), at("msg_B:0:bb")) && tools_between(at("msg_B:0:bb"), at("msg_C:0:cc")), "the tool rows sit between the texts: {seq:?}");
            assert!(at("u") < at("msg_A:0:aa"));
        }
    }
    // the turn ended but its subagents still work: the last reply waits, it is not Finished
    #[test] fn a_turn_whose_work_still_runs_says_waiting_not_finished() {
        let es = [m("u", "user", "go", 1699999000), m("a1", "assistant", "started two subagents", 1699999030)];
        assert_eq!(stamps(&es, false, true)[1].1, "Waiting since 21:57 · 30s");
        assert_eq!(stamps(&es, false, false)[1].1, "Finished 21:57 · 30s");
    }
    #[test] fn paging_a_live_run_keeps_its_children_open_across_the_block_boundary() {
        let es = [tl("a", "Bash", "pwd", 1), Ent { role: THINK.into(), ..tl("b", THINK, "Checking", 2) }, tl("c", "Read", "log", 3)];
        let rows = entries_w_with_blocks(&es, Some("b"), true, false, "", &|id| id == "a", 0, None, &|_| 0, 0, &|_, _| vec![]).unwrap();
        assert_eq!(rows[0]["activity"]["calls"], 1);
        assert_eq!(rows[2]["activity"]["thinking"], true);
        assert_eq!(rows[2]["activity"]["calls"], 1);
        assert_eq!(rows[2]["open"], true);
        assert_eq!(rows[3]["open"], false);
        assert_eq!(rows[4]["now"], true);
    }
    #[test]
    fn mention_failure_keeps_the_draft_and_history_and_retries_on_the_next_view() {
        use crate::session::composer::mention::FAIL_REF_LOOKUP;
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p","title":"Rocket","root":"","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-refs","project":"p","title":"Board","at":2}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-refs","state":"running","at":4}));
        let p = json!({"page":{"thread":"t-refs","rows":[["1","1","u","t-refs","","msg","user","","See %rocket","3"]],"pageSize":1},"now":4000});
        let draft = "Continue %rocket";
        FAIL_REF_LOOKUP.set(true);
        let result = thread_object_checked(&st, "h", "t-refs", &p, draft);
        FAIL_REF_LOOKUP.set(false);
        let plain = result.unwrap();
        assert_eq!(plain["draft"], draft);
        assert!(plain.get("draftRefs").is_none());
        assert_eq!(plain["entries"][0]["text"], "See %rocket");
        assert!(plain["entries"][0].get("refs").is_none());
        assert_eq!(plain["entries"][1]["id"], "@working:t-refs");
        let restored = thread_object_checked(&st, "h", "t-refs", &p, draft).unwrap();
        assert_eq!(restored["draftRefs"][0]["word"], "%rocket");
        assert_eq!(restored["entries"][0]["refs"][0]["word"], "%rocket");
    }

    #[test] fn partial_text_never_displaces_working_or_creates_a_reply() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let mut st = State::new();
        for l in std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap().lines() { st.apply_line(l); }
        st.apply_line(&format!(r#"{{"$":"TurnChanged","thread":"{th}","state":"running","at":9}}"#));
        let mut params = p["params"].clone(); params["liveText"] = json!("The **pour** goes");
        let es = thread_object(&st, "h", th, &params, "").unwrap()["entries"].as_array().unwrap().clone();
        assert_eq!(es.last().unwrap()["id"], format!("@working:{th}"));
        assert_eq!(Value::Array(es), thread_object(&st, "h", th, &p["params"], "").unwrap()["entries"]);
        params["incoming"] = json!([{"id":"queued","text":"follow up","at":10}]);
        let uncached = thread_object(&st, "h", th, &params, "").unwrap();
        assert!(!uncached.to_string().contains("The **pour**"));
        assert_eq!(uncached["entries"].as_array().unwrap().last().unwrap()["id"], format!("@working:{th}"));
    }
    /// The finished paragraphs of the reply being written (paras.rs): one row above Working, its blocks the start of the message's, on every path.
    #[test] fn finished_paragraphs_stand_above_working_as_their_message_will_draw() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let mut st = State::new();
        for l in std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap().lines() { st.apply_line(l); }
        st.apply_line(&format!(r#"{{"$":"TurnChanged","thread":"{th}","state":"running","at":9}}"#));
        let entries = |params: &Value| thread_object(&st, "h", th, params, "").unwrap()["entries"].as_array().unwrap().clone();
        let bare = entries(&p["params"]);
        let mut params = p["params"].clone(); params["liveParas"] = json!([{"id":"@paras:t:1","text":"The **pour** goes\n\n- a\n- b"}]);
        for round in ["cold", "cached"] {
            if round == "cold" { clear_timeline_cache_for_test(); }
            let es = entries(&params); let n = bare.len();
            assert_eq!(es.len(), n + 1, "{round}"); assert_eq!((&es[..n - 1], &es[n]), (&bare[..n - 1], &bare[n - 1]), "{round}: every other row, Working last, as without");
            assert_eq!((&es[n - 1]["id"], &es[n - 1]["partial"], &es[n - 1]["stamp"]), (&json!("@paras:t:1"), &json!(true), &json!("")));
            let whole = md_fresh("The **pour** goes\n\n- a\n- b\n\nAnd the rest");
            assert_eq!(es[n - 1]["blocks"].as_array().unwrap()[..], whole[..2]);
        }
        // a message on its way in comes after what was written before it
        params["incoming"] = json!([{"id":"queued","text":"follow up","at":10}]);
        let ids: Vec<String> = entries(&params).iter().map(|e| e["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(ids[ids.len() - 3..], ["@paras:t:1".to_string(), "queued".into(), format!("@working:{th}")]);
    }
    /// The agent compacts its conversation: the Working row says so on every path, every other row stays, and the word leaves with the compaction.
    #[test] fn a_compaction_is_named_in_the_working_row_alone() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let mut st = State::new();
        for l in std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap().lines() { st.apply_line(l); }
        let entries = |st: &State, params: &Value| thread_object(st, "h", th, params, "").unwrap()["entries"].as_array().unwrap().clone();
        let mut params = p["params"].clone(); params["compacting"] = json!(true);
        assert_eq!(entries(&st, &params), entries(&st, &p["params"]), "no turn runs: no row to say it");
        st.apply_line(&format!(r#"{{"$":"TurnChanged","thread":"{th}","state":"running","at":9}}"#));
        for incoming in [json!([]), json!([{"id":"queued","text":"follow up","at":10}])] { // the kept timeline, and the one made anew
            let mut usual = p["params"].clone(); usual["incoming"] = incoming.clone(); params["incoming"] = incoming;
            clear_timeline_cache_for_test();
            for _ in 0..2 {
                let (was, now) = (entries(&st, &usual), entries(&st, &params)); let n = was.len() - 1;
                assert_eq!((was.len(), &was[..n]), (now.len(), &now[..n]));
                assert_eq!((&was[n]["text"], &now[n]["text"], &was[n]["id"]), (&json!("Working"), &json!("Compacting"), &now[n]["id"]));
                assert!(now[n]["blocks"].to_string().contains("Compacting"));
            }
        }
    }
    /// In a bot's chat the reply to the hub's own input is hidden once posted: its paragraphs never show.
    #[test] fn a_bots_reply_to_the_hub_shows_no_paragraphs() {
        let row = |ord: u64, id: &str, role: &str, text: &str| json!([ord, ord, id, "t", "", "msg", role, "", text, ord]);
        let of = |rows: Vec<Value>| { let es = page_ents(&rows, "t").unwrap(); backend_replies_for_page(&[], "t", &es, false).1 };
        assert!(!of(vec![row(1, "u1", "user", "hello")]));
        assert!(of(vec![row(2, "s1", "user", "[Backplane] Launched thread x (y) completed"), row(1, "u1", "user", "hello")]) || of(vec![row(3, "s1", "user", "[Backplane] Launched thread x (y) completed"), row(2, "a1", "assistant", "hi"), row(1, "u1", "user", "hello")]));
    }
    #[test] fn relative_file_links_are_stripped_in_bots_and_chats_and_checked_in_projects() {
        let dir = crate::plat::tmp::canonical("thread-rel-links");
        let proj = dir.join("proj Δ");
        let bot_dir = dir.join("bots/b1");
        std::fs::create_dir_all(proj.join("docs")).unwrap();
        std::fs::create_dir_all(bot_dir.join("mech")).unwrap();
        std::fs::write(proj.join("docs/EXISTS.md"), "ok").unwrap();
        // Even if the bot's own directory happens to have a file at the relative path, it must NOT be linkified.
        std::fs::write(bot_dir.join("mech/case_top.stl"), "solid").unwrap();

        let mut st = State::new();
        for l in [
            json!({"$":"ProjectCreated","id":"p1","title":"Proj","root":proj.to_string_lossy(),"at":1}),
            json!({"$":"ThreadCreated","id":"tp","project":"p1","title":"ProjTh","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
            json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bot","env":"local","branch":"","worktree":bot_dir.to_string_lossy(),"provider":"claude","model":"","at":3}),
            json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb","look":0,"persona":"","at":4}),
            json!({"$":"ThreadCreated","id":"tc","project":"chats","title":"Chat","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":5}),
        ] {
            assert!(st.apply(&l));
        }

        // Backticks auto-link simple slash paths. Use an explicit file link for the temp path,
        // which can contain a drive letter, backslashes, spaces or non-ASCII characters.
        let abs_ok = format!("{}/docs/EXISTS.md", proj.to_string_lossy());
        let absolute = format!("`/proj/docs/EXISTS.md` and [Guide](file://{})", abs_ok.replace(' ', "%20"));
        let bot_text = format!(
            "Check `mech/case_top.stl` and `docs/PLACEMENT_GUIDE.md` or mech/case_base.stl, plus {absolute}."
        );
        let mk_page = |th: &str, text: &str| json!({
            "page": {"thread": th, "rows": [[1, 0, "m1", th, "", "msg", "assistant", "", text, 10]]},
            "session": {"sel": th},
            "now": 5000,
        });

        fn file_hrefs(nodes: &Value) -> Vec<&str> {
            let mut out = vec![];
            for n in nodes.as_array().unwrap() {
                if let Some(href) = n.get("href") {
                    assert_eq!(n["tag"], "a", "{n}");
                    assert_eq!(n["file"], true, "{n}");
                    out.push(href.as_str().unwrap());
                }
                if let Some(kids) = n.get("kids") { out.extend(file_hrefs(kids)); }
            }
            out
        }
        for th in ["tb", "tc"] {
            let obj = thread_object(&st, "h", th, &mk_page(th, &bot_text), "").unwrap();
            let blocks = &obj["entries"][0]["blocks"];
            assert_eq!(file_hrefs(blocks), ["/proj/docs/EXISTS.md", abs_ok.as_str()], "{th}: {blocks}");
            assert!(blocks[0]["kids"].as_array().unwrap().contains(&json!({
                "tag":"code", "kids":[{"text":"mech/case_top.stl"}], "copy":"path"
            })), "{th}: {blocks}");
        }

        let proj_text = format!("See `docs/EXISTS.md` and `docs/MISSING.md` and {absolute}.");
        let proj_obj = thread_object(&st, "h", "tp", &mk_page("tp", &proj_text), "").unwrap();
        let proj_blocks = &proj_obj["entries"][0]["blocks"];
        assert_eq!(file_hrefs(proj_blocks), ["docs/EXISTS.md", "/proj/docs/EXISTS.md", abs_ok.as_str()], "{proj_blocks}");

        // Exercise an escaped drive path even when the test host is Unix.
        let win = mk_page("tc", r"[Guide](file://C:\work\docs\%CE%94%20guide.md)");
        let chat = thread_object(&st, "h", "tc", &win, "").unwrap();
        assert_eq!(file_hrefs(&chat["entries"][0]["blocks"]), [r"C:\work\docs\Δ guide.md"]);
    }

    #[test] fn duplicate_message_ids_are_disambiguated_so_stamps_and_entries_stay_distinct() {
        let rows = vec![
            json!([105, 5, "item_0-1", "t1", "", "msg", "assistant", "", "Third reply", 105]),
            json!([104, 4, "u2", "t1", "", "msg", "user", "", "Second ask", 104]),
            json!([103, 3, "item_2-3", "t1", "", "msg", "assistant", "", "Second reply", 103]),
            json!([102, 2, "item_0-1", "t1", "", "msg", "assistant", "", "First mid-turn reply", 102]),
            json!([101, 1, "u1", "t1", "", "msg", "user", "", "First ask", 101]),
        ];
        let es = ents(&rows, "t1").unwrap();
        let ids: Vec<&str> = es.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["u1", "item_0-1@102", "item_2-3", "u2", "item_0-1@105"]);
        let out = entries_w(&es, false, false, "", &|_| false, 120_000, Some(&Rule::utc()), &|_| 0, 0).unwrap();
        let out_ids: Vec<&str> = out.iter().filter_map(|e| e["id"].as_str()).collect();
        let uniq: std::collections::HashSet<&str> = out_ids.iter().copied().collect();
        assert_eq!(out_ids.len(), uniq.len(), "every emitted entry id must be unique: {out_ids:?}");
        // Mid-turn reply (item_0-1@102) must NOT get a Finished stamp from the later turn's item_0-1@105
        assert_eq!(out[1]["stamp"], "", "mid-turn reply should have empty stamp: {}", out[1]);
        assert!(out[2]["stamp"].as_str().unwrap_or("").starts_with("Finished "), "turn 1 final reply: {}", out[2]);
        assert!(out[4]["stamp"].as_str().unwrap_or("").starts_with("Finished "), "turn 2 final reply: {}", out[4]);
    }

    #[test] fn bot_reply_before_push_card_survives_when_user_message_falls_in_page_lookahead() {
        // Reproduces the bug where a bot thread's page has backendBefore=true (prior restart turn)
        // and the person's prompt sits in the 17-row lookahead (rows[32..]), followed by 16 tool calls,
        // the normal assistant reply, a LANDED push card (tell:), and a newer turn in rows[0..32].
        // Previously ents() took only rows[..32] before running backend_replies(), skipping the person's
        // prompt in rows[32..] and hiding the normal assistant reply while leaving the fold and LANDED card.
        let mut st = State::default();
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Proj","root":"/home/user/proj","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Coord","env":"local","branch":"","worktree":"","provider":"codex","model":"","at":1})));
        assert!(st.apply(&json!({"$":"BotSet","id":"b1","name":"Coord","thread":"t1","look":0,"persona":"","at":1})));
        assert!(st.bot_threads_has("t1"));

        // Build 34 rows (newest first): rows[0..32] are the visible page slice, rows[32..34] are lookahead.
        let push_akind = format!("push{}", json!({
            "v": 2,
            "urgent": false,
            "summary": "Landed PR #42 on main.",
            "items": [{
                "kind": "landed",
                "badge": "LANDED",
                "tone": "ok",
                "text": "Landed **PR #42** on `main`.",
                "at": 2000,
                "source": "Proj",
                "ref": "pr:org/repo#42",
                "refLabel": "PR #42",
                "thread": "t-work"
            }]
        }));
        let mut rows: Vec<Value> = Vec::new();
        // Newest turn (14 rows: rows[0..14]) pushing the older user prompt into rows[32..].
        rows.push(json!(["134", "34", "c-new", "t1", "", "msg", "assistant", "", "Yes, it is running.", "2200"]));
        for k in (1..=11).rev() {
            rows.push(json!([(122 + k).to_string(), (22 + k).to_string(), format!("act-new-{k}"), "t1", "", "act", "tool", "shell", "echo ok", (2100 + k).to_string()]));
        }
        rows.push(json!(["122", "22", "u-new", "t1", "", "msg", "user", "", "can i try the demo", "2100"]));
        rows.push(json!(["121", "21", "m-restart-2", "t1", "", "msg", "system", "", "You were restarted.", "2099"]));
        // LANDED push card (row 14) and normal assistant reply (row 15) after 16 tool calls (rows 16..32).
        rows.push(json!(["120", "20", "tell:2000-1", "t1", "", "msg", "assistant", push_akind, "Landed **PR #42** on `main`.", "2000"]));
        rows.push(json!(["119", "19", "c-reply", "t1", "", "msg", "assistant", "", "Summary of the 13 finished runs.", "1900"]));
        for k in (1..=16).rev() {
            rows.push(json!([(102 + k).to_string(), (2 + k).to_string(), format!("act-old-{k}"), "t1", "", "act", "tool", "shell", "git log", (1800 + k).to_string()]));
        }
        assert_eq!(rows.len(), 32, "rows[0..32] is the visible page slice");
        // Lookahead rows (rows[32..]): person's prompt sits at index 32, plus a foreign sent row that must be ignored.
        rows.push(json!(["102", "2", "sent-other", "t-other", "t1", "msg", "user", "", "[Backplane] note to other thread", "1800"]));
        rows.push(json!(["101", "1", "u-old", "t1", "", "msg", "user", "", "what happened in the last few days", "1799"]));

        let page = json!({
            "page": {"thread": "t1", "rows": rows, "backendBefore": true},
            "session": {"sel": "t1"},
            "now": 2_300_000
        });
        let obj = thread_object(&st, "h", "t1", &page, "").unwrap();
        let entries = obj["entries"].as_array().unwrap();
        let ids: Vec<&str> = entries.iter().filter_map(|e| e["id"].as_str()).collect();
        let fold_pos = ids.iter().position(|id| *id == "fold:act-old-1").expect("16-tool fold present");
        let reply_pos = ids.iter().position(|id| *id == "c-reply").expect("normal assistant reply must NOT be hidden");
        let push_pos = ids.iter().position(|id| *id == "tell:2000-1").expect("LANDED push card present");
        assert!(fold_pos < reply_pos && reply_pos < push_pos, "expected fold < c-reply < tell card, got {ids:?}");

        // Counter-check: when the lookahead has a prior turn's assistant reply followed by a backend restart
        // message (no person prompt after it), the backend turn's reply in rows[0..32] is still hidden while
        // the tell: card remains visible.
        let mut backend_rows = page["page"]["rows"].as_array().unwrap().clone();
        backend_rows[33] = json!(["101", "1", "m-restart-1", "t1", "", "msg", "system", "", "You were restarted.", "1799"]);
        backend_rows.push(json!(["100", "0", "c-prev", "t1", "", "msg", "assistant", "", "Earlier reply.", "1700"]));
        let backend_page = json!({
            "page": {"thread": "t1", "rows": backend_rows, "backendBefore": false},
            "session": {"sel": "t1"},
            "now": 2_300_000
        });
        let obj2 = thread_object(&st, "h", "t1", &backend_page, "").unwrap();
        let ids2: Vec<&str> = obj2["entries"].as_array().unwrap().iter().filter_map(|e| e["id"].as_str()).collect();
        assert!(!ids2.contains(&"c-reply"), "genuine backend reply must still be hidden: {ids2:?}");
        assert!(ids2.contains(&"tell:2000-1"), "tell: push card must remain visible: {ids2:?}");
    }

    #[test]
    fn timeline_cache_thread_isolation_ref_ttl_and_overflow_hardening() {
        use super::{
            clear_timeline_cache_for_test, clock, timeline_cache,
            thread_object_checked_with_session_and_info_defer, Blocks,
        };
        use crate::state::State;
        use serde_json::json;

        clear_timeline_cache_for_test();
        // 1. Overflow hardening: huge length in Blocks::put and extreme timestamp in clock() must never panic.
        let mut b = Blocks::default();
        b.put(Blocks::key("a"), usize::MAX, &[]);
        b.put(Blocks::key("b"), usize::MAX, &[]);
        assert!(b.len() <= 2);
        let _ = clock(u64::MAX, 0, &Rule::utc());

        // 2. State-only `@bot` / `>thread` refs must NOT set `has_timed_io` (no 30s TTL eviction);
        //    and parallel-thread `clear_timeline_cache_for_test` must NOT evict this test thread's cache.
        let mut st = State::new();
        st.lean = true;
        let base_at: u64 = 1_780_000_000;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"App","root":"/home/user/app","at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-iso","project":"p1","title":"Main","provider":"claude","model":"opus","at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-ref","project":"p1","title":"AlphaTask","provider":"claude","model":"opus","at":base_at})));
        assert!(st.apply(&json!({"$":"BotSet","id":"b1","name":"Alex","thread":"t-ref","look":1,"color":"blue","about":"helper","at":base_at})));
        let rows = vec![
            json!(["1", "1", "u-1", "t-iso", "", "msg", "user", "", "Check @Alex and >alphatask", (base_at + 1).to_string()]),
        ];
        let params = json!({
            "now": (base_at + 60) * 1000,
            "page": {"thread": "t-iso", "rows": rows},
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});

        let (_, _, de1, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-iso", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        let id1 = de1.unwrap().base_id;
        {
            let guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard.iter().rev().find(|e| e.key.thread == "t-iso").expect("entry cached");
            assert!(!entry.watched_refs.is_empty(), "state refs must populate watched_refs");
            assert!(!entry.has_machine_refs && !entry.has_model_refs, "plain @bot/>thread refs must not track external pointers");
        }
        // Another test thread clearing its cache must not affect this test thread.
        std::thread::spawn(|| {
            clear_timeline_cache_for_test();
        }).join().unwrap();
        let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-iso", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        assert_eq!(de2.unwrap().base_id, id1, "other test thread clearing cache must not evict ours");

        // 3. External/disk refs (`$skill` or `~machine`) track `has_machine_refs` and `watched_skills_ver`
        //    instead of blind 30s TIMELINE_IO_TTL invalidation.
        clear_timeline_cache_for_test();
        let rows_ext = vec![
            json!(["1", "1", "u-2", "t-iso", "", "msg", "user", "", "Run on ~laptop with $kicad-pcb", (base_at + 2).to_string()]),
        ];
        let params_ext = json!({
            "now": (base_at + 60) * 1000,
            "page": {"thread": "t-iso", "rows": rows_ext},
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let _ = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-iso", &params_ext, &session, &hub_info, "", false, true,
        ).unwrap();
        let (has_mach, has_skills) = timeline_cache().lock().unwrap_or_else(|e| e.into_inner())
            .iter().rev().find(|e| e.key.thread == "t-iso")
            .map(|e| (e.has_machine_refs, e.watched_skills_ver.is_some()))
            .expect("ext entry cached");
        assert!(has_mach, "~machine refs must track machines_ptr");
        assert!(has_skills, "$skill refs must track watched_skills_ver");
    }

    #[test]
    fn timeline_prefix_reuse_matches_a_full_build() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-pfx","project":"p1","title":"Prefix","at":1}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-pfx","state":"running","at":2000}));

        // Build 32 rows (15 completed user/assistant turns + current streaming turn at tail), newest first.
        let mut base_rows: Vec<Value> = Vec::with_capacity(32);
        let rich_md = "Implemented the cache optimization in `native/host/src/present/thread.rs`.\n\n\
            - Avoided synchronous `fs::metadata` syscalls on `/usr/bin` and `/var/log`\n\
            - Reused immutable prefix `Packed` arrays across streaming tail updates\n\n\
            ```rust\nfn fast(x: usize) -> usize { x.saturating_mul(2) }\n```\n\
            Verified parity against uncached full builds.\n".repeat(4);
        // Newest turn (tail): user u15 + streaming assistant a15
        base_rows.push(json!(["32", "32", "a15", "t-pfx", "", "msg", "assistant", "", "Streaming chunk 0...", "1990"]));
        base_rows.push(json!(["31", "31", "u15", "t-pfx", "", "msg", "user", "", "Please stream the analysis", "1980"]));
        for k in (0..15).rev() {
            let seq_a = (k * 2 + 2).to_string();
            let seq_u = (k * 2 + 1).to_string();
            base_rows.push(json!([seq_a, seq_a, format!("a{k}"), "t-pfx", "", "msg", "assistant", "", format!("Turn {k}:\n{rich_md}"), (1000 + k * 20 + 10).to_string()]));
            base_rows.push(json!([seq_u, seq_u, format!("u{k}"), "t-pfx", "", "msg", "user", "", format!("Question {k} about performance"), (1000 + k * 20).to_string()]));
        }
        let session = json!({"info":{}});
        let hub_info = json!({});

        // Cold build populates TimelineCache with prefix split at u15.
        let p0 = json!({"page":{"thread":"t-pfx","rows":base_rows,"pageSize":32},"now":2000_000u64});
        let (_, _, de0, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-pfx", &p0, &session, &hub_info, "", false, true).unwrap();
        let de0 = de0.unwrap();

        // Streaming tail update: mutate a15 text -> prefix_fp matches -> base_id stays IDENTICAL!
        let mut rows_stream = base_rows.clone();
        rows_stream[0] = json!(["32", "32", "a15", "t-pfx", "", "msg", "assistant", "", "Streaming chunk 0... chunk 1... done!", "1991"]);
        let p1 = json!({"page":{"thread":"t-pfx","rows":rows_stream,"pageSize":32},"now":2001_000u64});
        let (_, _, de1, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-pfx", &p1, &session, &hub_info, "", false, true).unwrap();
        let de1 = de1.unwrap();
        assert_eq!(de0.base_id, de1.base_id, "streaming tail update must reuse identical prefix base_id");

        // Strict parity: prefix-reused materialized entries must match uncached full build bit-for-bit.
        let reused_mat = de1.materialize();
        clear_timeline_cache_for_test();
        let (_, _, full_de, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-pfx", &p1, &session, &hub_info, "", false, true).unwrap();
        assert_eq!(reused_mat, full_de.unwrap().materialize(), "prefix-reused timeline must match uncached build byte-for-byte");
    }

    #[test]
    fn timeline_prefix_reuse_across_running_waiting_end_transitions() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-trans","project":"p1","title":"Trans","at":1}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-trans","state":"running","at":2000}));

        let mut base_rows: Vec<Value> = Vec::with_capacity(32);
        let rich_md = "Detailed analysis in `native/host/src/present/thread.rs`.\n\n\
            - Verified prefix reuse across turn state flips\n\
            - Checked `running`, `waiting`, `end`, and `unread` transitions\n\n\
            ```rust\nfn reuse(x: u64) -> u64 { x + 1 }\n```\n".repeat(4);
        base_rows.push(json!(["32", "32", "a15", "t-trans", "", "msg", "assistant", "", "Final reply text", "1995"]));
        base_rows.push(json!(["31", "31", "u15", "t-trans", "", "msg", "user", "", "Run the check", "1980"]));
        for k in (0..15).rev() {
            let seq_a = (k * 2 + 2).to_string();
            let seq_u = (k * 2 + 1).to_string();
            base_rows.push(json!([seq_a, seq_a, format!("a{k}"), "t-trans", "", "msg", "assistant", "", format!("Turn {k}:\n{rich_md}"), (1000 + k * 20 + 10).to_string()]));
            base_rows.push(json!([seq_u, seq_u, format!("u{k}"), "t-trans", "", "msg", "user", "", format!("Question {k}"), (1000 + k * 20).to_string()]));
        }
        let session = json!({"info":{}});
        let hub_info = json!({});
        let p = json!({"page":{"thread":"t-trans","rows":base_rows,"pageSize":32},"now":2000_000u64});

        // 1. Running turn populates TimelineCache with prefix split at u15.
        let (_, _, de_run, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-trans", &p, &session, &hub_info, "", false, true).unwrap();
        let de_run = de_run.unwrap();
        let run_base_id = de_run.base_id;

        // 2. Turn completes (running: true -> false): MUST reuse identical prefix base_id AND match cold build bit-for-bit!
        st.apply(&json!({"$":"TurnChanged","thread":"t-trans","state":"completed","at":2001}));
        let (_, _, de_done, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-trans", &p, &session, &hub_info, "", false, true).unwrap();
        let de_done = de_done.unwrap();
        assert_eq!(de_done.base_id, run_base_id, "running->completed transition must reuse prefix base_id");
        let done_mat = de_done.materialize();

        // 3. Waiting on background work (waiting: false -> true): MUST reuse identical prefix base_id!
        st.apply(&json!({"$":"SettingSet","key":"bg.t-trans","value":"b1\trunning","at":2002}));
        let (_, _, de_wait, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-trans", &p, &session, &hub_info, "", false, true).unwrap();
        let de_wait = de_wait.unwrap();
        assert_eq!(de_wait.base_id, run_base_id, "waiting=true transition must reuse prefix base_id");
        let wait_mat = de_wait.materialize();

        // 4. Turn failed (end: 0 -> 3): MUST reuse identical prefix base_id!
        st.apply(&json!({"$":"SettingSet","key":"bg.t-trans","value":"","at":2003}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-trans","state":"failed","at":2003}));
        let (_, _, de_fail, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-trans", &p, &session, &hub_info, "", false, true).unwrap();
        let de_fail = de_fail.unwrap();
        assert_eq!(de_fail.base_id, run_base_id, "failed (end=3) transition must reuse prefix base_id");
        let fail_mat = de_fail.materialize();

        // Verify bit-for-bit parity against cold uncached builds for completed, waiting, and failed states.
        clear_timeline_cache_for_test();
        let (_, _, cold_fail, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-trans", &p, &session, &hub_info, "", false, true).unwrap();
        assert_eq!(fail_mat, cold_fail.unwrap().materialize(), "failed state must match cold build bit-for-bit");

        st.apply(&json!({"$":"TurnChanged","thread":"t-trans","state":"completed","at":2004}));
        clear_timeline_cache_for_test();
        let (_, _, cold_done, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-trans", &p, &session, &hub_info, "", false, true).unwrap();
        assert_eq!(done_mat, cold_done.unwrap().materialize(), "completed state must match cold build bit-for-bit");

        st.apply(&json!({"$":"SettingSet","key":"bg.t-trans","value":"b1\trunning","at":2005}));
        clear_timeline_cache_for_test();
        let (_, _, cold_wait, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-trans", &p, &session, &hub_info, "", false, true).unwrap();
        assert_eq!(wait_mat, cold_wait.unwrap().materialize(), "waiting state must match cold build bit-for-bit");

        // 5. Unread user message inside prefix es[..u] while running safely disables prefix split.
        st.apply(&json!({"$":"SettingSet","key":"bg.t-trans","value":"","at":2006}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-trans","state":"running","at":2006}));
        st.apply(&json!({"$":"SettingSet","key":"wait.t-trans","value":"u14","at":2006}));
        let es_check = page_ents(&base_rows, "t-trans").unwrap();
        assert!(find_prefix_split(&es_check, true, false, "u14").is_none(), "unread message in prefix must disable split");
        assert!(find_prefix_split(&es_check, true, false, "u15").is_some(), "unread message at tail u15 still splits cleanly");
    }

    #[test]
    fn shell_tool_call_summary_and_running_header_show_command() {
        let es = vec![
            tl("a1", "shell", "git status", 100),
            tl("a2", "shell", "\n  cargo test --offline\n  echo done", 101),
        ];
        assert_eq!(label(&es, true), "2 tool calls · running: cargo test --offline");
        let open_rows = entries(&es, true, &|_| true, 200_000, None, &|_| 0, 0).unwrap();
        assert_eq!(open_rows[1]["label"], "shell");
        assert_eq!(open_rows[1]["text"], "git status");
        assert_eq!(open_rows[2]["label"], "shell");
        assert_eq!(open_rows[2]["now"], true);
        assert!(open_rows[2]["text"].as_str().unwrap().contains("cargo test --offline"));
    }

    #[test]
    fn live_paras_cache_parity_and_prefix_split_over_30_replies() {
        clear_timeline_cache_for_test();
        release_hot_processed_blocks();
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/no-such-proj","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-long","project":"p1","title":"Long","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-long","state":"running","at":5000}));

        // Build 40 user+assistant turns (> 30 assistant replies!) without images
        let mut rows_no_img = Vec::new();
        for k in (0..40usize).rev() {
            let seq_a = (k * 2 + 2).to_string();
            let seq_u = (k * 2 + 1).to_string();
            rows_no_img.push(json!([seq_a, seq_a, format!("a{k}"), "t-long", "", "msg", "assistant", "", format!("Reply {k} referencing #42 with `code_{k}`"), (1000 + k * 20 + 10).to_string()]));
            rows_no_img.push(json!([seq_u, seq_u, format!("u{k}"), "t-long", "", "msg", "user", "", format!("Prompt {k}"), (1000 + k * 20).to_string()]));
        }
        let live_paras: Vec<Value> = (0..10).map(|i| json!({
            "id": format!("@live:p{i}"),
            "text": format!("Paragraph {i} with **bold**, `inline_code_{i}`, and issue #123.\n\n```rust\nfn f_{i}() -> usize {{ {i} }}\n```"),
        })).collect();
        let session = json!({"info":{}});
        let hub_info = json!({});
        let p = json!({
            "page": {"thread": "t-long", "rows": rows_no_img, "pageSize": 80},
            "liveParas": live_paras,
            "now": 5000_000u64,
        });

        // 1. First call populates TimelineCache (with prefix split even at 40 replies!) and LiveParaCache
        let (_, _, de1, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-long", &p, &session, &hub_info, "", false, true).unwrap();
        let de1 = de1.unwrap();
        let base_id_1 = de1.base_id;
        let mat1 = de1.materialize();

        // 2. Second call hits both TimelineCache and LiveParaCache — must reuse exact Arc pointers for liveParas
        let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-long", &p, &session, &hub_info, "", false, true).unwrap();
        let de2 = de2.unwrap();
        assert_eq!(de2.base_id, base_id_1);
        assert_eq!(de2.materialize(), mat1, "cached liveParas must match cold build bit-for-bit");
        // Verify Arc pointer reuse on liveParas entries
        let lp1: Vec<_> = de1.tail.iter().filter(|v| v["partial"] == true).collect();
        let lp2: Vec<_> = de2.tail.iter().filter(|v| v["partial"] == true).collect();
        assert_eq!(lp1.len(), 10);
        for (a, b) in lp1.iter().zip(&lp2) {
            assert!(std::sync::Arc::ptr_eq(a, b), "liveParas cache hit must reuse the exact Arc<Value>");
        }

        // 3. Running -> completed on 40-reply thread MUST reuse prefix base_id and match cold build bit-for-bit!
        st.apply(&json!({"$":"TurnChanged","thread":"t-long","state":"completed","at":5001}));
        let p_done = json!({"page": {"thread": "t-long", "rows": rows_no_img, "pageSize": 80}, "now": 5001_000u64});
        let (_, _, de_done, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-long", &p_done, &session, &hub_info, "", false, true).unwrap();
        let de_done = de_done.unwrap();
        assert_eq!(de_done.base_id, base_id_1, "40-reply thread without displaced images must reuse prefix base_id");
        let done_mat = de_done.materialize();
        clear_timeline_cache_for_test();
        let (_, _, cold_done, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-long", &p_done, &session, &hub_info, "", false, true).unwrap();
        assert_eq!(done_mat, cold_done.unwrap().materialize(), "40-reply prefix split must match cold build bit-for-bit");

        // 4. Displaced reply containing an image filename safely disables prefix split
        let mut rows_with_img = rows_no_img.clone();
        // Reply a9 is the 30th newest assistant reply in es[..u] (indices 0..39 -> 39 is newest, 38..9 is 30 replies; tail has a39)
        // Put an image path in a9 so it sits at reverse-index 29 of es[..u] (displaced by tail's a39)
        for row in &mut rows_with_img {
            if row[2] == "a9" {
                row[8] = json!("Here is the screenshot:\n/tmp/shot.png");
            }
        }
        let es_img = page_ents(&rows_with_img, "t-long").unwrap();
        assert!(find_prefix_split(&es_img, false, false, "").is_none(), "displaced reply with image filename must safely disable prefix split");

        // 5. release_hot_processed_blocks() clears live_para_cache()
        release_hot_processed_blocks();
        assert_eq!(live_para_cache().lock().unwrap().len(), 0, "release_hot_processed_blocks must clear live_para_cache");
    }

    #[test]
    #[ignore]
    fn perf_bench_live_paras_and_long_timeline() {
        clear_timeline_cache_for_test();
        release_hot_processed_blocks();
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/no-such-proj","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-bench","project":"p1","title":"Bench","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-bench","state":"running","at":5000}));

        let rich_md = "### Analysis\n\nChecked `native/host/src/present/thread.rs` and fixed #1042:\n\n- **Cache**: bounded LRU keyed by 128-bit hash\n- **Parity**: exact JSON output\n\n```rust\nfn fast_path(x: u64) -> u64 {\n    x.wrapping_mul(0x517c_c1b7_2722_0a95)\n}\n```\n";
        let mut rows = Vec::new();
        for k in (0..45usize).rev() {
            let seq_a = (k * 2 + 2).to_string();
            let seq_u = (k * 2 + 1).to_string();
            rows.push(json!([seq_a, seq_a, format!("a{k}"), "t-bench", "", "msg", "assistant", "", format!("Turn {k}:\n{rich_md}"), (1000 + k * 20 + 10).to_string()]));
            rows.push(json!([seq_u, seq_u, format!("u{k}"), "t-bench", "", "msg", "user", "", format!("Question {k}"), (1000 + k * 20).to_string()]));
        }
        let live_paras: Vec<Value> = (0..25).map(|i| json!({
            "id": format!("@live:p{i}"),
            "text": format!("Streaming paragraph {i}:\n{rich_md}"),
        })).collect();
        let session = json!({"info":{}});
        let hub_info = json!({});
        let p = json!({
            "page": {"thread": "t-bench", "rows": rows, "pageSize": 90},
            "liveParas": live_paras,
            "now": 5000_000u64,
        });

        let iters = 40usize;
        // Cold liveParas (simulating uncached md_fresh per call on TimelineCache hit)
        let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &p, &session, &hub_info, "", false, true).unwrap();
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            release_hot_processed_blocks();
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &p, &session, &hub_info, "", false, true).unwrap();
        }
        let cold_lp_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // Warm liveParas (TimelineCache hit + LiveParaCache hit)
        let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &p, &session, &hub_info, "", false, true).unwrap();
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &p, &session, &hub_info, "", false, true).unwrap();
        }
        let warm_lp_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // Long 45-turn timeline: full cold rebuild vs prefix-split reuse when tail changes
        let t2 = std::time::Instant::now();
        for _ in 0..iters {
            clear_timeline_cache_for_test();
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &p, &session, &hub_info, "", false, true).unwrap();
        }
        let cold_long_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t3 = std::time::Instant::now();
        for i in 0..iters {
            let mut r2 = rows.clone();
            r2.insert(0, json!([(91 + i).to_string(), (91 + i).to_string(), format!("act{i}"), "t-bench", "", "act", "shell", "shell", format!("step {i}"), (5000 + i).to_string()]));
            let p2 = json!({"page": {"thread": "t-bench", "rows": r2, "pageSize": 91}, "liveParas": live_paras, "now": 5000_000u64});
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &p2, &session, &hub_info, "", false, true).unwrap();
        }
        let split_long_ms = t3.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH timeline liveParas(25): cold={cold_lp_ms:.3}ms warm={warm_lp_ms:.3}ms ({:.1}x) | 45-turn tail update: full={cold_long_ms:.3}ms prefix_split={split_long_ms:.3}ms ({:.1}x)",
            cold_lp_ms / warm_lp_ms.max(0.001),
            cold_long_ms / split_long_ms.max(0.001),
        );
    }

    #[test]
    fn timeline_cache_mru_and_deferred_parts_parity_and_bench() {
        clear_timeline_cache_for_test();
        crate::present::keys::clear_keys_cache_for_test();
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Proj","root":"/home/user/p1","at":1}));
        for i in 0..96usize {
            let tid = format!("t-mru-{i:02}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("T{i}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-opus-5-5","at":10 + i as u64}));
        }
        let hub_info = json!({
            "models": json!({
                "probed": true,
                "claude": ["opus", "sonnet", "haiku", "claude-opus-5-5", "claude-sonnet-5-5"],
                "about": {"claude": {"cli": "2.1.357", "labels": {"default": "Default", "opus": "Opus 5.5"}, "efforts": {"default": ["low", "medium", "high"]}}}
            }).to_string()
        });
        let session = json!({"sel": "t-mru-95", "drafts": {}, "info": {}});
        // Populate all 96 cache slots so t-mru-95 sits at the MRU back of the Vec
        for i in 0..96usize {
            let tid = format!("t-mru-{i:02}");
            let rows = vec![
                json!(["2", "2", format!("a{i}"), tid, "", "msg", "assistant", "", "Reply text", "2000"]),
                json!(["1", "1", format!("u{i}"), tid, "", "msg", "user", "", "Hello", "1990"]),
            ];
            let p = json!({"page": {"thread": tid, "rows": rows, "pageSize": 2}, "now": 5000_000u64});
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", &tid, &p, &session, &hub_info, "", true, true).unwrap();
        }
        let target_rows = vec![
            json!(["2", "2", "a95", "t-mru-95", "", "msg", "assistant", "", "Reply text", "2000"]),
            json!(["1", "1", "u95", "t-mru-95", "", "msg", "user", "", "Hello", "1990"]),
        ];
        let p = json!({"page": {"thread": "t-mru-95", "rows": target_rows, "pageSize": 2}, "now": 5000_000u64});

        // 1. Parity: DeferredThreadGuard + hydrate_thread_parts_in_place == unguarded (both without and with Buy it)
        for buy_session in [
            json!({"sel": "t-mru-95", "drafts": {}, "info": {}}),
            json!({"sel": "t-mru-95", "drafts": {}, "info": {"fab.buy:t-mru-95": "Buy PCB", "fab.ready:t-mru-95": "Ready"}}),
        ] {
            let (plain, _, _, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-mru-95", &p, &buy_session, &hub_info, "", true, true).unwrap();
            let guard = DeferredThreadGuard::enter();
            let (deferred, _, _, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-mru-95", &p, &buy_session, &hub_info, "", true, true).unwrap();
            let parts = guard.take().expect("DeferredThreadGuard must capture parts");
            let mut shown = serde_json::Map::new();
            shown.insert("thread".into(), deferred);
            hydrate_thread_parts_in_place(&mut shown, &parts);
            assert_eq!(serde_json::to_string(&shown["thread"]).unwrap(), serde_json::to_string(&plain).unwrap(), "deferred thread parity mismatch");
        }

        // 2. Benchmark: uncached keys + inline vs cached keys + DeferredThreadGuard on 96-entry MRU timeline cache hit
        let iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            crate::present::keys::clear_keys_cache_for_test();
            std::hint::black_box(thread_object_checked_with_session_and_info_defer(&st, "h", "t-mru-95", &p, &session, &hub_info, "", true, true).unwrap());
        }
        let before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let guard = DeferredThreadGuard::enter();
            let res = thread_object_checked_with_session_and_info_defer(&st, "h", "t-mru-95", &p, &session, &hub_info, "", true, true).unwrap();
            let parts = guard.take();
            std::hint::black_box((res, parts));
        }
        let after_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("BENCH present.timeline (96-entry cache hit): before={before_us:.1}us after={after_us:.1}us speedup={:.1}x", before_us / after_us.max(0.001));
    }

    #[test]
    fn timeline_watched_refs_ignore_non_sigil_words_and_unrelated_ref_rev() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.lean = true;
        let base_at: u64 = 1_780_000_000;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"App","root":"/home/user/app","at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-main","project":"p1","title":"Main","provider":"claude","model":"opus","at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-target","project":"p1","title":"TargetWork","provider":"claude","model":"opus","at":base_at})));
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});

        // 1. Mid-word/standalone sigils (`50%`, `a > b`, `foo@bar`, `&&`, `# 123`) must NOT populate `watched_refs`.
        let rows_plain = vec![
            json!(["1", "1", "u-plain", "t-main", "", "msg", "user", "", "Progress 50%, a > b, foo@bar, x && y, # 123", (base_at + 1).to_string()]),
        ];
        let p_plain = json!({"now": (base_at + 60) * 1000, "page": {"thread": "t-main", "rows": rows_plain}, "window": {"remaining": 0}});
        let (_, _, de1, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-main", &p_plain, &session, &hub_info, "", false, true).unwrap();
        let id_plain = de1.unwrap().base_id;
        {
            let g = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
            let e = g.iter().rev().find(|e| e.key.thread == "t-main").expect("cached");
            assert!(e.watched_refs.is_empty(), "mid-word/standalone sigils must not populate watched_refs");
        }
        // Unrelated ref_rev bump must still hit with exact same base_id.
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-other-1","project":"p1","title":"OtherOne","provider":"claude","model":"opus","at":base_at + 2})));
        let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-main", &p_plain, &session, &hub_info, "", false, true).unwrap();
        assert_eq!(de2.unwrap().base_id, id_plain, "plain prose with 50%/foo@bar must hit cache across ref_rev bumps");

        // 2. Real sigil word `>targetwork`: unrelated `ref_rev` bumps MUST NOT rebuild, while renaming
        //    or updating `summary.t-target` MUST invalidate and reflect the new pill.
        clear_timeline_cache_for_test();
        let rows_ref = vec![
            json!(["1", "1", "u-ref", "t-main", "", "msg", "user", "", "See >targetwork for details", (base_at + 3).to_string()]),
        ];
        let p_ref = json!({"now": (base_at + 60) * 1000, "page": {"thread": "t-main", "rows": rows_ref}, "window": {"remaining": 0}});
        let (_, _, r1, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-main", &p_ref, &session, &hub_info, "", false, true).unwrap();
        let r1 = r1.unwrap();
        let id_ref = r1.base_id;
        assert_eq!(r1.materialize()[0]["refs"][0]["label"], "TargetWork");

        // Bump `ref_rev` via unrelated threads and summaries -> MUST keep exact same base_id!
        for k in 0..5 {
            assert!(st.apply(&json!({"$":"ThreadCreated","id":format!("t-noise-{k}"),"project":"p1","title":format!("Noise {k}"),"provider":"claude","model":"opus","at":base_at + 10 + k})));
            assert!(st.apply(&json!({"$":"SettingSet","key":format!("summary.t-noise-{k}"),"value":"unrelated","at":base_at + 20 + k})));
        }
        let (_, _, r2, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-main", &p_ref, &session, &hub_info, "", false, true).unwrap();
        assert_eq!(r2.unwrap().base_id, id_ref, "unrelated ref_rev bumps must NOT rebuild cached timeline");
        // Atomic ref_rev on the cached entry should have advanced to st.ref_rev.
        {
            let g = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
            let e = g.iter().rev().find(|e| e.key.thread == "t-main").expect("cached");
            assert_eq!(e.ref_rev.load(std::sync::atomic::Ordering::Relaxed), st.ref_rev);
        }

        // Now mutate the actually referenced target's summary -> MUST invalidate and update pill desc!
        assert!(st.apply(&json!({"$":"SettingSet","key":"summary.t-target","value":"Updated target summary","at":base_at + 30})));
        let (_, _, r3, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-main", &p_ref, &session, &hub_info, "", false, true).unwrap();
        let r3 = r3.unwrap();
        assert_ne!(r3.base_id, id_ref, "changing referenced target summary must invalidate timeline cache");
        assert_eq!(r3.materialize()[0]["refs"][0]["desc"], "Updated target summary");
    }

    #[test]
    fn timeline_pending_large_entry_admitted_and_shrinks_after_deflate() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            clear_timeline_cache_for_test();
            let mut st = State::new();
            st.lean = true;
            assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"","at":1})));
            assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-big","project":"p1","title":"Big","provider":"claude","model":"opus","at":1})));
            // Build a timeline whose uncompressed `quick_est_bytes` exceeds `TIMELINE_PACKED_BYTES` (1.5 MiB)
            // while its deflated size is tiny (< 100 KiB).
            let big_text = "Repeated markdown diagnostic line for timeline cache admission testing.\n".repeat(450);
            let mut rows = Vec::new();
            for k in (0..40usize).rev() {
                let seq = (k + 1).to_string();
                let role = if k % 2 == 0 { "user" } else { "assistant" };
                rows.push(json!([seq, seq, format!("m{k}"), "t-big", "", "msg", role, "", format!("Entry {k}:\n{big_text}"), (1000 + k).to_string()]));
            }
            let session = json!({"info": {}, "drafts": {}});
            let hub_info = json!({});
            let params = json!({"now": 2000_000u64, "page": {"thread": "t-big", "rows": rows, "pageSize": 40}, "window": {"remaining": 0}});
            let (_, _, de1, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-big", &params, &session, &hub_info, "", false, true).unwrap();
            let id1 = de1.unwrap().base_id;
            // Must be admitted to TimelineCache immediately (second call hits exact same base_id!).
            let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-big", &params, &session, &hub_info, "", false, true).unwrap();
            assert_eq!(de2.unwrap().base_id, id1, "large Pending timeline (>1.5 MiB uncompressed, <200 KiB deflated) must be admitted instead of 100% miss");
            // Wait briefly for background deflate to finish and verify live_bytes shrinks well below 1.5 MiB.
            for _ in 0..50 {
                let sz = timeline_cache().lock().unwrap_or_else(|e| e.into_inner())
                    .iter().rev().find(|e| e.key.thread == "t-big").map(|e| e.live_bytes());
                if sz.is_some_and(|b| b < 256 << 10) { break; }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let final_sz = timeline_cache().lock().unwrap_or_else(|e| e.into_inner())
                .iter().rev().find(|e| e.key.thread == "t-big").map(|e| e.live_bytes()).expect("still cached");
            assert!(final_sz < 256 << 10, "finished Deflated timeline must report compact deflated live_bytes (got {final_sz})");
        });
    }

    #[test]
    fn timeline_intra_turn_prefix_reuse_matches_full_build_byte_for_byte() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-intra","project":"p1","title":"Intra","provider":"claude","model":"opus","at":1})));
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t-intra","state":"running","at":3000})));

        // Build a long single active turn: user u1 -> tools -> asst a1 -> tools -> asst a2 -> tools -> asst a3 -> tool.
        // Rows are newest first.
        let base_rows: Vec<Value> = vec![
            json!(["11", "11", "t3_1", "t-intra", "", "act", "tool", "shell", "cargo test", "2010"]),
            json!(["10", "10", "a3", "t-intra", "", "msg", "assistant", "", "Running final verification now.", "2009"]),
            json!(["9", "9", "t2_2", "t-intra", "", "act", "tool", "edit", "edit b.rs", "2008"]),
            json!(["8", "8", "t2_1", "t-intra", "", "act", "tool", "read", "read b.rs", "2007"]),
            json!(["7", "7", "a2", "t-intra", "", "msg", "assistant", "", "Fixed the second hotspot cleanly.", "2006"]),
            json!(["6", "6", "t1_2", "t-intra", "", "act", "tool", "edit", "edit a.rs", "2005"]),
            json!(["5", "5", "t1_1", "t-intra", "", "act", "tool", "read", "read a.rs", "2004"]),
            json!(["4", "4", "a1", "t-intra", "", "msg", "assistant", "", "Inspecting the first hotspot.", "2003"]),
            json!(["3", "3", "t0_1", "t-intra", "", "act", "tool", "read", "read Cargo.toml", "2002"]),
            json!(["2", "2", "u1", "t-intra", "", "msg", "user", "", "Optimize the hot paths", "2001"]),
            json!(["1", "1", "a0", "t-intra", "", "msg", "assistant", "", "Ready.", "1001"]),
            json!(["0", "0", "u0", "t-intra", "", "msg", "user", "", "Hello", "1000"]),
        ];
        let es_check = page_ents(&base_rows, "t-intra").unwrap();
        assert!(
            matches!(find_prefix_split(&es_check, true, false, ""), Some(PrefixSplit::IntraTurn { .. })),
            "long active turn with multiple assistant messages must select IntraTurn split"
        );

        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});
        let p1 = json!({"page": {"thread": "t-intra", "rows": base_rows, "pageSize": 40}, "now": 3000_000u64});
        let (_, _, de1, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-intra", &p1, &session, &hub_info, "", false, true).unwrap();
        let de1 = de1.unwrap();
        let base_id_1 = de1.base_id;

        // Append more tool calls to the active turn tail -> MUST reuse exact same prefix base_id!
        let mut r2 = base_rows.clone();
        r2.insert(0, json!(["12", "12", "t3_2", "t-intra", "", "act", "tool", "shell", "cargo check", "2011"]));
        r2.insert(0, json!(["13", "13", "t3_3", "t-intra", "", "act", "tool", "shell", "git diff", "2012"]));
        let p2 = json!({"page": {"thread": "t-intra", "rows": r2, "pageSize": 40}, "now": 3000_000u64});
        let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-intra", &p2, &session, &hub_info, "", false, true).unwrap();
        let de2 = de2.unwrap();
        assert_eq!(de2.base_id, base_id_1, "new tool calls in active turn must reuse intra-turn prefix base_id");

        // Compare byte-for-byte JSON against uncached full build (with running=true AND running=false, stopped mark).
        let utc = Rule::utc();
        let cached_running_json = serde_json::to_string(&de2.materialize()).unwrap();
        let full_running = {
            let es = page_ents(&r2, "t-intra").unwrap();
            entries_w_with_blocks_deduped(&es, None, true, false, "", &|_| false, 3000_000, Some(&utc), &|_| 0, 0, &|t, _| md_blocks(t)).unwrap()
        };
        let mut expected_running = full_running;
        expected_running.push(working_entry_for("t-intra", false));
        assert_eq!(cached_running_json, serde_json::to_string(&Value::Array(expected_running)).unwrap(), "intra-turn running split must be byte-identical to full build");

        // Transition to completed -> MUST still reuse intra-turn prefix base_id and match full build byte-for-byte!
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t-intra","state":"completed","at":3005})));
        let p3 = json!({"page": {"thread": "t-intra", "rows": r2, "pageSize": 40}, "now": 3005_000u64});
        let (_, _, de3, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-intra", &p3, &session, &hub_info, "", false, true).unwrap();
        let de3 = de3.unwrap();
        assert_eq!(de3.base_id, base_id_1, "turn completion must still reuse intra-turn prefix base_id");
        let cached_done_json = serde_json::to_string(&de3.materialize()).unwrap();
        let full_done = {
            let es = page_ents(&r2, "t-intra").unwrap();
            entries_w_with_blocks_deduped(&es, None, false, false, "", &|_| false, 3005_000, Some(&utc), &|_| 0, 0, &|t, _| md_blocks(t)).unwrap()
        };
        assert_eq!(cached_done_json, serde_json::to_string(&Value::Array(full_done)).unwrap(), "intra-turn completed split must be byte-identical to full build");

        // Setting `stopped.u1` invalidates `watched_settings` and produces byte-identical stopped stamp!
        assert!(st.apply(&json!({"$":"SettingSet","key":"stopped.u1","value":"1","at":3006})));
        let p4 = json!({"page": {"thread": "t-intra", "rows": r2, "pageSize": 40}, "now": 3006_000u64});
        let (_, _, de4, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-intra", &p4, &session, &hub_info, "", false, true).unwrap();
        let cached_stopped_json = serde_json::to_string(&de4.unwrap().materialize()).unwrap();
        let full_stopped = {
            let es = page_ents(&r2, "t-intra").unwrap();
            entries_w_with_blocks_deduped(&es, None, false, false, "", &|_| false, 3006_000, Some(&utc), &|m| if m == "u1" { 1 } else { 0 }, 0, &|t, _| md_blocks(t)).unwrap()
        };
        assert_eq!(cached_stopped_json, serde_json::to_string(&Value::Array(full_stopped)).unwrap(), "intra-turn stopped split must be byte-identical to full build");
    }

    #[test]
    fn launched_pills_attach_invalidate_cache_and_refresh_title() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.lean = true;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Board","root":"","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-chat","project":"p1","title":"Chat","provider":"claude","model":"opus","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-child","project":"p1","title":"Initial Title","provider":"claude","model":"opus","at":2})));
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t-chat","state":"running","at":10})));

        let rows = vec![
            json!(["2", "2", "say1", "t-chat", "", "msg", "assistant", "", "Kicking off a thread now.", "12"]),
            json!(["1", "1", "u1", "t-chat", "", "msg", "user", "", "Please investigate the rail", "10"]),
        ];
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});
        let p = json!({"page": {"thread": "t-chat", "rows": rows, "pageSize": 32}, "now": 20_000u64});

        // Before launch setting is written, say1 has no `launched` array.
        let (_, _, de0, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-chat", &p, &session, &hub_info, "", false, true).unwrap();
        let e0 = de0.unwrap().materialize();
        let say0 = e0.as_array().unwrap().iter().find(|e| e["id"] == "say1").unwrap();
        assert!(say0.get("launched").is_none());

        // Writing `launched.msg.t-chat/say1` invalidates `watched_settings` and attaches the pill immediately.
        let val = crate::present::launched::merge_record(
            "",
            crate::present::launched::Record {
                thread_id: "t-child".into(),
                title: "Initial Title".into(),
                project_id: "p1".into(),
                project_name: "Board".into(),
                machine: String::new(),
                reply_to: "u1".into(),
                at: 13,
            },
        );
        assert!(st.apply(&json!({"$":"SettingSet","key":"launched.msg.t-chat/say1","value":val,"at":13})));
        let (_, _, de1, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-chat", &p, &session, &hub_info, "", false, true).unwrap();
        let e1 = de1.unwrap().materialize();
        let say1 = e1.as_array().unwrap().iter().find(|e| e["id"] == "say1").unwrap();
        assert_eq!(say1["launched"].as_array().unwrap().len(), 1);
        assert_eq!(say1["launched"][0]["threadId"], "t-child");
        assert_eq!(say1["launched"][0]["label"], "%Board · Initial Title");
        assert_eq!(say1["launched"][0]["url"], "backplane://thread/t-child");

        // Renaming the launched thread refreshes the pill label via `watched_launches`.
        assert!(st.apply(&json!({"$":"ThreadRenamed","id":"t-child","title":"Renamed Title","at":14})));
        let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-chat", &p, &session, &hub_info, "", false, true).unwrap();
        let e2 = de2.unwrap().materialize();
        let say2 = e2.as_array().unwrap().iter().find(|e| e["id"] == "say1").unwrap();
        assert_eq!(say2["launched"][0]["label"], "%Board · Renamed Title");
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Radio","root":"/radio","at":15})));
        assert!(st.apply(&json!({"$":"ThreadProjectSet","id":"t-child","project":"p2","at":16})));
        let (_, _, de3, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-chat", &p, &session, &hub_info, "", false, true).unwrap();
        let e3 = de3.unwrap().materialize();
        let say3 = e3.as_array().unwrap().iter().find(|e| e["id"] == "say1").unwrap();
        assert_eq!(say3["launched"][0]["label"], "%Radio · Renamed Title");
    }

    /// What a bot's message answers reaches the desktop's rows from the lean state, on an ordinary answer and on a card, also when it is written after the message.
    #[test]
    fn what_a_bot_answers_is_on_its_row() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.lean = true;
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-loop","project":"","title":"Bot","provider":"claude","model":"opus","at":1})));
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t-loop","state":"completed","at":10})));
        let rows = vec![
            json!(["3", "3", "tell:c1", "t-loop", "", "msg", "assistant", json!({"v":2,"items":[{"kind":"completed","badge":"DONE","tone":"accent","text":"It fits.","at":13,"ref":"thread:w"}]}).to_string(), "**It fits.**", "13"]),
            json!(["2", "2", "say1", "t-loop", "", "msg", "assistant", "", "Use the first one.", "12"]),
            json!(["1", "1", "u1", "t-loop", "", "msg", "user", "", "Which one?", "10"]),
        ];
        let (session, info) = (json!({"info": {}, "drafts": {}}), json!({}));
        let p = json!({"page": {"thread": "t-loop", "rows": rows, "pageSize": 32}, "now": 20_000u64});
        let row = |st: &State, id: &str| {
            let (_, _, de, _) = thread_object_checked_with_session_and_info_defer(st, "h", "t-loop", &p, &session, &info, "", false, true).unwrap();
            de.unwrap().materialize().as_array().unwrap().iter().find(|e| e["id"] == id).unwrap().clone()
        };
        for id in ["say1", "tell:c1"] {
            assert!(row(&st, id).get("replyTo").is_none(), "{id}");
            st.apply(&json!({"$":"SettingSet","key":format!("reply.msg.t-loop/{id}"),"value":r#"[{"id":"u1","quote":"Which one?"}]"#,"at":14}));
            assert_eq!(row(&st, id)["replyTo"], json!({"id":"u1","quote":"Which one?"}), "{id}");
        }
        assert!(row(&st, "tell:c1")["push"].is_object(), "the card stays a card");
    }

    #[test]
    #[ignore]
    fn bench_timeline_ref_rev_and_intra_turn() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.lean = true;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-b","project":"p1","title":"Bench","provider":"claude","model":"opus","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-ref","project":"p1","title":"RefTarget","provider":"claude","model":"opus","at":1})));
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t-b","state":"running","at":5000})));

        let rich_md = "### Analysis\n\nChecked `native/host/src/present/thread.rs`:\n- **Point 1**: fast path\n- **Point 2**: zero rebuild\n\n```rust\nfn f(x: u64) -> u64 { x.wrapping_mul(3) }\n```\n".repeat(3);
        let mut rows = Vec::new();
        rows.push(json!(["62", "62", "a_cur", "t-b", "", "msg", "assistant", "", format!("Latest step:\n{rich_md}"), "4990"]));
        for k in (1..=30usize).rev() {
            rows.push(json!([(k * 2).to_string(), (k * 2).to_string(), format!("a{k}"), "t-b", "", "msg", "assistant", "", format!("Step {k}:\n{rich_md}"), (2000 + k * 10).to_string()]));
            rows.push(json!([(k * 2 - 1).to_string(), (k * 2 - 1).to_string(), format!("tc{k}"), "t-b", "", "act", "tool", "shell", format!("cmd {k}"), (2000 + k * 10 - 5).to_string()]));
        }
        rows.push(json!(["0", "0", "u0", "t-b", "", "msg", "user", "", "Check >reftarget at 50% progress", "1900"]));

        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});
        let p = json!({"page": {"thread": "t-b", "rows": rows, "pageSize": 80}, "now": 5000_000u64});

        // 1. Unrelated ref_rev bumps: before (forced cache clear = old behavior) vs after (watched_refs hit)
        let iters = 50usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            clear_timeline_cache_for_test();
            std::hint::black_box(thread_object_checked_with_session_and_info_defer(&st, "h", "t-b", &p, &session, &hub_info, "", false, true).unwrap());
        }
        let before_ref_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-b", &p, &session, &hub_info, "", false, true).unwrap();
        let t1 = std::time::Instant::now();
        for k in 0..iters {
            st.ref_rev = st.ref_rev.wrapping_add(1);
            let _ = k;
            std::hint::black_box(thread_object_checked_with_session_and_info_defer(&st, "h", "t-b", &p, &session, &hub_info, "", false, true).unwrap());
        }
        let after_ref_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // 2. Intra-turn tool call appends on 1-user-message long turn: before (full rebuild) vs after (IntraTurn split)
        let t2 = std::time::Instant::now();
        for i in 0..iters {
            let mut r2 = rows.clone();
            r2.insert(0, json!([(100 + i).to_string(), (100 + i).to_string(), format!("tc_new_{i}"), "t-b", "", "act", "tool", "shell", format!("step {i}"), (5000 + i).to_string()]));
            let p2 = json!({"page": {"thread": "t-b", "rows": r2, "pageSize": 80}, "now": 5000_000u64});
            std::hint::black_box(thread_object_checked_with_session_and_info_defer(&st, "h", "t-b", &p2, &session, &hub_info, "", false, true).unwrap());
        }
        let after_intra_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH timeline ref_rev bump: before={before_ref_ms:.3}ms after={after_ref_ms:.3}ms ({:.1}x) | intra-turn tool append: before={before_ref_ms:.3}ms after={after_intra_ms:.3}ms ({:.1}x)",
            before_ref_ms / after_ref_ms.max(0.0001),
            before_ref_ms / after_intra_ms.max(0.0001),
        );
    }

    #[test]
    fn timeline_watched_labels_invalidation_and_steady_state_hit() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.lean = true;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1798070661-1","title":"Alpha","root":"/w/a","at":1})));
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1798070661-2","title":"Beta","root":"/w/b","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1798070661-100","project":"p1798070661-1","title":"Main","provider":"claude","model":"opus","at":2})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1798070661-101","project":"p1798070661-1","title":"SubWork","provider":"claude","model":"opus","at":2})));
        assert!(st.apply(&json!({"$":"RoomSet","id":"r1798070661-3","name":"DesignRoom","kind":"room","members":"","at":2})));
        assert!(st.apply(&json!({"$":"BotSet","id":"b1","name":"HelperBot","thread":"t1798070661-100","color":"#ff0000","at":2})));

        let rows = vec![
            json!(["2", "2", "a1", "t1798070661-100", "", "msg", "assistant", "", "See t1798070661-101, backplane://project/p1798070661-2, r1798070661-3, and backplane://bot/b1.", "2002"]),
            json!(["1", "1", "u1", "t1798070661-100", "", "msg", "user", "", "Check refs", "2000"]),
        ];
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});
        let p = json!({"page": {"thread": "t1798070661-100", "rows": rows, "pageSize": 40}, "now": 3000_000u64});

        let render = |st: &State| {
            let (_, _, de, _) = thread_object_checked_with_session_and_info_defer(st, "h", "t1798070661-100", &p, &session, &hub_info, "", false, true).unwrap();
            let de = de.unwrap();
            (de.base_id, serde_json::to_string(&de.materialize()).unwrap())
        };

        let (id0, j0) = render(&st);
        assert!(j0.contains("%Alpha · SubWork"), "{j0}");
        assert!(j0.contains("%Beta"), "{j0}");
        assert!(j0.contains("#DesignRoom"), "{j0}");
        assert!(j0.contains("@HelperBot"), "{j0}");

        // 1. Steady-state cache hit keeps exact same base_id
        let (id1, _) = render(&st);
        assert_eq!(id1, id0, "steady-state cache hit must keep base_id");

        // 2. Unrelated thread creation bumps ref_rev -> must still hit cache and advance label_rev
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1798070661-999","project":"p1798070661-1","title":"Unrelated","provider":"claude","model":"opus","at":3})));
        let (id2, _) = render(&st);
        assert_eq!(id2, id0, "unrelated ref_rev bump must not rebuild timeline");
        let empty_joined = std::collections::HashMap::new();
        let projects = super::super::mailpush::Projects { local: &st, far: &[], joined: &empty_joined };
        let expected_stamp = label_stamp(&projects);
        {
            let g = timeline_cache().lock().unwrap();
            let e = g.iter().find(|e| e.entries_id == id0).unwrap();
            assert_eq!(e.label_rev.load(std::sync::atomic::Ordering::Relaxed), expected_stamp, "label_rev should advance to current label_stamp");
        }

        // 3. ThreadRenamed invalidates immediately
        assert!(st.apply(&json!({"$":"ThreadRenamed","id":"t1798070661-101","title":"RenamedSub","at":4})));
        let (id3, j3) = render(&st);
        assert_ne!(id3, id0, "ThreadRenamed must invalidate TimelineCache");
        assert!(j3.contains("%Alpha · RenamedSub"), "{j3}");

        // 4. ThreadProjectSet invalidates immediately
        assert!(st.apply(&json!({"$":"ThreadProjectSet","id":"t1798070661-101","project":"p1798070661-2","at":5})));
        let (id4, j4) = render(&st);
        assert_ne!(id4, id3, "ThreadProjectSet must invalidate TimelineCache");
        assert!(j4.contains("%Beta · RenamedSub"), "{j4}");

        // 5. ThreadDeleted invalidates immediately
        assert!(st.apply(&json!({"$":"ThreadDeleted","id":"t1798070661-101","at":6})));
        let (id5, j5) = render(&st);
        assert_ne!(id5, id4, "ThreadDeleted must invalidate TimelineCache");
        assert!(j5.contains("Unknown thread"), "{j5}");

        // 6. Project rename (ProjectCreated) and ProjectRemoved invalidate immediately
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1798070661-2","title":"BetaRenamed","root":"/w/b","at":7})));
        let (id6, j6) = render(&st);
        assert_ne!(id6, id5, "Project rename must invalidate TimelineCache");
        assert!(j6.contains("%BetaRenamed"), "{j6}");

        assert!(st.apply(&json!({"$":"ProjectRemoved","id":"p1798070661-2","at":8})));
        let (id7, j7) = render(&st);
        assert_ne!(id7, id6, "ProjectRemoved must invalidate TimelineCache");
        assert!(j7.contains("Unknown project"), "{j7}");

        // 7. Room rename and RoomDeleted invalidate immediately
        assert!(st.apply(&json!({"$":"RoomSet","id":"r1798070661-3","name":"DesignRoomV2","kind":"room","members":"","at":9})));
        let (id8, j8) = render(&st);
        assert_ne!(id8, id7, "RoomSet rename must invalidate TimelineCache");
        assert!(j8.contains("#DesignRoomV2"), "{j8}");

        // 8. Bot rename invalidates immediately
        assert!(st.apply(&json!({"$":"BotSet","id":"b1","name":"SuperBot","thread":"t1798070661-100","color":"#ff0000","at":10})));
        let (id9, j9) = render(&st);
        assert_ne!(id9, id8, "BotSet rename must invalidate TimelineCache");
        assert!(j9.contains("@SuperBot"), "{j9}");
    }

    #[test]
    #[ignore]
    fn bench_timeline_watched_labels_cache_hit() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.lean = true;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1798070661-1","title":"Backplane","root":"/w/bp","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1798070661-0","project":"p1798070661-1","title":"Main","provider":"claude","model":"opus","at":2})));
        let mut refs_text = String::from("Referenced threads: ");
        for i in 1..=20usize {
            let tid = format!("t1798070661-{i:04}");
            assert!(st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p1798070661-1","title":format!("Feature branch task {i}"),"provider":"claude","model":"opus","at":2})));
            refs_text.push_str(&tid);
            refs_text.push_str(", ");
        }
        let rows = vec![
            json!(["2", "2", "a1", "t1798070661-0", "", "msg", "assistant", "", refs_text, "2002"]),
            json!(["1", "1", "u1", "t1798070661-0", "", "msg", "user", "", "Summarize all", "2000"]),
        ];
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});
        let p = json!({"page": {"thread": "t1798070661-0", "rows": rows, "pageSize": 40}, "now": 3000_000u64});

        // Prime cache
        let (_, _, de0, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t1798070661-0", &p, &session, &hub_info, "", false, true).unwrap();
        let base_id = de0.unwrap().base_id;
        let watched_labels = {
            let g = timeline_cache().lock().unwrap();
            g.iter().find(|e| e.entries_id == base_id).unwrap().watched_labels.clone()
        };
        assert_eq!(watched_labels.len(), 20);

        let iters = 2000usize;
        // BEFORE: simulating per-tick `reflabel::here()` + re-evaluating every watched label on cache hit
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let here = super::super::reflabel::here();
            let names = super::super::reflabel::Names { local: &st, far: &[], here: &here };
            let ok = watched_labels.iter().all(|(r, l)| names.label(r, "t1798070661-0") == *l);
            std::hint::black_box(ok);
        }
        let before_validation_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // AFTER: O(1) `label_stamp` validation vs old per-tick `reflabel::here()` + 20 `Names::label` rechecks
        let empty_joined = std::collections::HashMap::new();
        let projects = super::super::mailpush::Projects { local: &st, far: &[], joined: &empty_joined };
        let t_stamp = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(label_stamp(&projects));
        }
        let after_validation_us = t_stamp.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(thread_object_checked_with_session_and_info_defer(&st, "h", "t1798070661-0", &p, &session, &hub_info, "", false, true).unwrap());
        }
        let after_hit_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let est_before_hit_us = after_hit_us + before_validation_us;

        eprintln!(
            "BENCH Target3 (present.timeline cache hit w/ 20 watched_labels): validation before={before_validation_us:.2}us after={after_validation_us:.3}us ({:.0}x) | full_hit est_before={est_before_hit_us:.2}us after={after_hit_us:.2}us",
            before_validation_us / after_validation_us.max(0.001),
        );
    }

    #[test]
    fn clock_shows_year_only_when_different_in_viewers_zone() {
        let ny = Rule::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
        // 2026-12-31 23:30 EST == 2027-01-01 04:30 UTC (already 2027 in UTC, still 2026 in New York)
        let now_ny_2026 = 1_798_777_800u64;
        // 2026-12-30 14:05 EST (same year in NY)
        let dec30_2026 = 1_798_657_500u64;
        // 2027-01-01 00:30 EST (different year in NY)
        let jan01_2027 = 1_798_781_400u64;
        // 2026-01-03 14:05 EST (last year when viewed in 2027)
        let jan03_2026 = 1_767_467_100u64;
        // 2027-01-03 14:05 EST
        let jan03_2027 = 1_799_003_100u64;

        assert_eq!(clock(dec30_2026, now_ny_2026, &ny), "Wed 30 Dec 14:05");
        assert_eq!(clock(jan01_2027, now_ny_2026, &ny), "Fri 1 Jan 2027 00:30");
        // Same instant in UTC is already 2027: Dec 30 2026 gets "2026" in UTC, Jan 1 2027 is today.
        assert_eq!(clock(dec30_2026, now_ny_2026, &Rule::utc()), "Wed 30 Dec 2026 19:05");
        assert_eq!(clock(jan01_2027, now_ny_2026, &Rule::utc()), "05:30");
        // Viewed on Jan 3 2027: last year's Jan 3 shows 2026, today shows HH:MM.
        assert_eq!(clock(jan03_2026, jan03_2027, &ny), "Sat 3 Jan 2026 14:05");
        assert_eq!(clock(jan03_2027, jan03_2027, &ny), "14:05");
        // clock_day keeps the date on today and adds the year on prior years.
        assert_eq!(clock_day(jan03_2027, jan03_2027, &ny), "Sun 3 Jan 14:05");
        assert_eq!(clock_day(jan03_2026, jan03_2027, &ny), "Sat 3 Jan 2026 14:05");
    }
}

/// A thread's sandbox for its header: what its running agent was started in, else what its next start gets (None before the probe has answered).
pub fn sandbox_of(st: &State, project: &str, thread: &str, hub_info: &Value) -> Option<Value> {
    let get = |k: &str| st.settings.get(k).cloned().unwrap_or_default();
    let title = st.projects.get(project).map(|p| p.title.as_str()).unwrap_or("");
    // one call into the sandbox (agents/sandbox/view.rs `header`): a program that only counts screens (bin/screen-audit.rs) has none of it
    crate::agents::sandbox::view::header(&get, (project, title), thread, hub_info)
}
