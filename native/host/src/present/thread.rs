//! `shown.thread` entries, as the helper draws them, from the
//! page rows the hub reads out of its index. Pure: rows in, JSON out. `None` is "not ported": anything this first cut does not reproduce
//! exactly (images, chat rows, reminders, thoughts, design steps, terminals, reviews, API errors, restart rows, attachments, other time zones,
//! stop/fail marks, rows sent to another thread) makes the caller fall to the helper, so a `Some` is always the helper's answer.
use crate::{md, stamp};
use super::tz::Rule;
use serde_json::{json, Value};
use std::collections::HashMap;

/// the page rows are [seq ord id thread src kind role akind text at], newest first
#[derive(Clone, Debug)]
pub struct Ent { pub id: String, pub msg: bool, pub role: String, pub akind: String, pub text: String, pub at: u64 }

/// the rows the page holds (the helper draws the newest 32), oldest first; None for a row this port does not draw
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
    let mut counts: HashMap<String, usize> = HashMap::with_capacity(cap);
    for r in rows {
        if !cell_eq(r, 3, thread) { continue } // a row this thread sent into another thread: not shown here (a gap in a key, not a refused screen); one another thread sent here is
        // (its `src`): a subthread's, a bot's or the uberbot's message is a message of this thread, and it is what cut into the turn
        let msg = match r.get(5).and_then(Value::as_str) { Some("msg") => true, Some("act") => false, _ => return None };
        let at = cell_u64(r, 9)?;
        let id = cell_owned(r, 2);
        *counts.entry(id.clone()).or_insert(0) += 1;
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
    let v = raw.into_iter().enumerate().map(|(idx, (seq, mut e))| {
        if !e.id.is_empty() && counts.get(&e.id).copied().unwrap_or(0) > 1 {
            let tag = if seq.is_empty() { idx.to_string() } else { seq };
            e.id = format!("{}@{tag}", e.id);
        }
        e
    }).collect();
    Some(v)
}

/// Disambiguate any duplicate ids in `es` (defense in depth for callers that build `Ent`s without `ents()`).
fn dedup_ids(es: &mut [Ent]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for e in es.iter() { if !e.id.is_empty() { *counts.entry(e.id.clone()).or_insert(0) += 1; } }
    if counts.values().all(|&n| n <= 1) { return }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for e in es.iter_mut() {
        if !e.id.is_empty() && counts.get(&e.id).copied().unwrap_or(0) > 1 {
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
        let first = last.text.split('\n').next().unwrap_or("").chars().take(160).collect::<String>();
        result.running = Some(if todo(&last.akind) || first.trim().is_empty() { shown_name(&last.akind) } else { first.trim().to_string() });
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
/// Stamp.clock: "14:05" on the day it is now, "Tue 14 Nov 14:05" on another, both on the wall clock of the person's zone
pub(crate) fn clock(at: u64, now: u64, zone: &Rule) -> String {
    let (w, wn) = (zone.wall(at), zone.wall(now));
    if w / 86400 == wn / 86400 { return hm(w) }
    let days = (w / 86400) as i64; let (_, m, d) = civil(days);
    format!("{} {} {} {}", DAYS[(days.saturating_add(3).rem_euclid(7)) as usize], d, MONS[m.saturating_sub(1).min(11)], hm(w))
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
    pub fn len(&self) -> usize { self.0.len() }
}

/// Every row draws; where its own key is not ready it degrades (images are not found: `images` is empty; attachment lines stay in the text; a reminder, a terminal
/// and a review comment show as plain activity rows; a thought shows only when the setting is on, and that setting refuses the thread). Kept for the refusal API.
fn plain(_e: &Ent) -> bool { true }

const CARRY: &str = "Backplane restarted while you were working. Continue where you left off.";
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
    if akind == "ride" && role == "info" { return text.starts_with("Delivered ") }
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
        if msg { return true }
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
/// The backend replies among `rows` (oldest first: (id, is a message, role, text)); `before`: the turn running when the first row was written was a backend one.
/// A turn is the person's when any of the inputs that started or steered it since the last reply is (several can run as one turn); a reply of `tell:` always shows.
pub fn backend_replies<'a>(rows: impl IntoIterator<Item = (&'a str, bool, &'a str, &'a str)>, before: bool) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new(); let mut t = Turnk { backend: before, fresh: false };
    for (id, msg, role, text) in rows { if msg && t.step(id, role, text) && role == "assistant" && !told_row(id) { out.insert(id.to_string()); } }
    out
}
/// The backend replies among `es` (oldest first, with disambiguated ids),
/// advancing `Turnk` across the page's lookahead rows (newest first) first so a user or
/// system message in the 17-row lookahead is never in a blind spot between `backendBefore` and `es`.
fn backend_replies_for_page(rows: &[Value], thread: &str, es: &[Ent], before: bool) -> std::collections::HashSet<String> {
    let mut t = Turnk { backend: before, fresh: false };
    for r in rows.iter().rev() {
        if r.get(3).and_then(Value::as_str) != Some(thread) { continue }
        if r.get(5).and_then(Value::as_str) != Some("msg") { continue }
        let id = r.get(2).and_then(Value::as_str).unwrap_or("");
        let role = r.get(6).and_then(Value::as_str).unwrap_or("");
        let text = r.get(8).and_then(Value::as_str).unwrap_or("");
        t.step(id, role, text);
    }
    let mut out = std::collections::HashSet::new();
    for e in es {
        if e.msg && t.step(&e.id, &e.role, &e.text) && e.role == "assistant" && !told_row(&e.id) {
            out.insert(e.id.clone());
        }
    }
    out
}
/// The state of that walk: whether the turn being written is a backend one, and whether a reply came since its last input.
pub struct Turnk { pub backend: bool, pub fresh: bool }
impl Turnk {
    /// one message; answers whether the turn is a backend one after it. The restart's carry (agents::carry_on) starts no turn of its own: it goes on
    /// with the turn the restart cut, so that turn stays whose it was (Dec 2: a person's turn that had already replied once was cut by a restart, and
    /// the carried turn's reply was hidden from Bub's chat as a backend one).
    pub fn step(&mut self, id: &str, role: &str, text: &str) -> bool {
        if role == "user" && text.starts_with(CARRY) { self.fresh = false }
        else if role == "user" || role == "system" { let b = input_backend(id, role, text); self.backend = if self.fresh { b } else { self.backend && b }; self.fresh = false }
        else if role == "assistant" { self.fresh = true }
        self.backend
    }
}
/// Whether the turn being written now (the newest rows, newest first) is a backend one (false when no input is among them).
pub fn last_input_backend(rows: &[crate::model::Row]) -> bool { turn_of(rows).backend }
/// The walk's state after the newest rows (newest first).
pub fn turn_of(rows: &[crate::model::Row]) -> Turnk {
    let mut t = Turnk { backend: false, fresh: true };
    for r in rows.iter().rev().filter(|r| r.kind == "msg") { t.step(&r.id, &r.role, &r.text); }
    t
}
/// `agent_only`, and in a bot's conversation `bot_private` too
pub fn hidden(bot: bool, id: &str, role: &str, text: &str) -> bool { agent_only(role, text) || (bot && bot_private(id, role, text)) }
/// Hub.order.note: Backplane's own note of an order's progress in its buy thread (settings/order.rs `progress`, ids "o:<order>:<status>")
fn hub_note(e: &Ent) -> bool { e.msg && e.role == "assistant" && e.id.starts_with("o:") }
fn blank(e: &Ent) -> bool { e.msg && ((e.role == "assistant" && white(&e.text)) || agent_only(&e.role, &e.text)) }
/// Fold.shown: blank messages left out, an error row an API error reply already says, and the restart row its continue message stands for
#[cfg(test)]
fn fold_shown(es: &[Ent]) -> Vec<Ent> {
    fold_shown_refs(es).into_iter().cloned().collect()
}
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
/// `now_ms`: the request's clock. None when any row needs what this cut does not do.
/// `waiting`: the turn has ended but the thread still waits on work it started (subagents, background shells, watched jobs): its last reply says
/// "Waiting since", never "Finished" before it is.
pub fn entries(es: &[Ent], running: bool, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8) -> Option<Vec<Value>> { entries_w(es, running, false, "", open, now_ms, zone, marks, end) }
/// `unread`: the person's messages the agent has not read yet (the setting `wait.<thread>`, ids apart by spaces; agents/mod.rs Wait.line).
pub fn entries_w(es: &[Ent], running: bool, waiting: bool, unread: &str, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8) -> Option<Vec<Value>> {
    entries_w_with_blocks(es, None, running, waiting, unread, open, now_ms, zone, marks, end, &|t, _| md_blocks(t))
}
fn entries_w_with_blocks(es: &[Ent], boundary: Option<&str>, running: bool, waiting: bool, unread: &str, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8, render_blocks: &dyn Fn(&str, bool) -> Vec<Value>) -> Option<Vec<Value>> {
    if !es.iter().all(plain) { return None }
    // Hist.seen: the design as it was before is no row
    let mut seen: Vec<Ent> = es.iter().filter(|e| !step_base(e)).cloned().collect();
    dedup_ids(&mut seen);
    entries_w_with_blocks_deduped(seen.as_slice(), boundary, running, waiting, unread, open, now_ms, zone, marks, end, render_blocks)
}
fn entries_w_with_blocks_deduped(es: &[Ent], boundary: Option<&str>, running: bool, waiting: bool, unread: &str, open: &dyn Fn(&str) -> bool, now_ms: u64, zone: Option<&Rule>, marks: &dyn Fn(&str) -> u8, end: u8, render_blocks: &dyn Fn(&str, bool) -> Vec<Value>) -> Option<Vec<Value>> {
    if !es.iter().all(plain) { return None }
    let restore = restore_points(es.iter().map(|e| (e.id.as_str(), e.msg, e.role.as_str(), e.akind.as_str(), e.text.as_str())));
    let vis: Vec<&Ent> = fold_shown_refs(es);
    let now = now_ms / 1000;
    // Stamp.ends over the page, oldest first in, walked newest first
    // a note Backplane posts in a buy thread (its order's progress: Paid, Ordered, Shipped) is no reply of the agent's: it ends no turn and says only its time
    let sx: Vec<stamp::E> = vis.iter().map(|e| if e.msg && (e.role == "user" || e.role == "system") { stamp::E::User { id: e.id.clone(), at: e.at } } else if e.msg && !hub_note(e) { stamp::E::Assistant { id: e.id.clone(), at: e.at } } else { stamp::E::Other }).collect();
    let ends: HashMap<String, u64> = stamp::ends(&sx, running);
    let stops = stops_refs(&vis, running, end, marks);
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
            if i == 0 || j == vis.len() || continuation || tool(vis[j]) { head["activity"] = json!(counts) }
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
fn stops_refs(es: &[&Ent], running: bool, end: u8, marks: &dyn Fn(&str) -> u8) -> HashMap<String, u8> {
    let (mut open, mut held, mut m) = (!running, String::new(), HashMap::new());
    for &e in es.iter().rev() {
        if !e.msg { continue }
        if e.role == "user" { let k = marks(&e.id); if k > 0 && !held.is_empty() { m.insert(held.clone(), k); } open = true; held.clear(); }
        else if e.role == "assistant" { let a = e.id.ends_with(":before"); if !a && open { held = e.id.clone(); } open = open && a; }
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
fn row_refusal(e: &Ent) -> Option<&'static str> {
    if plain(e) { return None }
    Some(if e.msg {
        if e.id.starts_with("@live:") { "row.live" }
        else if e.text.starts_with("API Error") { "row.api-error" }
        else if e.text.starts_with("Backplane") || e.text.starts_with("[Backplane]") { "row.backplane-note" }
        else if e.role=="user" { "row.attachment" }
        else if e.role=="assistant" { "row.image-or-blank" }
        else { "row.message-role" }
    } else if e.akind=="restart" { "row.restart" }else{ "row.activity-kind" })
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
pub fn review_json(st: &State, thread: &str) -> Value { crate::agents::review_mode::bar(st.settings.get(&crate::agents::review_mode::review_key(thread)).map_or("", String::as_str)) }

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
pub fn thread_object(st: &State, hub: &str, thread: &str, params: &Value, draft: &str) -> Option<Value> {
    thread_object_checked(st,hub,thread,params,draft).ok()
}

/// Mob.order: a buy thread's Order card, from its open asks, the quote on its way and the quote the hub keeps; null for any other thread.
pub(crate) fn order_json(st: &State, thread: &str, running: bool) -> Value {
    if st.settings.get(&format!("buy.{thread}")).map_or(true, |v| v.is_empty()) { return Value::Null }
    let mine = || st.ask_data.iter().filter(|a| a.1 == thread);
    let (asked, files) = (mine().any(|a| a.3.starts_with("order_ask")), mine().any(|a| a.3 == "order_quote"));
    let waiting = st.settings.get(&format!("order.wait.{thread}")).map_or(false, |v| !v.is_empty());
    let name = st.threads.get(thread).and_then(|t| st.projects.get(&t.project)).map_or("", |p| p.title.as_str());
    let quote = st.settings.get(&format!("order.quote.{thread}")).map_or("", String::as_str);
    let design_fp = if !files && !waiting && crate::settings::order::quote_needs_fingerprint(quote) {
        let root = super::viewer::root_of(st, thread);
        if root.is_empty() { String::new() } else {
            let droot = crate::files::kicad::canonical::design_root(&root);
            crate::settings::order::cached_fingerprint(std::path::Path::new(&droot))
        }
    } else { String::new() };
    let card = crate::settings::order::card(name, asked, files, waiting, running, quote, &design_fp);
    crate::settings::order::with_specs(card, st.settings.get(&format!("order.specs.{thread}")).map_or("", String::as_str))
}
/// Mob.needs.q: a buy thread's question: its choices as buttons (the earlier answer sent without its mark), a box whose text goes as `pre` and the text, and Skip.
fn needs_json(id: &str, kind: &str, tool: &str, detail: &str, options: &str, off: &str) -> Value {
    // the list of what would be ordered: every item a tick (a tap flips it: the hub draws the card again), Continue orders what is ticked, and the box
    // adds parts of the project (its text goes with the ticked list)
    if tool == crate::settings::order::PICK_TOOL {
        let offs = crate::settings::order::pick_off(off);
        let mut chips: Vec<Value> = options.split('\n').map(str::trim).filter(|l| !l.is_empty()).enumerate().map(|(i, l)| { let on = !offs.contains(&i);
            json!({"label": format!("{} {l}", if on { "\u{2713}" } else { "\u{2717}" }), "value": format!("{id}|toggle:{i}"), "primary": false, "on": on}) }).collect();
        chips.push(json!({"label": "Continue", "value": format!("{id}|go"), "primary": true}));
        return json!({"id": id, "kind": kind, "needs": true, "head": "Backplane needs", "detail": detail, "blocks": [], "typed": false, "pre": format!("{id}|"), "placeholder": "More parts of the project (optional)",
            "go": "Add and continue", "skip": Value::Null, "buttons": chips, "pick": true})
    }
    let typed = tool == "order_ask.typed";
    let chips: Vec<Value> = options.split('\n').map(str::trim).filter(|l| !l.is_empty()).enumerate().map(|(i, l)| json!({"label": l, "value": format!("{id}|{}", crate::settings::order::ask_value(l)), "primary": i == 0 && !typed})).collect();
    json!({"id": id, "kind": kind, "needs": true, "head": "Backplane needs", "detail": detail, "blocks": [], "typed": typed, "pre": format!("{id}|"), "placeholder": if typed { "Type it here" } else { "Or type an answer" },
        "go": "Continue", "skip": {"label": "Skip", "value": format!("{id}|"), "primary": false}, "buttons": chips})
}
/// Mob.asks / Mob.ask.std: the thread's open asks (newest first) as cards with their buttons (English). A buy thread's are "Backplane needs" cards (Mob.needs); a browser task's has its own card: not drawn here.
fn asks_json(st: &State, thread: &str, draft: &str) -> Result<Vec<Value>, &'static str> {
    let _ = st.lean;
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
                let mut buttons: Vec<Value> = if spec.multi {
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
                if buttons.is_empty() && !spec.other {
                    buttons.push(btn("Dismiss", format!("{id}|"), false));
                }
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
                    v.push(if draft.trim().is_empty() { btn("Dismiss", format!("{id}|"), false) } else { btn("Answer with draft", format!("{id}|{}", draft.trim()), true) }); v }
                "send" => vec![btn("Send", format!("{id}|accept"), true), btn("Not now", format!("{id}|decline"), false)],
                _ => vec![btn("Allow", format!("{id}|accept"), true), btn("Allow for session", format!("{id}|session"), false), btn("Deny", format!("{id}|decline"), false)],
            } };
        let files = buying && tool == "order_quote"; // Mob.needs.files: the files' approval keeps its buttons with the needs head
        let head = if files { format!("Backplane needs · {head}") } else { head };
        let mut card = json!({"id": id, "kind": kind, "head": head, "detail": if kind == "plan" { String::new() } else { detail.clone() },
            "blocks": if kind == "plan" { md_blocks(detail) } else { vec![] }, "buttons": buttons});
        if kind == "plan" { card["revise"] = json!(true); card["revisePre"] = json!(format!("{id}|revise:")); card["raw"] = json!(detail); }
        if files { card["needs"] = json!(true) }
        // a settings proposal: the dialog's own picture (gpui screens/proposal_modal.rs), each setting as current → proposed, and whether any moved since
        if tool == crate::settings::proposal::TOOL {
            let from = st.threads.get(thread).map(|t| t.title.clone()).unwrap_or_default();
            if let Some(p) = crate::settings::proposal::card_of(options, &from, &|k| st.settings.get(k).cloned()) { card["proposal"] = p; card["head"] = json!("Suggested settings"); }
        }
        out.push(card);
    }
    Ok(out)
}

pub fn thread_object_checked(st: &State, hub: &str, thread: &str, params: &Value, draft: &str) -> Result<Value,&'static str> {
    thread_object_checked_with_session(st, hub, thread, params, &params["session"], draft)
}
pub fn thread_object_checked_with_session(st: &State, hub: &str, thread: &str, params: &Value, session: &Value, draft: &str) -> Result<Value,&'static str> {
    thread_object_checked_with_session_and_info(st, hub, thread, params, session, &params["hubInfo"], draft)
}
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
    fn matches_prefix_context(&self, key: &TimelineCacheKey) -> bool {
        key.thread == self.thread
            && key.hub == self.hub
            && key.fold_boundary.as_deref() == self.fold_boundary
            && key.think_on == self.think_on
            && key.bot == self.bot
            && key.running == self.running
            && key.waiting == self.waiting
            && key.end == self.end
            && key.now_day == self.now_day
            && key.ack_all_at == self.ack_all_at
            && key.unbound == self.unbound
            && key.unread == self.unread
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
    pub fn base_only(base_id: u64, base: std::sync::Arc<Value>) -> Self {
        Self::with_tail(base_id, base, Vec::new())
    }
    pub fn with_tail(base_id: u64, base: std::sync::Arc<Value>, tail: Vec<std::sync::Arc<Value>>) -> Self {
        Self { base_id, base: std::sync::Arc::new(std::sync::Arc::unwrap_or_clone(base).into()), tail }
    }
    pub fn base_hot(&self) -> crate::retained::PackedRef<'_> { self.base.get_hot() }
    pub fn materialize(&self) -> Value { self.materialize_cow().into_owned() }
    pub fn materialize_cow(&self) -> std::borrow::Cow<'_, Value> {
        let mut base = self.base.get();
        if !self.tail.is_empty() {
            let rows = base.to_mut().as_array_mut().expect("timeline base array");
            rows.extend(self.tail.iter().map(|v| (**v).clone()));
        }
        base
    }
}

fn working_entry_for(thread: &str) -> Value {
    static WORKING_BLOCKS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| Value::Array(md_blocks("Working")));
    json!({"id": format!("@working:{thread}"), "kind": "assistant", "text": "Working", "blocks": WORKING_BLOCKS.clone(), "images": [], "stamp": ""})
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

struct CachedTimeline {
    key: TimelineCacheKey,
    entries_id: u64,
    entries: std::sync::Arc<crate::retained::Packed>,
    prefix_fp: Option<(usize, u64, u64)>,
    tail_entries: Vec<std::sync::Arc<Value>>,
    bytes: usize,
    push_summary: Option<Value>,
    why: String,
    newest_id: Option<String>,
    watched_settings: Vec<(String, String)>,
    watched_titles: Vec<(String, String)>,
    watched_projects: Vec<super::mailpush::ProjectWatch>,
    has_refs: bool,
    ref_rev: u64,
    watched_linkable_ver: Option<u64>,
    watched_skills_ver: Option<u64>,
    watched_rel_ver: Option<u64>,
    watched_mimg_ver: Option<u64>,
    watched_rel_hrefs: Vec<String>,
    last_rel_poke: std::sync::Mutex<std::time::Instant>,
    has_timed_io: bool,
    built_at: std::time::Instant,
}

const TIMELINE_CACHE_CAP: usize = 96;
const TIMELINE_PACKED_BYTES: usize = 1536 << 10;
const TIMELINE_IO_TTL: std::time::Duration = std::time::Duration::from_secs(30);

presenter_cache!(timeline_cache: Vec<std::sync::Arc<CachedTimeline>> = Vec::with_capacity(TIMELINE_CACHE_CAP));

fn cached_timeline_valid(e: &CachedTimeline, cur_rel_ver: u64, st: &State, projects: &super::mailpush::Projects) -> bool {
    if e.has_timed_io && e.built_at.elapsed() >= TIMELINE_IO_TTL { return false; }
    if e.watched_rel_ver.is_some_and(|v| v != cur_rel_ver) { return false; }
    if e.watched_mimg_ver.is_some_and(|v| v != crate::files::mimg::paths_version()) { return false; }
    if e.watched_linkable_ver.is_some_and(|v| v != crate::files::share::linkable_version()) { return false; }
    if e.watched_skills_ver.is_some_and(|v| v != crate::agents::skills::popup_cache_gen()) { return false; }
    if e.has_refs && e.ref_rev != st.ref_rev { return false; }
    if !e.watched_projects.iter().all(|w| projects.unchanged(w)) { return false; }
    for (sk, sv) in &e.watched_settings {
        if st.settings.get(sk).map(String::as_str).unwrap_or("") != sv.as_str() {
            return false;
        }
    }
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
    let idx = guard.iter().position(|e| {
        lookup.matches(&e.key) && cached_timeline_valid(e, cur_rel_ver, st, projects)
    })?;
    let hit = std::sync::Arc::clone(&guard[idx]);
    let last = guard.len() - 1;
    if idx != last {
        let item = guard.remove(idx);
        guard.push(item);
    }
    drop(guard);
    if hit.watched_rel_ver.is_some() && !hit.watched_rel_hrefs.is_empty() {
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
            md::links::poke_rel_cache(&hit.key.rel_roots, &hit.watched_rel_hrefs);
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

/// Find the last plain user-message boundary `u` (`2 <= u < es.len()`) where `es[..u]` is
/// 100% independent of any changes in `es[u..]` (streaming updates, new tool calls, new replies),
/// so `TimelineCache` misses can reuse `es[..u]`'s packed base array in O(1).
fn find_prefix_split(es: &[Ent], running: bool, waiting: bool) -> Option<usize> {
    if es.len() < 4 { return None; }
    // Ensure every assistant reply in `es` is within the newest 30 (`newest_replies`).
    if es.iter().filter(|e| e.msg && e.role == "assistant").count() > 30 { return None; }
    // Skip split when push cards are present so `mailpush::fold_bursts` / `push_summary` run over the whole page.
    if es.iter().any(|e| e.msg && !e.id.starts_with("@live:") && super::mailpush::card(&e.id, &e.akind, &e.text, e.at).is_some()) {
        return None;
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
    // A warning in `es[u..]` could dedup against an identical warning in `es[..u]` via `Noise`.
    if es[u..].iter().any(|e| !e.msg && e.role == "warn") { return None; }
    // If waiting && !running, `waits` attaches to the newest assistant reply; require one in `es[u..]`.
    if waiting && !running && !es[u..].iter().any(|e| e.msg && e.role == "assistant" && !hub_note(e)) {
        return None;
    }
    // If running and `es[u..]` has only user messages, a tool fold in `es[..u]` could have `live = true`.
    if running && es[u..].iter().all(|e| e.msg && e.role == "user") && es[..u].iter().any(tool) {
        return None;
    }
    Some(u)
}

fn timeline_cache_put(entry: std::sync::Arc<CachedTimeline>) {
    let mut guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|e| e.key != entry.key);
    if entry.bytes > TIMELINE_PACKED_BYTES { return; }
    let mut total = entry.bytes + guard.iter().map(|e| e.bytes).sum::<usize>();
    while guard.len() >= TIMELINE_CACHE_CAP || total > TIMELINE_PACKED_BYTES {
        total -= guard.remove(0).bytes;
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

presenter_cache!(processed_blocks_cache: ProcessedBlocksCache = ProcessedBlocksCache::default());

/// Release the hot-decoded `ProcessedBlocksCache` tier (called by `crate::retained::release_buffers()`
/// / `trim_when_idle()`), keeping the compact cold byte tier intact.
pub(crate) fn release_hot_processed_blocks() {
    let old = {
        let mut g = processed_blocks_cache().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut g.hot)
    };
    drop(old);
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

/// Non-blocking counterpart to `warm_cached_page_linkable_if_loaded`: schedules a single background
/// task for any uncached message rows in the already-loaded `CACHED_PAGE_JSON` and calls `on_changed`
/// when any newly resolved message contains linkable files.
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

/// Pre-warm `files::share::linkable` for the currently bound `CACHED_PAGE_JSON` if it is already
/// decoded in memory (never triggering lazy decompression on a `TimelineCache` hit).
pub(crate) fn warm_cached_page_linkable_if_loaded(thread: &str) {
    let loaded = CACHED_PAGE_JSON.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|s| s.thread_matches(thread))
            .and_then(|s| s.try_loaded())
    });
    if let Some(pj) = loaded {
        if let Some(rows) = pj.get("rows").and_then(Value::as_array) {
            crate::files::share::warm_linkable_page_rows(rows);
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
    pub(crate) fn set(page: Option<std::sync::Arc<Value>>) -> Self {
        Self::set_source(page.map(CachedPageSource::from_arc))
    }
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

#[cfg(test)]
pub(crate) fn clear_timeline_cache_for_test() {
    if let Ok(mut guard) = timeline_cache().lock() {
        guard.clear();
    }
    if let Ok(mut guard) = processed_blocks_cache().lock() {
        *guard = Default::default();
    }
}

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
    let subs = super::panels::subs_at(st, thread, &params["subLog"], now_ms / 1000);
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
    let unbound = bot || is_chat || t.project == crate::sidebar::SCRATCH || t.project.is_empty() || st.runs.contains_key(thread);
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

    // Only posted messages belong in the history. While a turn runs, append
    // the same Working indicator on cache hits, misses and deferred views.
    let timeline = |cached: &CachedTimeline| {
        let mut tail = Vec::with_capacity(cached.tail_entries.len() + usize::from(running));
        tail.extend(cached.tail_entries.iter().cloned());
        if running { tail.push(std::sync::Arc::new(working_entry_for(thread))); }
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
        let es = page_ents(&rows_slice[..page_size], thread).ok_or("row.malformed-or-foreign")?;
        if let Some(reason)=es.iter().find_map(row_refusal) { return Err(reason) }
        let newest_id = es.last().map(|e| e.id.clone()); // U.Hold.newest over the whole page (a hidden thought included)
        let es: Vec<Ent> = es.into_iter().filter(|e| think_on || !(!e.msg && e.role == "thinking")).collect();
        let backend = if bot { backend_replies_for_page(&rows_slice[page_size..], thread, &es, page["backendBefore"] == true) } else { Default::default() };
        let es: Vec<Ent> = es.into_iter().filter(|e| !(bot && e.msg && (bot_private(&e.id, &e.role, &e.text) || backend.contains(&e.id)))).collect();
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
        if !es.iter().all(plain) { return Err("rows.unsupported") }
        es.retain(|e| !step_base(e));
        dedup_ids(&mut es);
        let repo_h = {
            let (a, b) = hash_bytes_128(repo.as_bytes());
            a ^ b.rotate_left(17)
        };
        let mut rel_roots_h: u64 = 0xcbf2_9ce4_8422_2325;
        for r in &rel_roots {
            let (a, b) = hash_bytes_128(r.as_bytes());
            rel_roots_h = (rel_roots_h.rotate_left(7) ^ a ^ b.rotate_left(13)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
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
        let mut watched_titles: Vec<(String, String)> = Vec::new();
        let mut watched_projects: Vec<super::mailpush::ProjectWatch> = Vec::new();
        let mut has_timed_io = false;
        let mut has_refs = false;
        let mut has_skill_word = false;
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
                        *e = crate::agents::halt::entry(&id, e["text"].as_str().unwrap_or(""), &c);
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
                if e["kind"] == "user" {
                    let text = e["text"].as_str().unwrap_or("").to_string();
                    let mut refs = if crate::session::composer::mention::has_ref_sigil(&text) {
                        has_refs = true;
                        let resolved = ref_idx.get_or_insert_with(|| crate::session::composer::mention::RefIndex::new(st)).refs_in(hub, &text);
                        if crate::session::composer::mention::has_external_ref_candidate(&text)
                            || resolved.iter().any(|r| matches!(r["kind"].as_str(), Some("machine" | "model")))
                        {
                            has_timed_io = true;
                        }
                        resolved
                    } else { vec![] };
                    if crate::session::composer::mention::has_skill_word(&text) {
                        has_refs = true;
                        has_timed_io = true;
                        has_skill_word = true;
                        refs.extend(crate::session::composer::mention::skill_refs(skill_scope.get_or_insert_with(|| crate::session::composer::mention::skill_scope(st, thread)), &text));
                    }
                    if !refs.is_empty() { e["refs"] = Value::Array(refs); }
                }
            }
        };
        // Signal.why: the first error of the thread's last turn (newest first, stopping at the person's message), at most 400 characters
        let why: String = es.iter().rev().take_while(|e| !(e.msg && e.role == "user")).find(|e| !e.msg && e.role == "error").map(|e| e.text.trim().chars().take(400).collect()).unwrap_or_default();
        let split_u = cache_lookup.as_ref().and_then(|_| find_prefix_split(&es, running, waiting));
        if let (Some(lookup), Some(u)) = (cache_lookup.as_ref(), split_u) {
            let pfp = fingerprint_ents(&es[..u]);
            let mut tail_ents = entries_w_with_blocks_deduped(&es[u..], fold_boundary, running, waiting, unread, &fold_open_fn, now_ms, zone.as_ref(), &mark, end, &render_blocks).ok_or("rows.unsupported")?;
            post_process(&mut tail_ents);
            let (entries_id, entries_arc, prev_opt) = if let Some(prev) = timeline_cache_get_prefix(lookup, pfp, st, projects) {
                (prev.entries_id, std::sync::Arc::clone(&prev.entries), Some(prev))
            } else {
                let mut prefix_ents = entries_w_with_blocks_deduped(&es[..u], fold_boundary, running, waiting, unread, &fold_open_fn, now_ms, zone.as_ref(), &mark, end, &render_blocks).ok_or("rows.unsupported")?;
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
                watched_titles.extend(prev.watched_titles.iter().cloned());
                has_refs |= prev.has_refs;
                has_timed_io |= prev.has_timed_io;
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
            watched_titles.sort_unstable();
            watched_titles.dedup();
            rel_hrefs.sort_unstable();
            rel_hrefs.dedup();
            let tail_bytes: usize = tail_ents.iter().map(|v| crate::json_budget::weight(v)).sum();
            let tail_arcs: Vec<std::sync::Arc<Value>> = tail_ents.into_iter().map(std::sync::Arc::new).collect();
            let key = cache_lookup.unwrap().into_owned();
            let now = std::time::Instant::now();
            let cached = std::sync::Arc::new(CachedTimeline {
                key,
                entries_id,
                bytes: entries_arc.bytes().saturating_add(tail_bytes),
                entries: entries_arc,
                prefix_fp: Some(pfp),
                tail_entries: tail_arcs,
                push_summary: None,
                why: why.clone(),
                newest_id: newest_id.clone(),
                watched_settings: ws,
                watched_titles,
                watched_projects,
                has_refs,
                ref_rev: st.ref_rev,
                watched_linkable_ver,
                watched_skills_ver,
                watched_rel_ver: rel_ver_out,
                watched_mimg_ver,
                watched_rel_hrefs: rel_hrefs,
                last_rel_poke: std::sync::Mutex::new(now),
                has_timed_io,
                built_at: now,
            });
            timeline_cache_put(std::sync::Arc::clone(&cached));
            let (ev, de) = timeline(&cached);
            (ev, de, None, why, newest_id)
        } else {
            let mut entries = entries_w_with_blocks_deduped(&es, fold_boundary, running, waiting, unread, &fold_open_fn, now_ms, zone.as_ref(), &mark, end, &render_blocks).ok_or("rows.unsupported")?;
            let is_id_acked = |id: &str| {
                let v = record_setting(super::mailpush::ack_key(id));
                !v.is_empty() && v != "0"
            };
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
                watched_titles.sort_unstable();
                watched_titles.dedup();
                let mut rel_hrefs = watched_rel_hrefs.into_inner();
                rel_hrefs.sort_unstable();
                rel_hrefs.dedup();
                let entries_id = next_timeline_id();
                let entries_arc = std::sync::Arc::new(crate::retained::Packed::timeline(entries));
                let now = std::time::Instant::now();
                let cached = std::sync::Arc::new(CachedTimeline {
                    key,
                    entries_id,
                    bytes: entries_arc.bytes(),
                    entries: entries_arc,
                    prefix_fp: None,
                    tail_entries: Vec::new(),
                    push_summary: push_summary.clone(),
                    why: why.clone(),
                    newest_id: newest_id.clone(),
                    watched_settings: ws,
                    watched_titles,
                    watched_projects,
                    has_refs,
                    ref_rev: st.ref_rev,
                    watched_linkable_ver,
                    watched_skills_ver,
                    watched_rel_ver: watched_rel_ver.get(),
                    watched_mimg_ver,
                    watched_rel_hrefs: rel_hrefs,
                    last_rel_poke: std::sync::Mutex::new(now),
                    has_timed_io,
                    built_at: now,
                });
                timeline_cache_put(std::sync::Arc::clone(&cached));
                let (ev, de) = timeline(&cached);
                (ev, de, push_summary, why, newest_id)
            } else {
                // Mob.pending: a thread that works shows the agent's "Working" row after its last entry
                if running {
                    entries.push(working_entry_for(thread));
                }
                (Value::Array(entries), None, push_summary, why, newest_id)
            }
        }
    };
    let (state_keys, deferred_picker_agents) = super::keys::keys_with_defer(st, thread, now_ms / 1000, &why, models_text, zone.as_ref(), defer_picker_agents).ok_or_else(||state_keys_refusal(st,thread))?;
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
    o.insert("viewer".into(), viewer);
    o.insert("diff".into(), crate::session::pages::diff_json(session, thread));
    o.insert("id".into(), json!(format!("{hub}|{thread}")));
    if let Some(ps) = push_summary { o.insert("pushSummary".into(), ps); }
    o.insert("title".into(), json!(t.title));
    // the header's crumb names the project (and opens its page): its raw id and title
    o.insert("project".into(), json!({"id": t.project, "title": if is_chat { crate::sidebar::CHATS_TITLE } else { st.projects.get(&t.project).map(|p| p.title.as_str()).unwrap_or("") }}));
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
    // the composer's four keys: the draft, the send button and its action, the popup rows (parity-session's session::composer; ours are the `$ @ > % #` & rows, not ported:
    // a mention being typed shows no popup — see docs/slim-thread-known-missing.md). Another interface language is the helper's (None).
    let lang = st.settings.get("lang").map(String::as_str).unwrap_or("");
    // Mob.chip: the attachments waiting in `@att:<thread>` and the file still uploading in `@att.up:<thread>`
    let drafts_obj = session.get("drafts").and_then(Value::as_object).filter(|m| !m.is_empty());
    let atts = if let Some(dm) = drafts_obj {
        crate::session::composer::att_paths(dm.get(&format!("@att:{thread}")).and_then(Value::as_str).unwrap_or(""))
    } else {
        Vec::new()
    };
    o.insert("attaching".into(), Value::Array(atts.iter().map(|p| chip(p)).collect()));
    // Rpl: the message being replied to, shown over the composer
    let rid = drafts_obj.and_then(|dm| dm.get(&format!("@reply:{thread}")).and_then(Value::as_str)).unwrap_or("");
    o.insert("replying".into(), if rid.is_empty() { Value::Null } else { json!({"id": rid, "text": drafts_obj.and_then(|dm| dm.get(&format!("@reply.q:{thread}")).and_then(Value::as_str)).unwrap_or("")}) });
    o.insert("uploading".into(), json!(drafts_obj.and_then(|dm| dm.get(&format!("@att.up:{thread}")).and_then(Value::as_str)).unwrap_or("")));
    // the side question over the composer, the masked box, and the words a client must not draw as a message (Draft.preview)
    o.insert("btw".into(), crate::session::composer::btw_json(session, thread));
    o.insert("secretBox".into(), crate::session::composer::secret_box(session, thread, &t.title, &secret_asks(st)));
    o.insert("commands".into(), crate::session::composer::words());
    // the reference popup (`@bot >thread %project #room`), from this hub's own state at the composer caret
    let caret = crate::session::composer::caret_of(session, thread, draft);
    let refs = Value::Array(crate::session::composer::mention::rows_at(st, thread, draft, caret));
    let mut c = crate::session::composer::fields_at(draft, caret, running, !atts.is_empty(), t.provider == "claude", &refs, lang).ok_or("composer.language")?;
    for (k, v) in state_keys { o.insert(k, v); }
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
    if !is_chat { if let Some(b) = super::ready::header(st, thread, session) { if let Some(t) = o.get_mut("tools").and_then(Value::as_array_mut) { t.insert(0, b) } } }
    for k in ["draft", "skills", "send", "sendAct"] {
        let v = c.as_object_mut().and_then(|m| m.remove(k)).unwrap_or(Value::Null);
        o.insert(k.into(), v);
    }
    // the draft's reference words (`@bot >thread %project #room &model ~machine $skill`), as a sent message's `refs`: the composer draws each as a pill in the word's place; no key for a draft with none
    { let mut refs = if crate::session::composer::mention::has_ref_word(draft) { ref_idx.get_or_insert_with(|| crate::session::composer::mention::RefIndex::new(st)).refs_in(hub, draft) } else { vec![] };
      if crate::session::composer::mention::has_skill_word(draft) { refs.extend(crate::session::composer::mention::skill_refs(skill_scope.get_or_insert_with(|| crate::session::composer::mention::skill_scope(st, thread)), draft)); }
      if !refs.is_empty() { o.insert("draftRefs".into(), Value::Array(refs)); } }
    Ok((Value::Object(o), deferred_picker_agents, deferred_entries, deferred_viewer_mech))
}

#[cfg(test)]
mod tests {
    // the kept blocks are the rendered ones, a text still drawn outlives the turnover, and what is kept stays bounded (count and bytes)
    #[test] fn kept_markdown_blocks_are_the_rendered_ones_and_bounded() {
        use super::{md_blocks, md_fresh, Blocks};
        let t = "# Title\n\nSome **bold** text and `code`.\n\n- a\n- b\n\n```rust\nfn x() {}\n```\n";
        assert_eq!(md_blocks(t), md_fresh(t)); assert_eq!(md_blocks(t), md_fresh(t), "the kept copy");
        assert_ne!(Blocks::key("a b"), Blocks::key("b a"));
        let mut b = Blocks::default(); b.put(Blocks::key("kept"), 4, &md_fresh("kept"));
        for i in 0..Blocks::MAX * 5 {
            let x = format!("text {i}"); b.put(Blocks::key(&x), x.len(), &md_fresh(&x));
            assert!(b.len() <= Blocks::MAX * 2, "{} kept", b.len());
            if i % 100 == 0 { assert_eq!(b.get(Blocks::key("kept")), Some(md_fresh("kept")), "drawn again every 100 texts: still kept at {i}"); }
        }
        assert!(b.get(Blocks::key("text 0")).is_none(), "a text not drawn since is dropped");
        let big = "x".repeat(Blocks::MAX_BYTES / 2 + 1); let mut b = Blocks::default();
        for i in 0..6 { let x = format!("{i}{big}"); b.put(Blocks::key(&x), x.len(), &[]); assert!(b.len() <= 2, "two generations of one big text each"); }
    }
    #[test]
    fn markdown_admission_charges_expanded_nodes() {
        let mut cache = Blocks::default();
        let nodes = vec![json!({"kind":"text","text":"x"}); 4096];
        let key = Blocks::key("x");
        cache.put(key, 1, &md_fresh("x"));
        assert!(cache.get(key).is_some());
        cache.put(key, 1, &nodes);
        assert!(cache.get(key).is_none());
        assert_eq!(cache.len(), 0);
    }
    #[test]
    fn processed_blocks_hot_tier_hits_and_clears_on_release_buffers() {
        clear_timeline_cache_for_test();
        let text = "## Heading\n\nSome **bold** text and `code` for hot-tier verification.";
        let filter_calls = std::cell::Cell::new(0usize);
        let filter = |_b: &mut Vec<Value>| -> (Option<u64>, Vec<String>) {
            filter_calls.set(filter_calls.get() + 1);
            (None, Vec::new())
        };
        let (b1, ver1, _) = processed_blocks(text, false, "", 0, true, 0, &filter);
        assert!(ver1.is_none());
        assert_eq!(filter_calls.get(), 1);
        {
            let g = processed_blocks_cache().lock().unwrap();
            assert_eq!(g.hot.len(), 1, "miss must populate hot tier");
            assert_eq!(g.cold.len(), 1, "miss must populate cold byte tier");
        }
        // Second call hits hot tier directly without re-running markdown/filter
        let (b2, ver2, _) = processed_blocks(text, false, "", 0, true, 0, &filter);
        assert_eq!(b1, b2);
        assert_eq!(ver1, ver2);
        assert_eq!(filter_calls.get(), 1);

        // release_buffers() clears hot tier while preserving compact cold tier
        crate::retained::release_buffers();
        {
            let g = processed_blocks_cache().lock().unwrap();
            assert_eq!(g.hot.len(), 0, "release_buffers() must clear hot tier");
            assert_eq!(g.cold.len(), 1, "release_buffers() must keep cold byte tier");
        }

        // Third call decodes from cold tier and promotes back to hot tier without re-running filter
        let (b3, ver3, _) = processed_blocks(text, false, "", 0, true, 0, &filter);
        assert_eq!(b1, b3);
        assert_eq!(ver1, ver3);
        assert_eq!(filter_calls.get(), 1);
        {
            let g = processed_blocks_cache().lock().unwrap();
            assert_eq!(g.hot.len(), 1, "cold hit must promote back into hot tier");
        }
    }
    #[test] fn a_handoff_is_a_card_and_its_message_is_the_agents() {
        let card = json!({"from":"t1","title":"First","note":"n","summary":"Routing.","refs":[{"kind":"thread","label":"First","url":"backplane://thread/t1","thread":"t1"}]});
        let e = Ent { id: "k1".into(), msg: false, role: HANDOFF_TONE.into(), akind: HANDOFF_TONE.into(), text: card.to_string(), at: 1 };
        let a = plain_act(&e); assert_eq!((a["kind"].as_str(), a["text"].as_str(), a["from"].as_str(), a["title"].as_str(), a["note"].as_str()), (Some("handoff"), Some("Routing."), Some("t1"), Some("First"), Some("n")), "{a}"); assert_eq!(a["refs"], card["refs"]);
        let plain = Ent { text: "not json".into(), ..e.clone() }; assert_eq!(plain_act(&plain)["kind"], "act", "an activity of that tone that is no card is a plain row");
        assert!(agent_only("user", &format!("{HANDOFF_HEAD}\"First\" (t1).")) && !agent_only("user", "hello") && !agent_only("assistant", HANDOFF_HEAD));
    }

    /// The phones fold a run themselves from what the data API sends (mobile DataFold.swift / DataFold.kt): the same table holds all three to these words.
    #[test] fn the_fold_label_table_the_phones_share() {
        let v: Value = serde_json::from_str(include_str!("../../../../test/mobile/fold_labels.json")).unwrap();
        for c in v.as_array().unwrap() {
            let run: Vec<Ent> = c["rows"].as_array().unwrap().iter().map(|r| Ent { id: "a".into(), msg: false, role: if r["thought"] == true { THINK.into() } else if r["step"] == true { "step".into() } else { "tool".into() }, akind: r["akind"].as_str().unwrap().into(), text: r["text"].as_str().unwrap().into(), at: 1 }).collect();
            for (e, r) in run.iter().zip(c["rows"].as_array().unwrap()) { if !is_step(e) { assert_eq!(shown_name(&e.akind), r["name"].as_str().unwrap()); } }
            assert_eq!(label(&run, c["live"] == true), c["label"].as_str().unwrap());
        }
    }

    use super::*;
    /// The recorded helper replies predate s04 (a reply inside a turn keeps its time for hover) and s03 (the running call marked): put those back as the helper drew them.
    fn as_helper(v: &Value) -> Value {
        let mut v = v.clone();
        if let Some(viewer) = v.get_mut("viewer").and_then(Value::as_object_mut) { assert_eq!(viewer.remove("mode").unwrap()["want"], "viewer"); assert!(viewer.get("tiled").is_none()); viewer.remove("runtime"); viewer.remove("rail"); viewer.remove("has"); viewer.remove("layout"); viewer.remove("tiles"); viewer.remove("showToken"); }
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
        v
    }
    fn fixture() -> Value { serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-pair.json")).unwrap()).unwrap() }
    #[test] fn the_entries_of_a_plain_page_are_the_helpers() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let es = ents(p["params"]["page"]["rows"].as_array().unwrap(), th).unwrap();
        let got = entries(&es, false, &|_| false, p["params"]["now"].as_u64().unwrap(), Some(&Rule::utc()), &|_| 0, 0).unwrap();
        let want = p["out"]["shown"]["thread"]["entries"].as_array().unwrap();
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(want) { assert_eq!(&as_helper(&json!([g]))[0], w); }
    }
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
    // a thread that sent messages into other threads still opens: those rows are left out of its page
    #[test] fn rows_this_thread_sent_elsewhere_are_left_out_not_refused() {
        let rows = json!([["9", "9", "t:t:1", "u", "t", "msg", "user", "", "to u", "9"], ["8", "8", "m1", "t", "", "msg", "user", "", "hi", "8"]]);
        let es = ents(rows.as_array().unwrap(), "t").unwrap(); assert_eq!(es.len(), 1); assert_eq!(es[0].id, "m1");
    }
    #[test] fn a_message_another_thread_sent_here_is_shown() {
        let rows = json!([["9", "9", "t:h:m1", "t", "h", "msg", "user", "", "from the helper", "9"]]);
        let es = ents(rows.as_array().unwrap(), "t").unwrap(); assert_eq!(es.len(), 1); assert_eq!(es[0].text, "from the helper");
    }
    #[test] fn rows_may_carry_numbers_or_strings() {
        let a = json!([["5", "5", "m1", "t", "", "msg", "user", "", "hi", "9"]]); let b = json!([[5, 5, "m1", "t", "", "msg", "user", "", "hi", 9]]);
        assert_eq!(ents(a.as_array().unwrap(), "t").unwrap()[0].at, ents(b.as_array().unwrap(), "t").unwrap()[0].at);
    }
    #[test] fn the_persons_zone_sets_the_stamps_and_an_unknown_one_reads_as_utc() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let log = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap();
        let with = |kv: &[(&str, &str)]| { let mut st = State::new(); for l in log.lines() { st.apply_line(l); } for (k, v) in kv { st.apply_line(&format!(r#"{{"$":"SettingSet","key":"{k}","value":"{v}","at":1}}"#)); } st };
        let stamp = |st: &State| thread_object(st, "h", th, &p["params"], "").unwrap()["entries"][0]["stamp"].as_str().unwrap().to_string();
        let utc = stamp(&with(&[]));
        assert_eq!(utc, "Tue 14 Nov 22:51");
        assert_eq!(stamp(&with(&[("tz.machine", "Etc/UTC")])), utc);
        let ny = with(&[("tz.machine", "America/New_York"), ("tz.rule.America/New_York", "EST5EDT,M3.2.0,M11.1.0")]);
        assert_eq!(stamp(&ny), "Tue 14 Nov 17:51", "November: EST, five hours behind");
        assert_eq!(stamp(&with(&[("person.tz", "Europe/Helsinki"), ("tz.rule.Europe/Helsinki", "EET-2EEST,M3.5.0/3,M10.5.0/4"), ("tz.machine", "America/New_York")])), "Tue 14 Nov 00:51".replace("Tue 14", "Wed 15"), "person.tz wins over the machine's");
        assert_eq!(stamp(&with(&[("person.tz", "Mars/Olympus")])), utc, "a zone with no rule reads as UTC (Sched.person.k)");
    }
    #[test] fn the_drafts_composer_keys_come_from_session_composer() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let mut st = State::new();
        for l in std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap().lines() { st.apply_line(l); }
        let o = thread_object(&st, "h", th, &p["params"], "hello").unwrap();
        assert_eq!((o["draft"].as_str(), o["send"].as_str(), o["sendAct"].as_str(), o["skills"].as_array().map(Vec::len)), (Some("hello"), Some("Send"), Some("send"), Some(0)));
        let o = thread_object(&st, "h", th, &p["params"], "/btw why").unwrap();
        assert_eq!(o["send"], "Ask");
        let o = thread_object(&st, "h", th, &p["params"], "/").unwrap();
        assert!(!o["skills"].as_array().unwrap().is_empty(), "a slash being typed lists the commands");
        let o = thread_object(&st, "h", th, &p["params"], "see @bob").unwrap();
        assert!(o["skills"].as_array().is_some(), "a mention being typed: the thread is still drawn");
        st.apply_line(r#"{"$":"SettingSet","key":"lang","value":"ja","at":1}"#);
        assert!(thread_object(&st, "h", th, &p["params"], "").is_none(), "another language is the helper's");
    }
    #[test] fn every_state_variant_of_a_thread_is_the_helpers() {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        let v: Value = serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-variants.json"))).unwrap();
        let log = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap();
        let mut checked = Vec::new();
        for (name, x) in v.as_object().unwrap() {
            let mut st = State::new(); for l in log.lines() { st.apply_line(l); } for e in x["extra"].as_array().unwrap() { st.apply(e); }
            // a variant whose events add rows brings its own page; one with open runs brings the session's info
            let mut params = p["params"].clone();
            if x.get("page").map_or(false, |g| !g.is_null()) { params["page"] = x["page"].clone(); }
            if let Some(info) = x.get("info").filter(|i| i.is_object()) { params["session"]["info"] = info.clone(); }
            let got = as_helper(&thread_object(&st, "h", th, &params, "").unwrap_or_else(|| panic!("{name} should be drawn")));
            let (diff, tail) = (x["diff"].as_object().unwrap(), x["tail"].as_array().unwrap());
            // a browser task's ask has a card of its own: here it draws as an ordinary card (a stated degrade); a buy thread's is 0.14's, key for key
            for (k, w) in diff { if name == "askbrowser" && matches!(k.as_str(), "asks" | "order") { continue } if k == "picker" { assert_eq!(&super::super::keys::as_helper(&got[k]), w, "{name}: picker"); continue } assert_eq!(got.get(k), Some(w), "{name}: {k}"); }
            let es = got["entries"].as_array().unwrap();
            assert_eq!(es.len() as u64, x["entries"].as_u64().unwrap(), "{name}: entries");
            assert_eq!(&es[es.len() - 2..], tail.as_slice(), "{name}: tail");
            if let Some(all) = x.get("all").and_then(Value::as_array) { assert_eq!(es, all.as_slice(), "{name}: every entry"); }
            checked.push(name.clone());
        }
        for n in ["base", "running", "completed", "failed", "interrupted", "pinned", "archived", "snoozed", "settledhand", "codex", "opus", "queued", "askapproval", "askinput", "askplan", "asksend", "stepchange", "stepbase", "stepfirst", "stepopen", "apierror", "apierror2", "restartcarry", "blankreply", "thought", "thoughton", "tonethink", "imagereply", "attached", "effort", "waitset", "filesmax", "permdefault", "stalled", "askbrowser", "askbuy"] { assert!(checked.iter().any(|c| c == n), "{n} not checked: {checked:?}"); }
    }
    fn m(id: &str, role: &str, text: &str, at: u64) -> Ent { Ent { id: id.into(), msg: true, role: role.into(), akind: String::new(), text: text.into(), at } }
    fn tl(id: &str, k: &str, x: &str, at: u64) -> Ent { Ent { id: id.into(), msg: false, role: "tool".into(), akind: k.into(), text: x.into(), at } }
    fn stamps(es: &[Ent], running: bool, waiting: bool) -> Vec<(String, String, String)> {
        entries_w(es, running, waiting, "", &|_| true, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap().iter().filter(|e| e["kind"] == "assistant" || e["kind"] == "user")
            .map(|e| (e["id"].as_str().unwrap().to_string(), e["stamp"].as_str().unwrap().to_string(), e["hover"].as_str().unwrap_or("").to_string())).collect()
    }
    // s04: a turn of several replies shows one time, its Finished stamp; the replies inside it keep theirs for hover; the person's message keeps its own
    #[test] fn one_time_per_turn_the_replies_inside_it_on_hover() {
        let es = [m("u", "user", "go", 1699999000), m("a1", "assistant", "looking", 1699999010), tl("t1", "Bash", "ls", 1699999011), m("a2", "assistant", "done", 1699999070)];
        let s = stamps(&es, false, false);
        assert_eq!(s[0].1, "21:56"); assert_eq!((s[1].1.as_str(), s[1].2.as_str()), ("", "21:56"));
        assert_eq!((s[2].1.as_str(), s[2].2.as_str()), ("Finished 21:57 · 1m 10s", ""));
        let s = stamps(&es[..2], true, false); assert_eq!(s[1].1, "21:56", "while the turn runs its newest reply keeps its time showing");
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
    // Nov 11: the person's reply to Bub sat 104 s between the hub taking it and Bub's agent logging it, and showed nowhere. A message on its way
    // in shows at the end, in time order, as the person's row with its "In reply to" chip; once logged it is its own row, not a second one.
    #[test] fn a_message_on_its_way_in_shows_at_the_end_with_its_reply_chip() {
        let quote = "All done:\n- **KiStack PR #14 is merged**"; let reply = format!("<in_reply_to msg=msg_A:0:aa chars={}>\n{quote}\n</in_reply_to>\n\nmake KiCad faster", quote.chars().count());
        let es = vec![m("u0", "user", "earlier", 1699999000), m("msg_A:0:aa", "assistant", "All done:\n- **KiStack PR #14 is merged**", 1699999010), m("msg_B:0:bb", "assistant", "MCP tab started", 1699999050)];
        let inc = json!([{"id": "c-1", "text": reply, "at": 1699999040}, {"id": "c-2", "text": "also MCP for agents", "at": 1699999041}]);
        let (es2, unread) = with_incoming(es.clone(), "", &inc);
        let out = entries_w(&es2, true, false, &unread, &|_| true, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap();
        let ids: Vec<&str> = out.iter().map(|e| e["id"].as_str().unwrap_or("")).collect();
        assert_eq!(&ids[ids.len() - 2..], ["c-1", "c-2"], "after the newest row, in the order sent: {ids:?}");
        let r = &out[out.len() - 2];
        assert_eq!((r["kind"].as_str(), r["replyTo"]["id"].as_str()), (Some("user"), Some("msg_A:0:aa")));
        assert_eq!(r["replyTo"]["quote"], "All done:"); assert!(r["text"].as_str().unwrap().starts_with("make KiCad faster"), "{r}");
        assert_eq!(r["unread"].as_bool(), Some(true), "not read yet while a turn runs");
        // the agent logged it: one row, the logged one
        let mut logged = es.clone(); logged.push(m("c-1", "user", &reply, 1699999060));
        let (es3, _) = with_incoming(logged, "", &inc);
        assert_eq!(es3.iter().filter(|e| e.id == "c-1").count(), 1); assert_eq!(es3.last().unwrap().id, "c-2");
    }
    // the turn ended but its subagents still work: the last reply waits, it is not Finished
    #[test] fn a_turn_whose_work_still_runs_says_waiting_not_finished() {
        let es = [m("u", "user", "go", 1699999000), m("a1", "assistant", "started two subagents", 1699999030)];
        assert_eq!(stamps(&es, false, true)[1].1, "Waiting since 21:57 · 30s");
        assert_eq!(stamps(&es, false, false)[1].1, "Finished 21:57 · 30s");
    }
    // W6: a buy thread's order notes (Paid, Ordered, Shipped) are Backplane's, not a turn's end: their time only, and the agent's last reply keeps its Finished
    #[test] fn an_order_note_carries_its_time_not_a_turn_footer() {
        let es = [m("u", "user", "buy it", 1699999000), m("a1", "assistant", "quote posted", 1699999020), m("o:r1:paid", "assistant", "**Paid.** Thank you.", 1699999090)];
        let s = stamps(&es, false, false);
        assert_eq!(s[1].1, "Finished 21:57 · 20s"); assert_eq!((s[2].1.as_str(), s[2].2.as_str()), ("21:58", ""));
        let wc = chip(r"C:\bp\home\kicad-comments\abcd1234-4.png");
        assert_eq!((wc["label"].as_str(), wc["image"].as_bool()), (Some("4.png"), Some(true)));
    }
    // r05: a follow-up the agent has not read yet says so while the turn runs, and reads as any other once it has (or the turn ended)
    #[test] fn a_follow_up_not_read_yet_says_so() {
        let es = [m("u", "user", "go", 1699999000), m("a1", "assistant", "working on it", 1699999010), m("u2", "user", "also check the vias", 1699999020)];
        let row = |running: bool, unread: &str| entries_w(&es, running, false, unread, &|_| true, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap().into_iter().find(|e| e["id"] == "u2").unwrap();
        let r = row(true, "u2"); assert_eq!((r["stamp"].as_str(), r["unread"].as_bool()), (Some("not read yet · 21:57"), Some(true)));
        assert!(row(true, "").get("unread").is_none() && row(false, "u2").get("unread").is_none(), "read, or the turn over: as any other");
        assert_eq!(row(true, "u")["stamp"], "21:57", "another id in the list is not this one");
    }
    // A thought inside the activity drawer keeps its own Markdown disclosure.
    #[test] fn a_thought_folds_and_opens_by_the_persons_choice() {
        let th = Ent { id: "th1".into(), msg: false, role: THINK.into(), akind: THINK.into(), text: "First I check the vias.\n\nThen the **planes**.".into(), at: 1699999001 };
        let es = [m("u", "user", "go", 1699999000), th.clone(), m("a1", "assistant", "done", 1699999002)];
        let row = |open: bool| entries_w(&es, false, false, "", &|id| id == "th1" || (open && id == "thought:th1"), 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap().into_iter().find(|e| e["id"] == "th1").unwrap();
        let shut = row(false);
        assert_eq!((shut["folds"].as_bool(), shut["open"].as_bool(), shut["value"].as_str(), shut["text"].as_str()), (Some(true), Some(false), Some("1thought:th1"), Some(th.text.as_str())), "{shut}");
        assert!(shut.get("blocks").is_none(), "a shut thought sends no blocks");
        let open = row(true);
        assert_eq!((open["open"].as_bool(), open["value"].as_str()), (Some(true), Some("0thought:th1")));
        assert_eq!(open["blocks"].as_array().map(|b| b.len()), Some(2), "two paragraphs: {open}");
        let tool = entries_w(&[tl("t1", "Bash", "ls", 1699999001)], false, false, "", &|_| true, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap();
        assert!(tool.iter().all(|e| e.get("folds").is_none()), "a tool call is no thought");
        let empty = Ent { text: String::new(), ..th.clone() }; assert!(plain_act(&empty).get("folds").is_none(), "an empty thought has nothing to open");
    }
    #[test] fn mixed_activity_stays_one_fold_through_streaming_and_internal_turns() {
        let thought = |id: &str| Ent { role: THINK.into(), ..tl(id, THINK, "Checking **status**", 1) };
        let es = [
            thought("a"), tl("b", "Bash", "pwd", 2), thought("c"), tl("d", "Read", "log", 4),
            m("blank", "assistant", "  ", 5),
            Ent { role: "info".into(), ..tl("git", "git", "Snapshot before turn 2: abc123 (work)", 6) },
            thought("e"), tl("f", "Bash", "ls", 8), thought("g"),
        ];
        for end in 1..=es.len() {
            let rows = shown(&es[..end], true, false);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["id"], "fold:a");
            assert_eq!(rows[0]["value"], "1a");
            assert_eq!(rows[0]["open"], false);
            let open = entries(&es[..end], true, &|id| id == "a", 0, None, &|_| 0, 0).unwrap();
            assert_eq!(open[0]["value"], "0a");
            assert_eq!(open[1]["open"], false);
            assert!(open[1..].iter().all(|r| r["run"] == "a"));
            if end == 4 { assert_eq!(rows[0]["text"], "thinking · 2 tool calls · running: log") }
            if end == es.len() {
                assert_eq!(rows[0]["text"], "thinking · 3 tool calls · Bash, Read");
                assert!(open.iter().all(|r| r.get("now").is_none()));
                assert_eq!(open.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), ["fold:a","a","b","c","d","e","f","g"]);
            }
        }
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
    #[test] fn mixed_folds_stop_at_visible_messages_and_errors() {
        for middle in [m("boundary", "assistant", "[Report](https://example.com)", 2),
            m("boundary", "user", "[attachment: /project/result.txt]", 2),
            Ent { role: "error".into(), ..tl("boundary", "result", "Access denied", 2) }] {
            let es = [Ent { role: THINK.into(), ..tl("a", THINK, "Checking", 1) }, middle, tl("b", "Bash", "pwd", 3)];
            let rows = shown(&es, false, false);
            assert_eq!(rows.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), ["fold:a", "boundary", "fold:b"]);
        }
    }
    // s03: in an open fold of the running turn, the call that runs is marked
    #[test] fn the_running_call_in_an_open_fold_is_marked() {
        let es = [m("u", "user", "go", 1699999000), tl("t1", "Bash", "ls", 1699999001), tl("t2", "Read", "f", 1699999002)];
        let out = entries_w(&es, true, false, "", &|_| true, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap();
        let acts: Vec<&Value> = out.iter().filter(|e| e["kind"] == "act").collect();
        assert_eq!((acts[0].get("now"), acts[1]["now"].as_bool()), (None, Some(true)));
        let out = entries_w(&es, false, false, "", &|_| true, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap();
        assert!(out.iter().all(|e| e.get("now").is_none()), "a finished run marks none");
        let mut es2 = es.to_vec(); es2.push(m("u2", "user", "also this", 1699999003));
        let out = entries_w(&es2, true, false, "", &|_| true, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap();
        assert_eq!((out[1]["live"].as_bool(), out[3]["now"].as_bool()), (Some(true), Some(true)), "a follow-up sent while it runs leaves the run live");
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
    /// The picture of the fixture thread with its project's folder a git repository whose origin is `origin` ("" = no repository), and the reply
    /// at row 1 saying `text`: the reply's blocks as the client gets them.
    fn reply_blocks(origin: &str, text: &str, bot: bool) -> String {
        let p = fixture(); let th = p["params"]["page"]["thread"].as_str().unwrap();
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0); // the origin of a folder is kept for a minute: each picture its own
        let dir = crate::plat::tmp::dir(&format!("issue-links-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst))); // (its drop guard removes it)
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        if !origin.is_empty() { std::fs::write(dir.join(".git/config"), format!("[remote \"origin\"]\n\turl = {origin}\n")).unwrap(); }
        let mut st = State::new();
        for l in std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).unwrap().lines() { st.apply_line(&l.replace("/tmp/soak2", dir.to_str().unwrap())); }
        if bot { st.apply_line(&format!(r#"{{"$":"BotSet","id":"b1","thread":"{th}","name":"Bub","color":"","at":1}}"#)); assert!(st.bot_threads_has(th)); }
        let mut params = p["params"].clone(); params["page"]["rows"][1][8] = json!(text);
        let id = params["page"]["rows"][1][2].as_str().unwrap().to_string();
        let o = thread_object(&st, "h", th, &params, "").expect("drawn");
        o["entries"].as_array().unwrap().iter().find(|e| e["id"] == id.as_str()).map(|e| e["blocks"].to_string()).expect("the reply is a row")
    }
    #[test] fn an_assistant_reply_with_an_issue_number_links_it_in_the_picture_the_client_gets() {
        // (the screen-audit binary compiles this file with an origin that is always "": there the default repository is all it can link to)
        if crate::mirror::origin_of_root("/nonexistent-bp-probe").is_empty() && reply_blocks("git@github.com:acme/widget.git", "#7", false).contains("BackplaneWorks/Backplane/issues/7") { return }
        let b = reply_blocks("https://github.com/BackplaneWorks/Backplane.git", "Fixed in #1229, see also other/thing#4.", false);
        assert!(b.contains(r#""href":"https://github.com/BackplaneWorks/Backplane/issues/1229""#), "{b}");
        assert!(b.contains(r#""href":"https://github.com/other/thing/issues/4""#), "{b}");
        let b = reply_blocks("git@github.com:acme/widget.git", "see #7", false);
        assert!(b.contains(r#""href":"https://github.com/acme/widget/issues/7""#), "{b}");
    }
    #[test] fn a_project_without_a_github_remote_and_a_bot_thread_link_to_the_default_repository() {
        for (origin, bot) in [("", false), ("https://gitlab.com/a/b.git", false), ("https://github.com/acme/widget.git", true)] {
            let b = reply_blocks(origin, "see #1229", bot);
            assert!(b.contains(r#""href":"https://github.com/BackplaneWorks/Backplane/issues/1229""#), "{origin} {bot}: {b}");
        }
    }
    #[test] fn civil_dates() { assert_eq!(civil(0), (1970, 1, 1)); assert_eq!(civil(19675), (2023, 11, 14)); assert_eq!(clock(1700002806, 0, &Rule::utc()), "Tue 14 Nov 23:00"); }
    fn steer(id: &str, said: &str, at: u64) -> Ent { Ent { id: id.into(), msg: false, role: "info".into(), akind: "steer".into(), text: format!("Steered: {said}"), at } }
    fn shown(es: &[Ent], running: bool, open: bool) -> Vec<Value> { entries_w(es, running, false, "", &|_| open, 1700000000_000, Some(&Rule::utc()), &|_| 0, 0).unwrap() }
    // Nov 30: "steer Steered: [Backplane] Your private mailroom lane …" stood twice in Bub's chat, whole and off its edge, over "1 tool call · shell"
    #[test] fn a_steer_folds_into_the_run_of_tool_calls_beside_it() {
        let es = [m("a0", "assistant", "landed", 10), steer("s1", "[Backplane] Your private mailroom lane was cut off", 11), steer("s2", "again", 12), tl("t1", "shell", "git status", 13), m("a1", "assistant", "done", 14)];
        let out = shown(&es, false, false);
        assert_eq!(out.iter().map(|e| e["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["assistant", "fold", "assistant"], "the steers are no rows of the timeline: {out:?}");
        assert_eq!((out[1]["id"].as_str(), out[1]["text"].as_str(), out[1]["value"].as_str()), (Some("fold:s1"), Some("1 tool call · shell · 2 steers"), Some("1s1")));
        // shut, the run is its one row: nothing of what it holds is made or sent
        let whole = serde_json::to_string(&out).unwrap(); assert!(!whole.contains("mailroom") && !whole.contains("git status"), "{whole}");
        // open, each row of it says all it has, the steer by what cut in
        let out = shown(&es, false, true);
        assert_eq!(out.iter().map(|e| e["id"].as_str().unwrap()).collect::<Vec<_>>(), ["a0", "fold:s1", "s1", "s2", "t1", "a1"]);
        assert_eq!((out[2]["label"].as_str(), out[2]["text"].as_str(), out[2]["run"].as_str(), out[2]["tone"].as_str()), (Some("steer"), Some("[Backplane] Your private mailroom lane was cut off"), Some("s1"), Some("info")));
        assert_eq!((out[4]["label"].as_str(), out[4]["text"].as_str(), out[4]["run"].as_str()), (Some("shell"), Some("git status"), Some("s1")));
    }
    #[test] fn steers_alone_fold_too_and_are_never_the_call_that_runs_now() {
        let es = [m("u", "user", "go", 10), tl("t1", "Bash", "make", 11), steer("s1", "stop that", 12)];
        let out = shown(&es, true, true);
        assert_eq!(out[1]["text"], "1 tool call · 1 steer · running: make");
        assert!(out[2]["now"].is_null() && out[3]["now"].is_null(), "the steer is last, and no call: {out:?}");
        let run = [steer("s1", "a", 1), steer("s2", "b", 2)];
        assert_eq!((label(&run[..1], false).as_str(), label(&run, false).as_str(), label(&run, true).as_str()), ("1 steer", "2 steers", "2 steers"));
        let step = Ent { id: "d".into(), msg: false, role: "step".into(), akind: "step".into(), text: "{}".into(), at: 3 };
        assert_eq!(label(&[step, run[0].clone()], false), "1 design change · 1 steer");
        // an info row of another kind, and a steer's words in a message, stay rows of the timeline
        let other = Ent { id: "x".into(), msg: false, role: "info".into(), akind: "antigravity".into(), text: "authentication failed".into(), at: 4 };
        assert!(!tool(&other) && !tool(&m("m", "user", "Steered: hello", 5)) && tool(&run[0]));
    }
    #[test] fn an_open_runs_row_says_its_whole_text_up_to_a_bound() {
        let cmd = "cat <<'EOF' > notes.md\nline one\nline two\nEOF";
        let out = shown(&[tl("t1", "Bash", cmd, 1)], false, true);
        assert_eq!(out[1]["text"], cmd, "every line of it, not its first");
        assert_eq!(detail("short"), "short"); assert_eq!(detail(&"é".repeat(DETAIL_MAX)), "é".repeat(DETAIL_MAX), "counted by characters");
        let big = format!("{}{}", "x".repeat(DETAIL_MAX), "é".repeat(100_000));
        let d = detail(&big); assert_eq!(d, format!("{}\n… (100000 more characters)", "x".repeat(DETAIL_MAX)));
        let out = shown(&[tl("t1", "Bash", &big, 1)], false, true);
        assert_eq!(out[1]["text"], d); assert!(shown(&[tl("t1", "Bash", &big, 1)], false, false).iter().all(|e| e["kind"] == "fold"));
    }
    #[test] fn labels_name_three_kinds_and_the_live_one_says_what_runs() {
        let t = |k: &str, x: &str| Ent { id: "a".into(), msg: false, role: "tool".into(), akind: k.into(), text: x.into(), at: 1 };
        let run = [t("Bash", "ls"), t("Read", "f"), t("Edit", "g"), t("Grep", "h"), t("Bash", "i")];
        assert_eq!(label(&run, false), "5 tool calls · Bash, Read, Edit, …");
        assert_eq!(label(&run, true), "5 tool calls · running: i");
        assert_eq!(label(&[t("mcp__backplane__viewer_show", "")], false), "1 tool call · viewer_show");
        // a parts search is not named for the supplier it asks
        assert_eq!(shown_name("mcp__pcbparts__acme_search"), "parts_search"); assert_eq!(shown_name("mcp__pcbparts__acme_get_part"), "parts_get_part"); assert_eq!(shown_name("mcp__pcbparts__search"), "parts_search");
        assert_eq!(shown_name("mcp__other__acme_search"), "acme_search", "only the parts server's tools");
    }
    /// The per-turn git rows go quiet; warnings stay, once; the person's message offers Restore to before this with the snapshot's short info.
    #[test] fn bookkeeping_is_quiet_and_messages_carry_their_snapshot() {
        let g = |id: &str, tone: &str, x: &str| Ent { id: id.into(), msg: false, role: tone.into(), akind: "git".into(), text: x.into(), at: 1 };
        let snap_new = "Snapshot before turn 12: 0bac077 (on its own ref; your branch is untouched). Restore to before this turn at any time: /restore 12";
        let snap_old = "Snapshot before this turn: 0bac077 (on its own ref; your branch is untouched). Restore to before this turn at any time: /restore";
        let clean = "Nothing uncommitted before turn 3: it starts from 1234abc. /restore 3 brings this point back.";
        assert_eq!(snap_line(snap_new), Some(SnapLine { turn: 12, commit: "0bac077".into(), place: "on its own ref; your branch is untouched".into() }));
        assert_eq!(snap_line(snap_old).map(|s| (s.turn, s.commit)), Some((0, "0bac077".into())), "a line from before it named its turn");
        assert_eq!(snap_line(clean).map(|s| (s.turn, s.commit)), Some((3, "1234abc".into())));
        // (what Snap::line writes is what snap_line reads: files/snapshot.rs `snap_lines_read_back`)
        for x in [snap_new, snap_old, clean, "Committed 2 design files to main as abc1234: boards/a/a.kicad_pcb, boards/a/a.kicad_sch", "Recorded 1 design file on refs/backplane/design as abc1234 (your branch is untouched; commit when you choose): a.kicad_pcb",
            "Made this folder a git repository and committed the work already in it as abc1234 (\"Backplane: snapshot of existing work before first use\"), so every agent change can be undone."] { assert!(quiet_act("info", "git", x), "{x}") }
        for (tone, x) in [("warn", "Design files not committed to main: the project is not in a git repository"), ("info", "Committed 1 design file to main as abc1234; not pushed: fatal: no remote"),
            ("info", "This request is a review: the design files are read-only for it"), ("info", "Restored the project to before turn 3 (snapshot 1234abc) as 9999999."), ("warn", "No snapshot before this turn: disk full")] { assert!(!quiet_act(tone, "git", x), "{x}") }
        assert!(!quiet_act("info", "tool", snap_new), "only the hub's git rows");
        for x in ["Delivered with a new turn: 41 waiting message(s)", "Delivered with the steer: 2 waiting message(s)"] { assert!(quiet_act("info", "ride", x), "{x}") }
        assert!(!quiet_act("warn", "ride", "Delivered with a new turn: 1 waiting message(s)") && !quiet_act("info", "tool", "Delivered with a new turn: 1 waiting message(s)"), "only the hub's own ride rows");
        // a thread: two turns, the same warning each turn
        let warn = "Design files not committed to main: the project is not in a git repository";
        let es = vec![m("u1", "user", "route it", 1), g("s1", "info", snap_new), m("a1", "assistant", "done", 2), g("c1", "info", "Committed 1 design file to main as abc1234: a.kicad_pcb"), g("w1", "warn", warn),
            m("u2", "user", "again", 3), g("s2", "info", clean), m("a2", "assistant", "done", 4), g("w2", "warn", warn), g("w3", "warn", "Design files not committed to main: disk full")];
        let shown: Vec<String> = fold_shown(&es).into_iter().map(|e| e.id).collect();
        assert_eq!(shown, ["u1", "a1", "w1", "u2", "a2", "w3"], "the snapshots and the commit go quiet; the warning shows once until it changes");
        // Error rows are never suppressed by Noise: retries (with a user message, a turn snapshot, or even a non-git ride/carry
        // with neither) always keep their error row even when the error text is identical.
        let err_es = vec![
            m("u1", "user", "continue", 1),
            Ent { id: "e1".into(), msg: false, role: "error".into(), akind: "exit".into(), text: "agent exited with code 1".into(), at: 2 },
            m("u2", "user", "try again", 3),
            Ent { id: "e2".into(), msg: false, role: "error".into(), akind: "exit".into(), text: "agent exited with code 1".into(), at: 4 },
            g("s3", "info", clean),
            Ent { id: "e3".into(), msg: false, role: "error".into(), akind: "exit".into(), text: "agent exited with code 1".into(), at: 5 },
            Ent { id: "e4".into(), msg: false, role: "error".into(), akind: "exit".into(), text: "agent exited with code 1".into(), at: 6 },
        ];
        let err_shown: Vec<String> = fold_shown(&err_es).into_iter().map(|e| e.id).collect();
        assert_eq!(err_shown, ["u1", "e1", "u2", "e2", "e3", "e4"], "every error row is preserved across retries and non-git turns");
        let pts = restore_points(es.iter().map(|e| (e.id.as_str(), e.msg, e.role.as_str(), e.akind.as_str(), e.text.as_str())));
        assert_eq!(pts["u1"], json!({"turn": 12, "commit": "0bac077", "info": "Turn 12 · 0bac077 · on its own ref; your branch is untouched"}));
        assert_eq!(pts["u2"]["turn"], 3);
        // a follow-up queued while a turn runs is the one the next turn's snapshot belongs to; a turn no message of the person's started gives none
        let es2 = vec![m("u1", "user", "a", 1), g("s1", "info", snap_new), m("u2", "user", "b", 2), m("a1", "assistant", "x", 3), g("s2", "info", clean), g("s3", "info", snap_old)];
        let pts = restore_points(es2.iter().map(|e| (e.id.as_str(), e.msg, e.role.as_str(), e.akind.as_str(), e.text.as_str())));
        assert_eq!((pts["u1"]["turn"].as_u64(), pts["u2"]["turn"].as_u64(), pts.len()), (Some(12), Some(3), 2));
        // the desktop's rows: the user row carries `restore`, no snapshot row is drawn
        let rows = entries(&es, false, &|_| false, 5000, Some(&Rule::utc()), &|_| 0, 0).unwrap();
        assert!(rows.iter().all(|r| !r["text"].as_str().unwrap_or("").starts_with("Snapshot")), "{rows:?}");
        assert_eq!(rows.iter().find(|r| r["id"] == "u1").unwrap()["restore"]["commit"], "0bac077");
    }
    #[test] fn shown_thread_for_quick_chat_sets_chat_fields_and_move_menu() {
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/tmp/alpha","at":1}"#,
            r#"{"$":"ThreadCreated","id":"c1","project":"chats","title":"Quick Q","env":"local","branch":"","worktree":"/tmp/chats/c1","provider":"claude","model":"","at":2}"#,
        ] { st.apply_line(l); }
        let got = thread_object(&st, "h", "c1", &json!({"session":{"sel":"c1"}, "page":{"thread":"c1","rows":[]}, "now": 5000}), "").unwrap();
        assert_eq!(got["chat"], true);
        assert_eq!(got["project"], json!({"id":"chats","title":"Chats"}));
        assert_eq!(got["branch"], "");
        assert_eq!(got["canChild"], false);
        let mn = got["menu"].as_array().unwrap();
        assert!(!mn.iter().any(|x| x["action"] == "diff"));
        assert!(mn.iter().any(|x| x["id"] == "move" && x["sub"][0]["value"] == "c1\u{1f}p1"), "{got}");
    }
    #[test] fn plain_act_emits_blocks_for_code_bearing_notices_and_preserves_copy() {
        let e = Ent { id: "a1".into(), msg: false, role: "warn".into(), akind: "error".into(), text: "Run `git status` or see `docs/architecture.md`.".into(), at: 1 };
        let a = plain_act(&e);
        assert!(a["copy"].is_array());
        let b = a["blocks"].to_string();
        assert!(b.contains(r#""tag":"code""#) && b.contains("git status") && b.contains("docs/architecture.md"), "{b}");
        let plain = Ent { id: "a2".into(), msg: false, role: "info".into(), akind: "note".into(), text: "plain words".into(), at: 1 };
        assert!(plain_act(&plain).get("blocks").is_none());
    }
    #[test] fn structured_ask_renders_descriptions_multi_select_and_inline_input() {
        let mut st = State::new();
        let (_, spec) = crate::agents::ask::parse_input(&json!({
            "question": "Which buses?",
            "header": "Interfaces",
            "multi_select": true,
            "options": [{"label": "I2C", "description": "Sensors"}, {"label": "SPI"}]
        })).unwrap();
        st.apply(&json!({"$":"AskOpened","id":"q9","thread":"t1","kind":"input","tool":"ask_user","detail":"Which buses?","options":spec.encode(),"at":10}));
        st.apply(&json!({"$":"SettingSet","key":"ask.sel.q9","value":"0","at":11}));
        let cards = asks_json(&st, "t1", "").unwrap();
        assert_eq!(cards.len(), 1);
        let c = &cards[0];
        assert_eq!(c["head"], "The agent asks · Interfaces");
        assert_eq!(c["multi"], true);
        assert_eq!(c["inlineInput"], true);
        assert_eq!(c["pre"], "q9|submit:");
        let bs = c["buttons"].as_array().unwrap();
        assert_eq!(bs.len(), 3);
        assert_eq!((bs[0]["label"].as_str(), bs[0]["description"].as_str(), bs[0]["selected"].as_bool()), (Some("I2C"), Some("Sensors"), Some(true)));
        assert_eq!((bs[1]["label"].as_str(), bs[1]["selected"].as_bool()), (Some("SPI"), Some(false)));
        assert_eq!((bs[2]["label"].as_str(), bs[2]["value"].as_str(), bs[2]["primary"].as_bool()), (Some("Submit"), Some("q9|submit"), Some(true)));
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
    // Dec 2: Bub's turn (the person's) had replied once when a restart cut it; the carried turn's reply was hidden as a backend one, and the private
    // restart check-in that followed hid nothing more than its own
    #[test] fn a_turn_the_restart_carries_on_stays_the_persons_and_its_reply_shows() {
        use super::{backend_replies, turn_of, CARRY};
        let carry = format!("{CARRY} If a tool call was running when it stopped, its result was lost.");
        let private = "You were restarted. Read the plane. This turn is private: nothing you write here reaches the person.";
        let rows = [("cgpui-1-2", "user", "ok i logged in but nothing happened"), ("c10-5-5", "assistant", "Found the reason, re-cutting it now."), ("c11-8", "user", carry.as_str()),
            ("c12-2-2", "assistant", "It is live and connected."), ("m13-9", "system", private), ("c14-2-2", "assistant", "Plane checked, nothing needs the person.")];
        let hid = backend_replies(rows.iter().map(|(id, role, text)| (*id, true, *role, *text)), false);
        assert_eq!(hid, ["c14-2-2".to_string()].into(), "only the private check-in's reply is left out");
        // a page that begins at the carry reads whose turn it was from the rows before it
        assert!(backend_replies(rows[2..4].iter().map(|(id, role, text)| (*id, true, *role, *text)), false).is_empty());
        // a backend turn the restart carries on stays a backend one
        let back = [("c0-1", "assistant", "an earlier reply"), ("m1-1", "system", private), ("c2-1", "assistant", "checking"), ("c3-8", "user", carry.as_str()), ("c4-1", "assistant", "nothing to say")];
        assert_eq!(backend_replies(back.iter().map(|(id, role, text)| (*id, true, *role, *text)), false).len(), 2);
        assert_eq!(backend_replies(back[3..].iter().map(|(id, role, text)| (*id, true, *role, *text)), true).len(), 1);
        // the walk over the newest rows (the alert at a turn's end, the page's `backendBefore`) agrees
        let row = |i: usize, (id, role, text): &(&str, &str, &str)| crate::model::Row { seq: i as u64, ord: i as u64, id: id.to_string(), thread: "t1".into(), src: String::new(), kind: "msg", role: role.to_string(), akind: String::new(), text: text.to_string(), at: i as u64 };
        let newest = |n: usize| -> Vec<crate::model::Row> { rows[..n].iter().enumerate().map(|(i, r)| row(i, r)).rev().collect() };
        assert!(!turn_of(&newest(4)).backend, "the carried turn's end alerts the person");
        assert!(turn_of(&newest(6)).backend);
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

    #[test] fn inter_thread_and_delegated_task_messages_render_as_incoming_cards_never_user_bubbles_or_assistant() {
        let snap = "Snapshot before turn 43: cbb5ab5 (on its own ref; your branch is untouched). Restore to before this turn at any time: /restore 43";
        let rows = vec![
            json!([106, 6, "item_0-1", "t1", "", "msg", "assistant", "", "Recovery is complete.", 106]),
            json!([105, 5, "t:t2:td-k1", "t1", "t2", "msg", "system", "", "[Backplane] Delegated task k1 (codex/gpt-6.2-sol) finished:\n\nSummary **body** here.", 105]),
            json!([104, 4, "item_0-1", "t1", "", "msg", "assistant", "", "Checking recovery.", 104]),
            json!([103, 3, "sg-1", "t1", "", "act", "info", "git", snap, 103]),
            json!([102, 2, "t:t2:m1", "t1", "t2", "msg", "user", "", "Submitted one 22-file/38-piece cart creation request.", 102]),
            json!([101, 1, "u1", "t1", "", "msg", "user", "", "Please quote this", 101]),
        ];
        let mut st = State::default();
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Proj","root":"/tmp/p","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Lead","env":"local","branch":"","worktree":"","provider":"codex","model":"","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"Cart Helper","env":"local","branch":"","worktree":"","provider":"codex","model":"","at":1})));
        let page = json!({"page": {"thread": "t1", "rows": rows}, "session": {"sel": "t1"}, "now": 120_000});
        let obj = thread_object(&st, "h", "t1", &page, "").unwrap();
        let es = obj["entries"].as_array().unwrap();
        // 0: human user message u1 -> kind "user", gets restore point
        assert_eq!(es[0]["kind"], "user");
        assert!(es[0]["restore"].is_object(), "human message keeps Restore to before this");
        // 1: inter-thread message t:t2:m1 -> kind "incoming" (NOT user bubble!), NO restore, resolves sender title
        assert_eq!(es[1]["kind"], "incoming", "{:?}", es[1]);
        assert_eq!(es[1]["category"], "thread");
        assert_eq!(es[1]["from"], "t2");
        assert_eq!(es[1]["label"], "From Cart Helper");
        assert!(es[1].get("restore").is_none(), "inter-thread message must never offer Restore to before this");
        // 3: delegated task finished t:t2:td-k1 -> kind "incoming" (NOT assistant!), clean header & stripped body
        assert_eq!(es[3]["kind"], "incoming", "{:?}", es[3]);
        assert_eq!(es[3]["category"], "task");
        assert_eq!(es[3]["label"], "Delegated task finished");
        assert_eq!(es[3]["meta"], "codex/gpt-6.2-sol");
        assert_eq!(es[3]["from"], "t2");
        assert_eq!(es[3]["text"], "Summary **body** here.");
        assert!(!es[3]["text"].as_str().unwrap().contains("[Backplane] Delegated task"));
        // Failed delegated task gets error tone
let rv = incoming_info("m9", "user", "please look\n\n**Code review** · 2 comments on 1 file\n\n1. `src/a.rs:12-14`\nwhy?\n").unwrap();
        assert_eq!((rv.category, rv.label.as_str(), rv.meta.as_str(), rv.body.as_str()), ("review", "Code review", "2 comments on 1 file", "please look\n\n1. `src/a.rs:12-14`\nwhy?"));
        assert!(incoming_info("m9", "assistant", "**Code review** · 1 comment on 1 file\n").is_none());
                let fail = incoming_info("t:t2:td-k2", "system", "[Backplane] Delegated task k2 (codex) failed:\n\nboom").unwrap();
        assert_eq!((fail.category, fail.label.as_str(), fail.tone, fail.body.as_str()), ("task", "Delegated task failed", "error", "boom"));
    }

    #[test]
    fn mailpush_projects_follow_each_source_and_refresh_cached_badges() {
        let mut st = State::default();
        for (id, title) in [("one", "First project"), ("two", "Second project")] {
            assert!(st.apply(&json!({"$":"ProjectCreated","id":id,"title":title,"root":"/project","at":1})));
        }
        for (id, project) in [("chat", "two"), ("work", "one")] {
            assert!(st.apply(&json!({"$":"ThreadCreated","id":id,"project":project,"title":"Title","env":"local","branch":"","worktree":"","provider":"codex","model":"","at":1})));
        }
        assert!(st.apply(&json!({"$":"SettingSet","key":"project.pick.one","value":"usb teal","at":2})));
        st.asks.insert("question".into(), ("work".into(), false));
        let stored = json!({"items":[
            {"kind":"completed","ref":"thread:work","source":"Layout"},
            {"kind":"landed","ref":"pr:o/r#2","thread":"work"},
            {"kind":"release","project_id":"two"},
            {"kind":"failed","thread_id":"work"},
            {"kind":"needs_you","ref":"ask:question"},
            {"kind":"notice","refUrl":"backplane://thread/work"},
            {"kind":"notice","ref":"thread:missing"}
        ]});
        let page = json!({"page":{"thread":"chat","rows":[["1","1","tell:1","chat","","msg","assistant",format!("push{stored}"),"Update","100"]]},
            "session":{"sel":"chat"},"now":1000000});
        let items = |s: &State| thread_object(s, "h", "chat", &page, "").unwrap()["entries"][0]["push"]["items"].clone();
        let shown = items(&st);
        for i in [0, 1, 3, 4, 5] {
            assert_eq!(shown[i]["project"], json!({"id":"one","title":"First project","icon":"usb","css":"#3fbfb0"}), "{shown}");
        }
        assert_eq!(shown[0]["source"], "Layout");
        assert_eq!(shown[2]["project"]["icon"], "folder");
        assert_eq!(shown[2]["project"]["title"], "Second project");
        assert!(shown[6].get("project").is_none());
        assert!(st.apply(&json!({"$":"SettingSet","key":"project.icon.one","value":"cpu","at":3})));
        assert_eq!(items(&st)[0]["project"]["icon"], "cpu");
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"one","title":"Renamed","root":"/project","at":4})));
        assert_eq!(items(&st)[0]["project"]["title"], "Renamed");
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

    #[test] fn timeline_cache_parity_invalidation_and_bench() {
        let mut st = State::default();
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Widget","root":"/home/user/widget","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Perf test thread","env":"local","branch":"main","worktree":"","provider":"claude","model":"","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-src","project":"p1","title":"Helper lane","env":"local","branch":"main","worktree":"","provider":"claude","model":"","at":1})));

        // Build a realistic 32-row markdown-heavy page (newest first) with user msgs, tool runs, incoming card, and long replies.
        let mut rows: Vec<Value> = Vec::new();
        let base_at = 1_700_000_000u64;
        for turn in (0..8u64).rev() {
            let seq_base = turn * 4 + 1;
            let at_base = base_at + turn * 60;
            let reply_text = format!(
                "## Turn {turn} Summary\n\nUpdated `native/host/src/present/thread.rs` for issue #{n}.\n\n- Added **exact-keyed caching** for `present.timeline`\n- Verified parity across folds, settings, and streaming\n\n```rust\nfn turn_{turn}(x: usize) -> usize {{ x * 2 + {turn} }}\n```\n",
                n = 100 + turn
            );
            rows.push(json!([(seq_base + 3).to_string(), (seq_base + 3).to_string(), format!("a-{turn}"), "t1", "", "msg", "assistant", "", reply_text, (at_base + 30).to_string()]));
            rows.push(json!([(seq_base + 2).to_string(), (seq_base + 2).to_string(), format!("act-{turn}-2"), "t1", "", "act", "tool", "shell", format!("cargo test turn_{turn}"), (at_base + 20).to_string()]));
            rows.push(json!([(seq_base + 1).to_string(), (seq_base + 1).to_string(), format!("act-{turn}-1"), "t1", "", "act", "tool", "read", "src/present/thread.rs", (at_base + 10).to_string()]));
            if turn == 3 {
                rows.push(json!([seq_base.to_string(), seq_base.to_string(), "t:t-src:m3", "t1", "t-src", "msg", "user", "", "[message from subthread] finished check #103", at_base.to_string()]));
            } else {
                rows.push(json!([seq_base.to_string(), seq_base.to_string(), format!("u-{turn}"), "t1", "", "msg", "user", "", format!("Please check turn {turn} and #10{turn}"), at_base.to_string()]));
            }
        }
        assert_eq!(rows.len(), 32);

        let now_ms = (base_at + 600) * 1000;
        let params = json!({
            "page": {"thread": "t1", "rows": rows, "backendBefore": false},
            "session": {"sel": "t1", "info": {}},
            "now": now_ms,
        });

        // 1. Cold vs Warm exact JSON parity
        clear_timeline_cache_for_test();
        let cold = thread_object(&st, "h", "t1", &params, "").unwrap();
        let warm = thread_object(&st, "h", "t1", &params, "").unwrap();
        assert_eq!(cold, warm, "warm TimelineCache hit must match cold output identically");

        // The same raw rows can have a different visible page or a split tool run.
        for (field, value) in [("pageSize", json!(28)), ("foldBoundary", json!("act-7-2"))] {
            let mut changed = params.clone();
            changed["page"][field] = value;
            let cached = thread_object(&st, "h", "t1", &changed, "").unwrap();
            clear_timeline_cache_for_test();
            let fresh = thread_object(&st, "h", "t1", &changed, "").unwrap();
            assert_ne!(fresh["entries"], warm["entries"], "{field} must affect the visible timeline");
            assert_eq!(cached, fresh, "{field} must invalidate the cached page");
            assert_eq!(thread_object(&st, "h", "t1", &params, "").unwrap(), warm);
        }

        // 2. Same-day clock advance hits cache and matches cold output
        let mut p_later = params.clone();
        p_later["now"] = json!(now_ms + 45_000);
        let warm_later = thread_object(&st, "h", "t1", &p_later, "").unwrap();
        clear_timeline_cache_for_test();
        let cold_later = thread_object(&st, "h", "t1", &p_later, "").unwrap();
        assert_eq!(warm_later, cold_later, "same-day now advance must match cold output");

        // 3. Next calendar day invalidates cache (stamps switch from HH:MM to Day DD Mon HH:MM)
        let mut p_next_day = params.clone();
        p_next_day["now"] = json!(now_ms + 86_400_000);
        let next_day_cached = thread_object(&st, "h", "t1", &p_next_day, "").unwrap();
        clear_timeline_cache_for_test();
        let next_day_cold = thread_object(&st, "h", "t1", &p_next_day, "").unwrap();
        assert_eq!(next_day_cached, next_day_cold, "day rollover must invalidate TimelineCache");
        assert_ne!(next_day_cached["entries"][0]["stamp"], warm["entries"][0]["stamp"]);

        // 4. Fold toggle invalidates cache
        let _ = thread_object(&st, "h", "t1", &params, "").unwrap(); // populate
        let mut p_fold = params.clone();
        p_fold["session"]["info"]["fold:act-0-1"] = json!("1");
        let fold_cached = thread_object(&st, "h", "t1", &p_fold, "").unwrap();
        clear_timeline_cache_for_test();
        let fold_cold = thread_object(&st, "h", "t1", &p_fold, "").unwrap();
        assert_eq!(fold_cached, fold_cold, "fold toggle must invalidate TimelineCache");
        assert!(fold_cached["entries"].as_array().unwrap().len() > warm["entries"].as_array().unwrap().len());

        // 5. Watched setting (`stopped.<msg>`) invalidates cache
        let _ = thread_object(&st, "h", "t1", &params, "").unwrap(); // populate
        assert!(st.apply(&json!({"$":"SettingSet","key":"stopped.u-7","value":"1","at":base_at + 601})));
        let stopped_cached = thread_object(&st, "h", "t1", &params, "").unwrap();
        clear_timeline_cache_for_test();
        let stopped_cold = thread_object(&st, "h", "t1", &params, "").unwrap();
        assert_eq!(stopped_cached, stopped_cold, "stopped.<msg> change must invalidate TimelineCache");

        // 6. Incoming sender thread rename invalidates cache
        let _ = thread_object(&st, "h", "t1", &params, "").unwrap(); // populate
        assert!(st.apply(&json!({"$":"ThreadRenamed","id":"t-src","title":"Renamed helper","at":base_at + 602})));
        let renamed_cached = thread_object(&st, "h", "t1", &params, "").unwrap();
        clear_timeline_cache_for_test();
        let renamed_cold = thread_object(&st, "h", "t1", &params, "").unwrap();
        assert_eq!(renamed_cached, renamed_cold, "incoming sender title rename must invalidate TimelineCache");

        // 7. Legacy liveText is ignored on both cold and cached running views
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":base_at + 603})));
        let mut p_stream1 = params.clone();
        p_stream1["liveText"] = json!("Streaming chunk 1 with **bold** and #108");
        let mut p_stream2 = params.clone();
        p_stream2["liveText"] = json!("Streaming chunk 1 with **bold** and #108 — plus chunk 2!");
        clear_timeline_cache_for_test();
        let s1_cold = thread_object(&st, "h", "t1", &p_stream1, "").unwrap();
        let s2_warm = thread_object(&st, "h", "t1", &p_stream2, "").unwrap();
        clear_timeline_cache_for_test();
        let s2_cold = thread_object(&st, "h", "t1", &p_stream2, "").unwrap();
        assert_eq!(s2_warm, s2_cold, "streaming liveText update over cached base entries must match cold output");
        assert_eq!(s1_cold["entries"], s2_warm["entries"]);

        // 8. Cold vs Warm benchmark (20 iterations)
        let iters = 20u32;
        let t_cold0 = std::time::Instant::now();
        for _ in 0..iters {
            clear_timeline_cache_for_test();
            let _ = thread_object(&st, "h", "t1", &p_stream2, "").unwrap();
        }
        let cold_ms = t_cold0.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);
        let t_warm0 = std::time::Instant::now();
        for _ in 0..iters {
            let _ = thread_object(&st, "h", "t1", &p_stream2, "").unwrap();
        }
        let warm_ms = t_warm0.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);
        eprintln!("TIMELINE_CACHE_BENCH (32-row md page, running): cold={cold_ms:.2}ms warm={warm_ms:.2}ms ({:.2}x)", cold_ms / warm_ms.max(0.001));
    }

    #[test]
    fn timeline_cache_ref_rev_stability_and_fingerprint_rows_bench() {
        use super::{
            fingerprint_rows, thread_object_checked_with_session_and_info_defer,
        };
        use crate::state::State;
        use serde_json::{json, Value};

        let mut st = State::new();
        st.lean = true;
        let base_at: u64 = 1_780_000_000;
        let now_ms: u64 = (base_at + 120) * 1000;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"App","root":"/home/user/app","at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1-ref-rev-stability","project":"p1","title":"Main","provider":"claude","model":"opus","at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-ref","project":"p1","title":"AlphaTask","provider":"claude","model":"opus","at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-other","project":"p1","title":"Other","provider":"claude","model":"opus","at":base_at})));
        assert!(st.apply(&json!({"$":"BotSet","id":"b1","name":"Alex","thread":"t-other","look":1,"color":"blue","about":"helper","at":base_at})));

        let rows = vec![
            json!(["2", "2", "a-1", "t1-ref-rev-stability", "", "msg", "assistant", "", "Checked both references.", (base_at + 2).to_string()]),
            json!(["1", "1", "u-1", "t1-ref-rev-stability", "", "msg", "user", "", "Check @Alex and >alphatask please", (base_at + 1).to_string()]),
        ];
        let params = json!({
            "now": now_ms,
            "page": {"thread": "t1-ref-rev-stability", "rows": rows},
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});

        // 1. Populate TimelineCache with defer_entries = true
        let (_, _, de1, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t1-ref-rev-stability", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        let de1 = de1.expect("deferred timeline entries must be populated");
        let (id1, arc1) = (de1.base_id, de1.base);

        // 2. Non-ref sidebar_rev bumps must NOT invalidate TimelineCache
        let srev_before = st.sidebar_rev;
        let rrev_before = st.ref_rev;
        assert!(st.apply(&json!({"$":"ThreadPinned","id":"t-other","pinned":true,"at":base_at + 10})));
        assert!(st.apply(&json!({"$":"ThreadSettled","id":"t-other","manual":true,"at":base_at + 11})));
        assert!(st.apply(&json!({"$":"SettingSet","key":"sidebar.pin.p1","value":"100","at":base_at + 12})));
        assert!(st.apply(&json!({"$":"TurnChanged","thread":"t-other","state":"completed","at":base_at + 13})));
        assert!(st.sidebar_rev > srev_before, "sidebar_rev must have bumped");
        assert_eq!(st.ref_rev, rrev_before, "non-ref mutations must NOT bump ref_rev");

        let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t1-ref-rev-stability", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        let de2 = de2.expect("deferred timeline entries must hit cache");
        let (id2, arc2) = (de2.base_id, de2.base);
        assert_eq!(id1, id2, "TimelineCache must hit across non-ref sidebar_rev bumps");
        assert!(std::sync::Arc::ptr_eq(&arc1, &arc2), "cached entries Arc must be reused with zero clones");

        // 3. Ref-mutating event (summary.* or ThreadRenamed) MUST bump ref_rev and invalidate TimelineCache
        assert!(st.apply(&json!({"$":"SettingSet","key":"summary.t-ref","value":"Updated summary","at":base_at + 14})));
        assert!(st.ref_rev > rrev_before, "summary.* must bump ref_rev");
        let (_, _, de3, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t1-ref-rev-stability", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        let de3 = de3.expect("rebuilt timeline entries");
        let (id3, arc3) = (de3.base_id, de3.base);
        assert_ne!(id1, id3, "ref_rev bump must invalidate TimelineCache");
        let restored = arc3.get();
        let refs = restored[0]["refs"].as_array().unwrap();
        assert!(refs.iter().any(|r| r["desc"] == "Updated summary"), "rebuilt pill must reflect updated summary: {refs:?}");

        // 4. fingerprint_rows correctness & speedup micro-benchmark vs legacy SipHash + byte-by-byte FNV-1a
        fn legacy_fingerprint_rows(rows: &[Value], backend_before: bool) -> (usize, usize, u64, u64) {
            use std::hash::{Hash, Hasher};
            let mut h1 = std::collections::hash_map::DefaultHasher::new();
            let mut h2: u64 = 0xcbf2_9ce4_8422_2325;
            let mut bytes: usize = 0;
            let mix_u64 = |h2: &mut u64, v: u64| {
                for b in v.to_le_bytes() {
                    *h2 ^= b as u64;
                    *h2 = h2.wrapping_mul(0x0100_0000_01b3);
                }
            };
            let mix_bytes = |h2: &mut u64, s: &[u8]| {
                for &b in s {
                    *h2 ^= b as u64;
                    *h2 = h2.wrapping_mul(0x0100_0000_01b3);
                }
                *h2 ^= 0xff;
                *h2 = h2.wrapping_mul(0x0100_0000_01b3);
            };
            backend_before.hash(&mut h1);
            mix_u64(&mut h2, u64::from(backend_before));
            rows.len().hash(&mut h1);
            mix_u64(&mut h2, rows.len() as u64);
            for r in rows {
                if let Some(arr) = r.as_array() {
                    arr.len().hash(&mut h1);
                    mix_u64(&mut h2, arr.len() as u64);
                    for cell in arr {
                        match cell {
                            Value::String(s) => {
                                1u8.hash(&mut h1);
                                s.hash(&mut h1);
                                mix_bytes(&mut h2, s.as_bytes());
                                bytes += s.len();
                            }
                            Value::Number(n) => {
                                2u8.hash(&mut h1);
                                if let Some(u) = n.as_u64() {
                                    u.hash(&mut h1);
                                    mix_u64(&mut h2, u);
                                } else if let Some(i) = n.as_i64() {
                                    i.hash(&mut h1);
                                    mix_u64(&mut h2, i as u64);
                                }
                            }
                            _ => {
                                0u8.hash(&mut h1);
                                mix_u64(&mut h2, 0);
                            }
                        }
                    }
                }
            }
            (rows.len(), bytes, h1.finish(), h2)
        }

        // Collision / boundary checks
        let a = vec![json!(["ab", "c"])];
        let b = vec![json!(["a", "bc"])];
        assert_ne!(fingerprint_rows(&a, false), fingerprint_rows(&b, false), "cell boundary must differ");
        assert_ne!(fingerprint_rows(&a, false), fingerprint_rows(&a, true), "backend_before must differ");

        // Build ~256 KB realistic 64-row timeline
        let chunk = "Analysis of power rail impedance, decoupling network, and trace geometry across layers 1-4. ".repeat(44);
        let big_rows: Vec<Value> = (0..64)
            .map(|i| json!([format!("m-{i}"), "m", if i % 2 == 0 { "user" } else { "assistant" }, "", format!("Row {i}: {chunk}"), base_at + i as u64]))
            .collect();
        let mut big_rows_mut = big_rows.clone();
        big_rows_mut[63][4] = json!(format!("Row 63: {chunk}!"));
        assert_ne!(fingerprint_rows(&big_rows, false), fingerprint_rows(&big_rows_mut, false), "1-byte tail edit must change fingerprint");

        let iters = 100u32;
        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(legacy_fingerprint_rows(&big_rows, false));
        }
        let old_us = t_old.elapsed().as_secs_f64() * 1e6 / f64::from(iters);
        let t_new = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(fingerprint_rows(&big_rows, false));
        }
        let new_us = t_new.elapsed().as_secs_f64() * 1e6 / f64::from(iters);
        eprintln!(
            "FINGERPRINT_ROWS_BENCH (64 rows, ~256 KB): legacy={old_us:.1}us -> fast={new_us:.1}us ({:.1}x)",
            old_us / new_us.max(0.01)
        );
    }

    #[test]
    fn has_timed_io_ignores_plain_slashes_and_cached_page_guard_matches_inline() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.lean = true;
        let base_s = 1_780_000_000u64;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/nonexistent/root","at":base_s - 100}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":base_s - 90}));
        let rows = vec![
            json!(["2", "2", "a1", "t1", "", "msg", "assistant", "", "See https://example.com/a/b and date 2026/12/13 and #42 and commit a1b2c3d.", (base_s - 10).to_string()]),
            json!(["1", "1", "u1", "t1", "", "msg", "user", "", "Check https://example.com/x/y please.", (base_s - 20).to_string()]),
        ];
        let full_page = json!({"thread": "t1", "before": 0, "below": 0, "above": 0, "rows": rows, "backendBefore": false});
        let params_inline = json!({
            "now": base_s * 1000,
            "session": {"sel": "t1", "open": {}, "drafts": {}},
            "window": {"remaining": 0},
            "page": full_page,
        });
        let hub_info = json!({"models": r#"{"claude":["claude-sonnet-4-5"]}"#, "modelsProbedHere": true});
        let (out_inline, _, _, _) = thread_object_checked_with_models_defer(
            &st, "h", "t1", &params_inline, &params_inline["session"], &hub_info, hub_info["models"].as_str(), "", false, false,
        ).unwrap();
        // Plain slashes (URLs, dates) with no file links or `files` must NOT set `has_timed_io`.
        let io_flag = timeline_cache().lock().unwrap().iter().rev().find(|e| e.key.thread == "t1").map(|e| e.has_timed_io);
        assert_eq!(io_flag, Some(false), "URLs/dates with `/` and no file links must not trigger 30s TIMELINE_IO_TTL eviction");

        // Verify CachedPageGuard + precomputed `_fp` parity on both MISS and HIT.
        clear_timeline_cache_for_test();
        let fp = fingerprint_rows(full_page["rows"].as_array().unwrap(), false);
        let params_stub = json!({
            "now": base_s * 1000,
            "session": {"sel": "t1", "open": {}, "drafts": {}},
            "window": {"remaining": 0},
            "page": {"thread": "t1", "before": 0, "backendBefore": false, "_fp": fp.to_json(), "_fpBb": false},
        });
        let page_arc = std::sync::Arc::new(full_page.clone());
        let _guard = CachedPageGuard::set(Some(page_arc));
        let (out_stub_miss, _, _, _) = thread_object_checked_with_models_defer(
            &st, "h", "t1", &params_stub, &params_stub["session"], &hub_info, hub_info["models"].as_str(), "", false, false,
        ).unwrap();
        let (out_stub_hit, _, _, _) = thread_object_checked_with_models_defer(
            &st, "h", "t1", &params_stub, &params_stub["session"], &hub_info, hub_info["models"].as_str(), "", false, false,
        ).unwrap();
        assert_eq!(out_stub_miss, out_inline, "CachedPageGuard stub miss must match inline rows");
        assert_eq!(out_stub_hit, out_inline, "CachedPageGuard stub hit must match inline rows");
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
            assert!(entry.has_refs, "state refs must track ref_rev");
            assert!(!entry.has_timed_io, "plain @bot/>thread refs must not trigger 30s TIMELINE_IO_TTL eviction");
        }
        // Another test thread clearing its cache must not affect this test thread.
        std::thread::spawn(|| {
            clear_timeline_cache_for_test();
        }).join().unwrap();
        let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-iso", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        assert_eq!(de2.unwrap().base_id, id1, "other test thread clearing cache must not evict ours");

        // 3. External/disk refs (`$skill` or `~machine`) DO set `has_timed_io`.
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
        let ext_io = timeline_cache().lock().unwrap_or_else(|e| e.into_inner())
            .iter().rev().find(|e| e.key.thread == "t-iso").map(|e| e.has_timed_io);
        assert_eq!(ext_io, Some(true), "~machine/$skill refs must retain TIMELINE_IO_TTL");
    }

    #[test]
    fn lazy_cached_page_source_never_loads_on_timeline_cache_hit() {
        use crate::state::State;
        use serde_json::json;
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.lean = true;
        let base_at: u64 = 1_780_000_000;
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"App","root":"/home/user/app","at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-lazy","project":"p1","title":"Main","provider":"claude","model":"opus","at":base_at})));
        let rows = vec![
            json!(["1", "1", "u-1", "t-lazy", "", "msg", "user", "", "Hello", (base_at + 1).to_string()]),
            json!(["2", "2", "a-1", "t-lazy", "", "msg", "assistant", "", "World", (base_at + 2).to_string()]),
        ];
        let fp = fingerprint_rows(&rows, false);
        let full_page = Arc::new(json!({
            "thread": "t-lazy",
            "rows": rows,
            "pageSize": 2,
            "foldBoundary": "u-1",
            "backendBefore": false,
        }));
        let stub_params = json!({
            "now": (base_at + 60) * 1000,
            "page": {
                "thread": "t-lazy",
                "before": 0,
                "backendBefore": false,
                "_fp": fp.to_json(),
                "_fpBb": false,
                "pageSize": 2,
                "foldBoundary": "u-1",
            },
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});

        let loads = Arc::new(AtomicUsize::new(0));
        let make_source = |full_page: &Arc<Value>, loads: &Arc<AtomicUsize>| {
            let p = Arc::clone(full_page);
            let l = Arc::clone(loads);
            CachedPageSource::lazy("t-lazy".into(), move || {
                l.fetch_add(1, Ordering::SeqCst);
                Arc::clone(&p)
            })
        };

        // 1. First call is a TimelineCache MISS: must load once.
        let _g1 = CachedPageGuard::set_source(Some(make_source(&full_page, &loads)));
        let (v1, _, _, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-lazy", &stub_params, &session, &hub_info, "", false, false,
        ).unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 1, "cache miss must load lazy page once");
        drop(_g1);

        // 2. Second call is a TimelineCache HIT: must NEVER invoke the lazy loader!
        let _g2 = CachedPageGuard::set_source(Some(make_source(&full_page, &loads)));
        let (v2, _, _, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-lazy", &stub_params, &session, &hub_info, "", false, false,
        ).unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 1, "cache hit must NOT inflate/load lazy page_json");
        assert_eq!(v1["entries"], v2["entries"]);
    }

    #[test]
    fn rel_links_cache_stays_warm_past_ttl_and_invalidates_on_disk_change() {
        use crate::state::State;
        use serde_json::json;

        clear_timeline_cache_for_test();
        md::links::clear_rel_cache_for_test();
        let dir = crate::plat::tmp::dir("timeline-rel-swr");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let existing = dir.join("src/ok.rs");
        let later = dir.join("src/later.rs");
        std::fs::write(&existing, "fn ok() {}").unwrap();

        let mut st = State::new();
        st.lean = true;
        let base_at: u64 = 1_780_000_000;
        let root_str = dir.to_string_lossy().to_string();
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"App","root":root_str,"at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-rel","project":"p1","title":"Main","provider":"claude","model":"opus","at":base_at})));
        let rows = vec![
            json!(["2", "2", "a-1", "t-rel", "", "msg", "assistant", "", "Edited `src/ok.rs` and `src/later.rs`.", (base_at + 2).to_string()]),
            json!(["1", "1", "u-1", "t-rel", "", "msg", "user", "", "Check &str && ~/path (~10ms) please.", (base_at + 1).to_string()]),
        ];
        let params = json!({
            "now": (base_at + 60) * 1000,
            "page": {"thread": "t-rel", "rows": rows},
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});

        // 1. Cold render: src/ok.rs is linked, src/later.rs is unwrapped; `&str`/`&&`/`~/path`/`~10ms` do NOT set has_timed_io.
        let (v1, _, de1, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-rel", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        let id1 = de1.as_ref().unwrap().base_id;
        let e1 = serde_json::to_string(&de1.unwrap().materialize()).unwrap();
        assert!(e1.contains(r#""href":"src/ok.rs","file":true"#), "existing file should be linked: {e1}");
        assert!(!e1.contains(r#""href":"src/later.rs""#), "missing file should not be linked: {e1}");
        let _ = v1;
        {
            let guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard.iter().rev().find(|e| e.key.thread == "t-rel").expect("cached");
            assert!(!entry.has_timed_io, "file links and &str/&&/~/path/~10ms must NOT set has_timed_io");
            assert!(entry.watched_rel_ver.is_some(), "relative file links must track watched_rel_ver");
            assert!(entry.watched_rel_hrefs.contains(&"src/ok.rs".to_string()));
            assert!(entry.watched_rel_hrefs.contains(&"src/later.rs".to_string()));
        }

        // 2. Simulate passing the 30s TTL by backdating `last_rel_poke` and poking with short TTL while disk is unchanged.
        let short_ttl = std::time::Duration::from_millis(5);
        std::thread::sleep(std::time::Duration::from_millis(12));
        {
            let guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard.iter().rev().find(|e| e.key.thread == "t-rel").expect("cached");
            *entry.last_rel_poke.lock().unwrap() = std::time::Instant::now() - std::time::Duration::from_secs(60);
            md::links::poke_rel_cache_with_ttl(&entry.key.rel_roots, &entry.watched_rel_hrefs, short_ttl);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let (_, _, de2, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-rel", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        assert_eq!(de2.unwrap().base_id, id1, "timeline cache MUST stay a hit past 30s when files on disk are unchanged");

        // Also verify ProcessedBlocksCache remains a hit on a TimelineCache miss (new message appended).
        let mut rows_new = vec![
            json!(["3", "3", "u-2", "t-rel", "", "msg", "user", "", "New follow-up", (base_at + 3).to_string()]),
        ];
        rows_new.extend(params["page"]["rows"].as_array().unwrap().iter().cloned());
        let params_new = json!({
            "now": (base_at + 60) * 1000,
            "page": {"thread": "t-rel", "rows": rows_new},
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let (_, _, de_new, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-rel", &params_new, &session, &hub_info, "", false, true,
        ).unwrap();
        assert!(de_new.unwrap().base_id != id1);
        {
            let guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard.iter().rev().find(|e| e.key.thread == "t-rel").expect("cached");
            assert!(entry.watched_rel_hrefs.contains(&"src/ok.rs".to_string()), "ProcessedBlocksCache hit must propagate watched_rel_hrefs");
            assert!(entry.watched_rel_hrefs.contains(&"src/later.rs".to_string()), "ProcessedBlocksCache hit must propagate watched_rel_hrefs");
        }

        // 3. Create src/later.rs and delete src/ok.rs on disk; background SWR refresh bumps rel_cache_version and next render updates links!
        std::fs::write(&later, "fn later() {}").unwrap();
        std::fs::remove_file(&existing).unwrap();
        let ver_before = md::links::rel_cache_version();
        std::thread::sleep(std::time::Duration::from_millis(12));
        md::links::poke_rel_cache_with_ttl(
            &[root_str.clone()],
            &["src/ok.rs".to_string(), "src/later.rs".to_string()],
            short_ttl,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && md::links::rel_cache_version() == ver_before {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(md::links::rel_cache_version() > ver_before, "SWR refresh must bump rel_cache_version on disk change");

        let (_, _, de3, _) = thread_object_checked_with_session_and_info_defer(
            &st, "h", "t-rel", &params, &session, &hub_info, "", false, true,
        ).unwrap();
        let id3 = de3.as_ref().unwrap().base_id;
        let e3 = serde_json::to_string(&de3.unwrap().materialize()).unwrap();
        assert_ne!(id3, id1, "timeline cache must invalidate after rel_cache_version bump");
        assert!(!e3.contains(r#""href":"src/ok.rs""#), "deleted file must unwrap: {e3}");
        assert!(e3.contains(r#""href":"src/later.rs","file":true"#), "newly created file must become linked: {e3}");
    }

    #[test]
    #[ignore]
    fn bench_timeline_file_links_past_ttl() {
        use crate::state::State;
        use serde_json::json;

        clear_timeline_cache_for_test();
        md::links::clear_rel_cache_for_test();
        let dir = crate::plat::tmp::dir("bench-timeline-rel");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for i in 0..16 {
            std::fs::write(dir.join(format!("src/mod_{i}.rs")), "pub fn f() {}").unwrap();
        }
        let mut st = State::new();
        st.lean = true;
        let base_at: u64 = 1_780_000_000;
        let root_str = dir.to_string_lossy().to_string();
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"App","root":root_str,"at":base_at})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t-bench","project":"p1","title":"Main","provider":"claude","model":"opus","at":base_at})));
        let mut rows = Vec::with_capacity(32);
        for i in (1..=32u64).rev() {
            let role = if i % 2 == 1 { "user" } else { "assistant" };
            let text = if role == "user" {
                format!("Check `&str` && `~/path` (~10ms) in `src/mod_{}.rs` and update the implementation.", i % 16)
            } else {
                format!(
                    "Updated `src/mod_{}.rs` and `src/mod_{}.rs`:\n\n```rust\npub fn step_{i}(x: &str) -> bool {{\n    !x.is_empty() && x.len() > 1\n}}\n```\n\nVerified with unit tests and benchmarks across 32 messages.",
                    i % 16, (i + 1) % 16
                )
            };
            rows.push(json!([i.to_string(), i.to_string(), format!("m-{i}"), "t-bench", "", "msg", role, "", text, (base_at + i).to_string()]));
        }
        let fp = fingerprint_rows(&rows, false);
        let full_page = std::sync::Arc::new(json!({"thread": "t-bench", "rows": rows, "pageSize": 32, "backendBefore": false}));
        let params = json!({
            "now": (base_at + 120) * 1000,
            "page": {"thread": "t-bench", "before": 0, "backendBefore": false, "pageSize": 32, "_fp": fp.to_json(), "_fpBb": false},
            "window": {"remaining": 0},
            "session": {"info": {}, "drafts": {}},
            "hubInfo": {},
        });
        let session = json!({"info": {}, "drafts": {}});
        let hub_info = json!({});
        let _guard = CachedPageGuard::set(Some(full_page));

        // Warm once
        let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &params, &session, &hub_info, "", false, true).unwrap();

        let iters = 200u32;
        // Simulate OLD behavior: every 30s boundary evicted both TimelineCache and ProcessedBlocksCache.
        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            clear_timeline_cache_for_test();
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &params, &session, &hub_info, "", false, true).unwrap();
        }
        let old_us = t_old.elapsed().as_secs_f64() * 1e6 / f64::from(iters);

        // NEW behavior: past 30s boundary with unchanged files, TimelineCache hits + non-blocking poke.
        let t_new = std::time::Instant::now();
        for _ in 0..iters {
            {
                let guard = timeline_cache().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = guard.iter().rev().find(|e| e.key.thread == "t-bench") {
                    *entry.last_rel_poke.lock().unwrap() = std::time::Instant::now() - std::time::Duration::from_secs(60);
                }
            }
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-bench", &params, &session, &hub_info, "", false, true).unwrap();
        }
        let new_us = t_new.elapsed().as_secs_f64() * 1e6 / f64::from(iters);
        println!(
            "BENCH_TIMELINE_REL_TTL (32 msgs w/ file links): before_evict={old_us:.1}us -> after_hit_poke={new_us:.1}us ({:.1}x)",
            old_us / new_us.max(0.01)
        );
    }

    #[test]
    fn processed_blocks_expanded_hot_cache_avoids_thrashing_on_streaming_misses_bench() {
        clear_timeline_cache_for_test();
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/no-repo","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t-stream","project":"p1","title":"Stream","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}));

        // Build 32 rich assistant messages (~200+ KB of JSON blocks per page, mimicking active multi-tab load
        // that previously overflowed the 128-entry / 2 MiB hot cache and 512 KiB cold cache).
        let mut rows = Vec::with_capacity(34);
        for i in (1..=32u64).rev() {
            let mut body = format!("## Analysis step {i}\n\n");
            for j in 0..12 {
                body.push_str(&format!("- Item `{i}.{j}`: verified **invariant** with value `0x{:08x}` and summary text for step {i}.\n", i * 100 + j));
            }
            body.push_str("\n```rust\nfn check(x: u64) -> u64 { x.wrapping_mul(31) ^ 0xdead_beef }\n```\n");
            rows.push(json!([i.to_string(), i.to_string(), format!("m{i}"), "t-stream", "", "msg", "assistant", "", body, (1000 + i * 10).to_string()]));
        }
        let session = json!({"sel":"t-stream","drafts":{},"info":{},"folds":{}});
        let hub_info = json!({"models":"{}"});
        let params_base = json!({"page":{"thread":"t-stream","rows":rows,"pageSize":32},"now":2000_000u64});

        // Cold render (no cache) vs warm streaming miss (1 new activity appended, TimelineCache misses, ProcessedBlocksCache hits hot tier).
        let (cold_v, _, cold_def, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-stream", &params_base, &session, &hub_info, "", false, true).unwrap();
        let cold_entries = cold_def.unwrap().materialize();

        let mut rows_next = Vec::with_capacity(33);
        rows_next.push(json!(["33", "33", "a32", "t-stream", "", "act", "tool", "Bash", "cargo test", "1400"]));
        rows_next.extend(rows.iter().cloned());
        let params_next = json!({"page":{"thread":"t-stream","rows":rows_next,"pageSize":33},"now":2001_000u64});

        // Parity: warm ProcessedBlocksCache hit during TimelineCache miss must match cold render identically.
        let (_, _, warm_def, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-stream", &params_next, &session, &hub_info, "", false, true).unwrap();
        let warm_entries = warm_def.unwrap().materialize();
        clear_timeline_cache_for_test();
        let (_, _, fresh_def, _) = thread_object_checked_with_session_and_info_defer(&st, "h", "t-stream", &params_next, &session, &hub_info, "", false, true).unwrap();
        let fresh_entries = fresh_def.unwrap().materialize();
        assert_eq!(warm_entries, fresh_entries, "warm ProcessedBlocksCache streaming miss must match cold render bit-for-bit");
        assert_eq!(cold_v["title"], "Stream");
        assert_eq!(cold_entries.as_array().unwrap().len(), 32);

        // Benchmark: cold markdown re-parse (what happened on hot+cold cache thrashing) vs warm hot-tier hit.
        let iters = 10u32;
        let t_cold = std::time::Instant::now();
        for _ in 0..iters {
            clear_timeline_cache_for_test();
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-stream", &params_next, &session, &hub_info, "", false, true).unwrap();
        }
        let cold_ms = t_cold.elapsed().as_secs_f64() * 1e3 / f64::from(iters);

        let t_warm = std::time::Instant::now();
        for k in 0..iters {
            let mut r2 = Vec::with_capacity(33);
            r2.push(json!([(33 + k).to_string(), (33 + k).to_string(), format!("a-stream-{k}"), "t-stream", "", "act", "tool", "Bash", format!("step {k}"), (1400 + k as u64).to_string()]));
            r2.extend(rows.iter().cloned());
            let p2 = json!({"page":{"thread":"t-stream","rows":r2,"pageSize":33},"now":2002_000u64 + k as u64 * 1000});
            let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-stream", &p2, &session, &hub_info, "", false, true).unwrap();
        }
        let warm_ms = t_warm.elapsed().as_secs_f64() * 1e3 / f64::from(iters);
        eprintln!(
            "BENCH_TIMELINE_STREAMING_MISS (32 rich msgs): before_cold_reparse={cold_ms:.3}ms -> after_hot_blocks={warm_ms:.3}ms ({:.1}x)",
            cold_ms / warm_ms.max(0.001)
        );
    }

    #[test]
    fn perf_timeline_prefix_reuse_parity_and_hit_bench() {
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

        // Benchmark: streaming tail update (prefix-reused vs uncached full rebuild) + TimelineCache hit
        let iters = 30u32;
        let t_uncached = std::time::Instant::now();
        for k in 0..iters {
            clear_timeline_cache_for_test();
            let mut r = base_rows.clone();
            r[0] = json!(["32", "32", "a15", "t-pfx", "", "msg", "assistant", "", format!("Streaming update {k}"), (1990 + k as u64).to_string()]);
            let p = json!({"page":{"thread":"t-pfx","rows":r,"pageSize":32},"now":2000_000u64});
            let _ = std::hint::black_box(thread_object_checked_with_session_and_info_defer(&st, "h", "t-pfx", &p, &session, &hub_info, "", false, true).unwrap());
        }
        let uncached_ms = t_uncached.elapsed().as_secs_f64() * 1e3 / f64::from(iters);

        // Prime cache once, then stream `iters` updates hitting prefix reuse
        let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-pfx", &p0, &session, &hub_info, "", false, true).unwrap();
        let t_pfx = std::time::Instant::now();
        for k in 0..iters {
            let mut r = base_rows.clone();
            r[0] = json!(["32", "32", "a15", "t-pfx", "", "msg", "assistant", "", format!("Streaming update {k}"), (1990 + k as u64).to_string()]);
            let p = json!({"page":{"thread":"t-pfx","rows":r,"pageSize":32},"now":2000_000u64});
            let _ = std::hint::black_box(thread_object_checked_with_session_and_info_defer(&st, "h", "t-pfx", &p, &session, &hub_info, "", false, true).unwrap());
        }
        let pfx_ms = t_pfx.elapsed().as_secs_f64() * 1e3 / f64::from(iters);

        // Benchmark TimelineCache hit (with precomputed _fp + CachedPageGuard, like rapid typing)
        let fp = fingerprint_rows(&base_rows, false);
        let p_hit = json!({"page":{"thread":"t-pfx","pageSize":32,"_fp":fp.to_json(),"_fpBb":false},"now":2000_000u64});
        let _guard = CachedPageGuard::set(Some(std::sync::Arc::new(json!({"thread":"t-pfx","rows":base_rows,"pageSize":32}))));
        let _ = thread_object_checked_with_session_and_info_defer(&st, "h", "t-pfx", &p_hit, &session, &hub_info, "", false, true).unwrap();
        let hit_iters = 500u32;
        let t_hit = std::time::Instant::now();
        for _ in 0..hit_iters {
            let _ = std::hint::black_box(thread_object_checked_with_session_and_info_defer(&st, "h", "t-pfx", &p_hit, &session, &hub_info, "", false, true).unwrap());
        }
        let hit_us = t_hit.elapsed().as_micros() as f64 / f64::from(hit_iters);

        eprintln!(
            "PERF_TIMELINE_PREFIX_AND_HIT (32 rich rows): uncached_miss={uncached_ms:.3}ms -> prefix_reused_miss={pfx_ms:.3}ms ({:.1}x) | cache_hit={hit_us:.1}us",
            uncached_ms / pfx_ms.max(0.001)
        );
    }
}

/// A thread's sandbox for its header: what its running agent was started in, else what its next start gets (None before the probe has answered).
pub fn sandbox_of(st: &State, project: &str, thread: &str, hub_info: &Value) -> Option<Value> {
    let get = |k: &str| st.settings.get(k).cloned().unwrap_or_default();
    let title = st.projects.get(project).map(|p| p.title.as_str()).unwrap_or("");
    // one call into the sandbox (agents/sandbox/view.rs `header`): a program that only counts screens (bin/screen-audit.rs) has none of it
    crate::agents::sandbox::view::header(&get, (project, title), thread, hub_info)
}
