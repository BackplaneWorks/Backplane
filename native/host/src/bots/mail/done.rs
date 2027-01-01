//! Done is material (Nov 11, the person: "are you not receiving and bubbling up status updates from the mailroom?"). A finished thread
//! (launched report "… completed" or unmanaged `triage-end:` completion/failure) becomes a structured push notification card directly in
//! pure Rust (`synthesize`), with no LLM round-trip. The card joins the owner's tell batch (gate.rs `tell_collect`): finishes that come together
//! are one message, and messages keep their distance; a card that needs the person goes at once.
//! Workers' own subthreads (escalate.rs `worker_owned`), empty turns, threads still monitoring/asking/rate-limited, bare tallies and no-change
//! recurring-lead chatter are suppressed deterministically.
//! Progress (a thread's message mid-turn) and asks keep their own paths. No message text or address is logged here.
use super::{brief, escalate::private_told_key, route::{jshow, ref_uri, take_chars, Ctx, Step}, Body};
use crate::bots::rpc::{now_s, Bots};
use serde_json::{json, Value};
use std::sync::Arc;

/// Done.window: seconds a finish detached from a running lane waits before a lane of its own (cards wait in the tell batch instead: gate.rs `HOLD`)
pub const WINDOW: u64 = 0;
/// Done.fallback: seconds after a finish is admitted (or a lane fails) before an untold completion gets a plain fallback tell
pub const FALLBACK_AFTER: u64 = 60;
/// Grace seconds while a `mailcoord` lane is actively running before fallback fires
pub const LANE_STALL_AFTER: u64 = 300;
/// Historical `triage-end:` mail older than this (from un-claimed backlog) is claimed and dropped without telling
pub const TRIAGE_END_STALE_SECS: u64 = 7200;
/// Cooldown between repeated `triage-end:` completion tells for the same thread (seconds).
pub const COOLDOWN: u64 = 1800;
fn set(k: String, v: &str, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
pub fn batch_key(bot: &str) -> String { format!("mail.private.done.batch.{bot}") }
pub fn due_key(bot: &str) -> String { format!("mail.private.done.due.{bot}") }
pub fn pending_key(bot: &str) -> String { format!("mail.private.done.pending.{bot}") }
pub fn told_at_key(bot: &str, thread: &str) -> String { format!("mail.private.done.told.{bot}.{thread}") }
pub fn fallback_at_key(bot: &str, thread: &str) -> String { format!("mail.private.done.fallback.{bot}.{thread}") }
/// When a turn-end mail was made: its second, then the sequence its id ends with (`triage-end:<thread>:<at>-<seq>`, 0 when it has none)
fn made(m: &super::Hdr) -> (u64, u64) {
    let seq = m.id.contains("triage-end:").then(|| m.id.trim_end_matches(['"', ']']).rsplit_once(':')).flatten().and_then(|(_, t)| t.split_once('-')).and_then(|(_, n)| n.parse().ok());
    (m.at, seq.unwrap_or(0))
}
/// the newest end of a thread that was taken for the person: `<failed or ok>:<at>:<seq>` (`made`)
pub(super) fn end_key(bot: &str, thread: &str) -> String { format!("mail.private.done.end.{bot}.{thread}") }
pub(super) fn item_key(input: &str) -> String { format!("mail.private.done.item.{input}") }
/// the plain digest a done lane owes, kept until it ends or tells
pub fn lane_key(lane: &str) -> String { format!("mail.private.done.lane.{lane}") }
pub(super) fn handed_key(lane: &str) -> String { format!("mail.private.handed.{lane}") }

/// Extract `<thread>` from `triage-end:<thread>:<ts>` or an imported `owner:[uid,origin,"triage-end:<thread>:<ts>"]`.
pub fn triage_end_thread_of_id(mail_id: &str) -> Option<String> {
    let raw = if let Some(r) = mail_id.strip_prefix("triage-end:") {
        r.to_string()
    } else if let Some(arr) = mail_id.strip_prefix("owner:") {
        let v: Vec<String> = serde_json::from_str(arr).ok()?;
        v.get(2).and_then(|s| s.strip_prefix("triage-end:"))?.to_string()
    } else {
        return None;
    };
    let th = raw.rsplit_once(':').map(|(t, _)| t).unwrap_or(&raw);
    (!th.is_empty()).then(|| th.to_string())
}
/// Extract `<thread>` (preferring `m.from` `thread:<link>~<id>` for owner-imported mail) from a header.
pub fn triage_end_thread_of_hdr(m: &super::Hdr) -> Option<String> {
    let extracted = triage_end_thread_of_id(&m.id)?;
    if m.id.starts_with("owner:") {
        Some(m.from.strip_prefix("thread:").filter(|t| !t.is_empty()).map(str::to_string).unwrap_or(extracted))
    } else {
        Some(extracted)
    }
}
/// Parse a `triage-end:` completed or failed report: returns `(thread, title, state)`.
fn triage_end_status(m: &super::Hdr, text: &str) -> Option<(String, String, &'static str)> {
    let thread = triage_end_thread_of_hdr(m)?;
    let first = text.lines().next().filter(|l| !l.is_empty()).unwrap_or(&m.head);
    let (state, rest) = if let Some(r) = first.strip_prefix("Thread completed:") {
        ("completed", r.trim())
    } else if let Some(r) = first.strip_prefix("Thread failed:") {
        ("failed", r.trim())
    } else {
        return None;
    };
    let title = if rest.starts_with("backplane://") {
        String::new()
    } else if let Some(i) = rest.rfind(" (backplane://") {
        rest[..i].trim().to_string()
    } else {
        rest.to_string()
    };
    Some((thread, title, state))
}

/// Pure-Rust synthesized push card for a finished or failed thread.
#[derive(Clone, Debug, PartialEq)]
pub struct InstantCard {
    /// `"landed"`, `"release"`, `"completed"`, `"needs_you"`, or `"failed"`
    pub kind: &'static str,
    /// Structured ref key: `"pr:owner/repo#N"`, `"commit:owner/repo@sha"`, `"release:owner/repo@tag"`, or `"thread:<id>"`
    pub ref_key: String,
    /// The card's Markdown: a headline, the report's first whole blocks (brief.rs), where the rest is, a `Next:` line, and any report-cap warning
    pub text: String,
    /// Whether launch reports were suspended at the loop cap on this turn.
    pub report_stopped: bool,
}

fn strip_md_prefix(line: &str) -> &str {
    let mut s = line.trim();
    loop {
        if let Some(r) = s.strip_prefix('#') { s = r.trim_start_matches('#').trim_start(); continue }
        if let Some(r) = s.strip_prefix('>') { s = r.trim_start(); continue }
        if let Some(r) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")).or_else(|| s.strip_prefix("• ")) { s = r.trim_start(); continue }
        let dig = s.bytes().take_while(u8::is_ascii_digit).count();
        if dig > 0 && dig <= 3 {
            if let Some(r) = s[dig..].strip_prefix(". ").or_else(|| s[dig..].strip_prefix(") ")) {
                s = r.trim_start();
                continue;
            }
        }
        break;
    }
    s
}

fn is_rule_or_table_sep(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() { return true }
    if t.len() >= 3 && t.chars().all(|c| matches!(c, '-' | '*' | '_' | ' ')) && t.chars().any(|c| c != ' ') {
        return true;
    }
    t.starts_with('|') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn is_filler_line(line: &str) -> bool {
    let norm: String = line.chars()
        .filter(|c| !matches!(c, '#' | '*' | '_' | '`' | '>' | ':' | '!' | '.'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "" | "done" | "all done" | "all set" | "complete" | "completed" | "finished"
            | "summary" | "overview" | "result" | "results" | "tldr" | "tl;dr"
            | "update" | "status" | "changes" | "what changed"
            | "here is a summary" | "here's a summary" | "here is what i did" | "here's what i did"
    )
}

fn extract_explicit_next(reply: &str) -> Option<(usize, String)> {
    let mut fence = false;
    for (idx, raw) in reply.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") { fence = !fence; continue }
        if fence { continue }
        let s = strip_md_prefix(raw).trim_start_matches(['*', '_']);
        let low = s.to_ascii_lowercase();
        let Some(n) = ["next steps", "next step", "next up", "next"].iter().find(|w| low.starts_with(**w)).map(|w| w.len()) else { continue };
        let Some(rest) = s[n..].trim_start_matches(['*', '_']).strip_prefix(':') else { continue };
        let rest = rest.trim_start_matches(['*', '_']).trim();
        if !rest.is_empty() {
            return Some((idx, brief::sentences(rest, 300).0));
        }
    }
    None
}

/// Extract the first GitHub release, PR, and commit refs (validated via `gate::Ref::parse`) from `reply`.
pub(super) fn extract_github_refs(reply: &str) -> (Option<String>, Option<String>, Option<String>) {
    let (mut rel, mut pr, mut commit) = (None, None, None);
    for raw in reply.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '"')) {
        let tok = raw.trim_matches(|c: char| matches!(c, '`' | '.' | ':' | '*' | '\'' | '!' | '?'));
        if tok.is_empty() { continue }
        if let Some(rest) = tok.strip_prefix("https://github.com/").or_else(|| tok.strip_prefix("http://github.com/")) {
            if let Some((repo, tail)) = rest.split_once("/commit/") {
                let sha: String = tail.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                if commit.is_none() {
                    if let Ok(r) = super::gate::Ref::parse(&format!("commit:{repo}@{sha}")) {
                        commit = Some(r.key());
                    }
                }
                continue;
            }
        }
        if let Ok(r) = super::gate::Ref::parse(tok) {
            match r {
                super::gate::Ref::Release { .. } if rel.is_none() => rel = Some(r.key()),
                super::gate::Ref::Pr { .. } if pr.is_none() => pr = Some(r.key()),
                super::gate::Ref::Commit { .. } if commit.is_none() => commit = Some(r.key()),
                _ => {}
            }
        }
    }
    (rel, pr, commit)
}

/// The first lines of a reply that say something, without their marks, and which lines they are
fn substantive_lines(reply: &str, skip_line: Option<usize>) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = vec![];
    let mut fence = false;
    for (idx, raw) in reply.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") { fence = !fence; continue }
        if fence || skip_line == Some(idx) || is_rule_or_table_sep(trimmed) { continue }
        let clean = strip_md_prefix(trimmed).replace('\t', " ");
        let clean = clean.trim();
        if clean.is_empty() { continue }
        if out.is_empty() && is_filler_line(clean) { continue }
        out.push((idx, clean.to_string()));
        if out.len() >= 4 { break }
    }
    out
}

fn has_landed_signal(low: &str) -> bool {
    const NEG: &[&str] = &[
        "not landed", "hasn't landed", "has not landed", "isn't landed", "is not landed",
        "not merged", "hasn't merged", "has not merged", "isn't merged", "is not merged",
        "not on main", "isn't on main", "nothing landed", "nothing has landed",
        "nothing was merged", "nothing merged",
    ];
    if NEG.iter().any(|w| low.contains(w)) { return false }
    ["landed", "merged to main", "merged into main", "merged on main", "merged #", "merged pr", "has merged", "was merged", "pushed to main", "committed to main", "on main"]
        .iter().any(|w| low.contains(w))
}

fn has_release_signal(low: &str) -> bool {
    const NEG: &[&str] = &[
        "not released", "isn't released", "not published", "isn't published", "unpublished",
        "nothing released", "nothing has been released", "nothing is released", "no new release",
    ];
    if NEG.iter().any(|w| low.contains(w)) { return false }
    ["released", "release ", "published", "is live", "is out", "uploaded"].iter().any(|w| low.contains(w))
}

fn has_needs_you_signal(low_lead: &str) -> bool {
    ["needs your", "need your", "needs you", "need you", "your approval", "waiting on you", "blocked on you", "your call", "yours to make", "your decision"]
        .iter().any(|w| low_lead.contains(w))
}

fn card_mentions_checks(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    ["checks failed", "tests failed", "test failed", "build failed", "gate failed", "drc failed", "erc failed",
     "checks passed", "tests passed", "test passed", "all tests pass", "gate passed", "drc passed", "erc passed", "build passed"]
        .iter().any(|w| low.contains(w))
}

/// Pure-Rust deterministic synthesis of a Mailroom push notification card from a completed or failed thread.
/// Returns `None` for non-terminal states (`monitoring`, `needs`, `limit`, `running`, `idle`), empty replies,
/// or no-change / recurring-lead progress chatter.
pub fn synthesize(
    thread: &str,
    title: &str,
    state: &str,
    reply: &str,
    error: &str,
    thread_status: &str,
) -> Option<InstantCard> {
    synthesize_inner(thread, title, state, reply, error, thread_status, false)
}

/// Pure-Rust deterministic synthesis for a hub-generated launch report (`source == "launch"`).
/// Recognizes the hub's trailing 20-turn suspension warning (`launch::loop_note`) and preserves it
/// outside summary line/length limits, marking the card `needs_you` so it delivers promptly and stays
/// expanded in multi-item burst cards across desktop, iOS, and Android.
pub fn synthesize_launch(
    thread: &str,
    title: &str,
    state: &str,
    reply: &str,
    error: &str,
    thread_status: &str,
) -> Option<InstantCard> {
    synthesize_inner(thread, title, state, reply, error, thread_status, true)
}

fn synthesize_inner(
    thread: &str,
    title: &str,
    state: &str,
    reply: &str,
    error: &str,
    thread_status: &str,
    is_launch: bool,
) -> Option<InstantCard> {
    if thread.is_empty() { return None }
    let title = title.trim();
    let (reply, loop_warn) = if is_launch {
        crate::agents::launch::strip_loop_note(reply, thread)
    } else {
        (reply, None)
    };
    let report_stopped = loop_warn.is_some();
    let fallback_head = || if title.is_empty() { format!("Thread `{thread}` completed.") } else { format!("{title} completed.") };
    if state == "failed" {
        if thread_status == "limit" && !report_stopped { return None }
        let head = if title.is_empty() { format!("Thread `{thread}` failed") } else { format!("**{title}** failed") };
        let detail = if !error.trim().is_empty() { error.trim() } else { reply.trim() };
        let body = brief::told(thread, detail, brief::SHORT);
        let mut text = if body.is_empty() { head } else { format!("{head}\n{body}") };
        if let Some(warn) = loop_warn {
            text.push_str("\n\n");
            text.push_str(&warn);
        }
        let kind = if report_stopped { "needs_you" } else { "failed" };
        return Some(InstantCard { kind, ref_key: format!("thread:{thread}"), text, report_stopped });
    }
    if state == "interrupted" {
        let warn = loop_warn?;
        let head = if title.is_empty() { format!("Thread `{thread}` was interrupted") } else { format!("**{title}** was interrupted") };
        let body = brief::told(thread, reply, brief::SHORT);
        let text = if body.is_empty() { format!("{head}\n\n{warn}") } else { format!("{head}\n{body}\n\n{warn}") };
        return Some(InstantCard { kind: "needs_you", ref_key: format!("thread:{thread}"), text, report_stopped: true });
    }
    if state != "completed" && !(state == "waits" && report_stopped) { return None }
    if !report_stopped && !matches!(thread_status, "" | "done") {
        return None;
    }
    let reply = reply.trim();
    if reply.is_empty() {
        let warn = loop_warn?;
        return Some(InstantCard {
            kind: "needs_you",
            ref_key: format!("thread:{thread}"),
            text: format!("{}\n\n{warn}", fallback_head()),
            report_stopped: true,
        });
    }

    // Deterministic noise filter: recurring leads and unchanged holds stay silent,
    // except when launch reports just stopped at the loop cap (main chat must still see the warning).
    let lead1 = first_lines(reply, 1, 240);
    let lead1_norm = lead1.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let quiet = super::gate::quiet_report(&lead1)
        || (lead1_norm.starts_with("nothing new") && lead1_norm.contains("still ") && !lead1_norm.contains('?'))
        || super::gate::tally_only(reply)
        || (reply.chars().count() <= 320 && super::gate::quiet_report(&first_lines(reply, 2, 320)));
    if quiet {
        let warn = loop_warn?;
        return Some(InstantCard {
            kind: "needs_you",
            ref_key: format!("thread:{thread}"),
            text: format!("{}\n\n{warn}", fallback_head()),
            report_stopped: true,
        });
    }

    let (next_idx, explicit_next) = match extract_explicit_next(reply) {
        Some((i, s)) => (Some(i), s),
        None => (None, String::new()),
    };
    let next = if !explicit_next.is_empty() {
        explicit_next
    } else {
        crate::present::home::next(reply)
    };
    let found = substantive_lines(reply, next_idx);
    let lines: Vec<String> = found.iter().map(|(_, l)| l.clone()).collect();
    let low = reply.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let low_lead = lines.iter().take(2).cloned().collect::<Vec<_>>().join(" ").to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let (rel_ref, pr_ref, commit_ref) = extract_github_refs(reply);

    let (base_kind, ref_key) = if let Some(r) = rel_ref.filter(|_| has_release_signal(&low)) {
        ("release", r)
    } else if has_landed_signal(&low) {
        let rk = pr_ref.or(commit_ref).unwrap_or_else(|| format!("thread:{thread}"));
        ("landed", rk)
    } else if !next.is_empty() && has_needs_you_signal(&low_lead) {
        ("needs_you", format!("thread:{thread}"))
    } else {
        ("completed", format!("thread:{thread}"))
    };
    let kind = if report_stopped { "needs_you" } else { base_kind };

    let mut headline = lines.first().cloned().unwrap_or_default();
    if headline.is_empty() {
        headline = fallback_head();
    } else if !ref_key.starts_with("thread:") && !title.is_empty() && headline.chars().count() < 28 && !headline.to_lowercase().contains(&title.to_lowercase()) {
        headline = format!("**{title}** — {headline}");
    }

    let next_norm = next.trim().to_ascii_lowercase();
    // what follows the headline, whole blocks of it: a line that leads to a list is not told without it
    let after = found.first().map_or(0, |(i, _)| i + 1);
    let rest: Vec<&str> = reply.lines().enumerate().skip(after)
        .filter(|(i, l)| Some(*i) != next_idx && (next_norm.is_empty() || strip_md_prefix(l).trim().to_ascii_lowercase() != next_norm))
        .map(|(_, l)| l).collect();
    let b = brief::brief(&rest, brief::BODY);
    if brief::ends_in_colon(&headline) && b.text.is_empty() { headline.push_str(" see the report."); }
    let mut body = b.text;
    let cut = b.cut || headline.ends_with(" see the report.");

    let checks = crate::present::home::checks(reply);
    let combined = format!("{headline}\n{body}");
    if !checks.is_empty() && !card_mentions_checks(&combined) {
        let tag = if checks == "passed" { "Checks passed." } else { "Checks failed." };
        if body.is_empty() { body = tag.into(); } else { body.push_str("\n\n"); body.push_str(tag); } // (a line of its own, not the last bullet's)
    }

    let mut text = headline.clone();
    if !body.is_empty() {
        text.push('\n');
        text.push_str(&body);
    }
    if cut { text.push_str("\n\n"); text.push_str(&brief::more(thread, &b.left)); }
    if !next.is_empty() && headline.trim().to_ascii_lowercase() != next_norm {
        text.push_str(if text.contains('\n') { "\n\nNext: " } else { "\nNext: " });
        text.push_str(next.trim());
    }
    if let Some(warn) = loop_warn {
        text.push_str("\n\n");
        text.push_str(&warn);
    }
    Some(InstantCard { kind, ref_key, text, report_stopped })
}
fn contains_id(text: &str, id: &str) -> bool {
    if id.is_empty() { return false }
    let is_id_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '~');
    for (idx, _) in text.match_indices(id) {
        let before_ok = text[..idx].chars().next_back().map_or(true, |c| !is_id_char(c));
        let after_ok = text[idx + id.len()..].chars().next().map_or(true, |c| !is_id_char(c));
        if before_ok && after_ok { return true }
    }
    false
}
/// Extract up to `max_lines` non-empty cleaned lines, truncated to `max_chars`.
pub fn first_lines(text: &str, max_lines: usize, max_chars: usize) -> String {
    if max_lines == 0 || max_chars == 0 { return String::new() }
    let mut lines: Vec<String> = vec![];
    for raw in text.lines() {
        let cleaned = raw.trim().trim_start_matches(['#', '*', '-', '>', ' ']).trim().replace('\t', " ");
        if !cleaned.is_empty() {
            lines.push(cleaned);
            if lines.len() >= max_lines { break }
        }
    }
    let joined = lines.join("\n");
    if joined.chars().count() > max_chars {
        format!("{}…", take_chars(&joined, max_chars.saturating_sub(1)))
    } else {
        joined
    }
}
/// Done.facts: what a finished thread's reply gives the person to act on, on one line (the person, 2026-12-01: "bub doesn't report enough info"): the
/// pull requests and commits it names (with their links when it gave them), how its checks went, and the decision it leaves them ("Next: …").
/// The same reading the Inbox rows have (present/home.rs). "" when the reply says none of it.
pub fn facts(reply: &str) -> String {
    use crate::present::home;
    let mut parts: Vec<String> = home::refs(reply, "").iter().map(|r| { let (l, u) = (r["label"].as_str().unwrap_or(""), r["url"].as_str().unwrap_or("")); if u.is_empty() { l.to_string() } else { format!("{l} ({u})") } }).collect();
    match home::checks(reply) { "passed" => parts.push("checks passed".into()), "failed" => parts.push("checks failed".into()), _ => {} }
    let next = home::next(reply); if !next.is_empty() { parts.push(format!("Next: {next}")) }
    parts.join(" \u{b7} ")
}
/// Plain fallback tell for a completion that went untold past `FALLBACK_AFTER`: title, link, the first lines of the reply and its facts (`facts`).
pub fn fallback_text(title: &str, reply: &str, thread: &str) -> String {
    let title = if title.trim().is_empty() { thread } else { title.trim() };
    let link = ref_uri("thread", thread);
    let preview = brief::told(thread, reply, brief::SHORT);
    let facts = facts(reply);
    let mut out = format!("Finished: {title} ({link})");
    if !preview.is_empty() { out.push('\n'); out.push_str(&preview); }
    // a fact the preview already says in full is not said twice
    if !facts.is_empty() && !preview.contains(&facts) { out.push('\n'); out.push_str(&facts); }
    out
}

/// Parse any `launch::note` turn-end header (`completed`, `finished its turn and waits for an answer`,
/// `failed`, `was interrupted`), returning `(thread, title, state)`.
fn launch_report_status(text: &str) -> Option<(String, String, &'static str)> {
    let first = text.lines().next()?;
    let rest = first.strip_prefix("[Backplane] Launched thread \"")?;
    for (suffix, state) in [
        (") completed", "completed"),
        (") finished its turn and waits for an answer", "waits"),
        (") failed", "failed"),
        (") was interrupted", "interrupted"),
    ] {
        let Some(end) = rest.rfind(suffix) else { continue };
        let tail = &rest[end + suffix.len()..];
        if !matches!(tail, "" | ":" | ".") { continue }
        let open = rest[..end].rfind(" (")?;
        let title = rest[..open].strip_suffix('"')?;
        let thread = &rest[open + 2..end];
        if !thread.is_empty() {
            return Some((thread.to_string(), title.to_string(), state));
        }
    }
    None
}
fn launch_report_status_of(body: &Body) -> Option<(String, String, &'static str)> {
    let (th, title, state) = launch_report_status(&body.text).or_else(|| launch_report_status(&body.mail.head))?;
    let from = body.mail.from.strip_prefix("thread:").filter(|f| crate::net::far::is(f) && crate::net::far::local(f) == th);
    Some((from.map_or(th, str::to_string), title, state))
}
/// Whether a launch report says that a turn of its thread ended (and not that it asks the person something)
pub(super) fn launch_ended(body: &Body) -> Option<()> { launch_report_status_of(body).map(|_| ()) }
/// Thread id of any launch report `done_admit` handles (completed finishes, plus failed/interrupted/question
/// turns that tripped the 20-turn suspension cap).
pub(super) fn launch_report_thread_of(body: &Body) -> Option<String> {
    let (th, _, state) = launch_report_status_of(body)?;
    if state != "completed" {
        let raw_reply = body.text.split_once('\n').map(|(_, r)| r).unwrap_or("").trim();
        crate::agents::launch::strip_loop_note(raw_reply, &th).1?;
    }
    Some(th)
}
/// Done.items: the owner's open batch
fn items(v: &str) -> Vec<Value> { serde_json::from_str::<Value>(v).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default() }
/// Done.line: one item as the plain digest has it
fn line(i: &Value) -> String {
    let (title, sum, th) = (i["title"].as_str().unwrap_or(""), i["summary"].as_str().unwrap_or(""), i["thread"].as_str().unwrap_or(""));
    let title = if title.is_empty() { th } else { title };
    let facts = i["facts"].as_str().unwrap_or("");
    format!("{title}{} ({}){}", if sum.is_empty() { " finished".to_string() } else { format!(": {sum}") }, ref_uri("thread", th), if facts.is_empty() { String::new() } else { format!(" \u{2014} {facts}") })
}
/// The build the person runs: the hub's own build folder (`<date>-<time>-<commit>`), "" when it is not one
pub fn running_build() -> String {
    std::env::current_exe().ok().and_then(|p| p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().to_string())).filter(|n| n.matches('-').count() >= 2).unwrap_or_default()
}
const DONE_HEAD: &str = "[Private mailroom: threads ended a turn. Each item below is a thread (launched or user-requested) that ended a turn; most recurring-lead turn-ends are progress, not news. The person's rules in <owner_preferences> (pref.fewer-progress-notes among them) rule here: speak only when something landed on main, was released for them to try, a non-PR deliverable/user-requested thread actually finished (local firmware build, CAD/PDF render, hardware BOM, local analysis/task with no PR/commit/release ref), or something needs their decision, approval or answer. Never use completed for intermediate progress turns of recurring software leads. For each item, thread_read it if unsure. If one is material, call tell_person ONCE with the key given below, its kind (landed, release, completed or needs_you) and its ref (owner/repo#N merged, commit:owner/repo@sha, release:owner/repo@tag published, thread:<id> local or <link>~<id> completed, ask:<id> open: the hub verifies it and refuses a tell without one). Write like a crisp push notification (at most 3 short lines): line 1 is a punchy headline naming what changed for them and its ref (never just \"finished\" or the thread's title); line 2 is concrete details + test/check result + whether it is in their running build (use a full absolute path under its project folder for any file); optional line 3 starts with \"Next:\" if a decision or follow-up is waiting. Each item's line below ends with the refs, check result and Next the hub read from its reply: verify them with thread_read and use them. A bare one-liner that names no change and no ref is not a report. If nothing is material, end silently with no tell: that is the right outcome. Never tell \"nothing landed\", \"nothing to try\", \"still waiting\", \"in review\", \"queued\" or \"rebased\": the hub refuses it. Material updates are collected and go out together; needs_you goes at once.]\n";

impl<'a> Ctx<'a> {
    /// Done.admit (Mail.route, the owner's inbound launch or `triage-end:` completion/failure):
    /// synthesizes a crisp push notification card in pure Rust, with no LLM round-trip, and puts it in the tell batch.
    /// Workers' subthreads, duplicate turns and quiet/no-change reports stay silent.
    pub fn done_admit(&mut self, body: &Body, bot: &str) -> Option<Step> {
        let m = &body.mail;
        // Only the room itself sends a synthesis. Its stable mail id survives
        // owner redelivery and never consumes a member's turn token.
        if m.kind == "launch" && !m.r#ref.is_empty() && m.from.strip_prefix("room:") == Some(m.r#ref.as_str()) {
            let mut cs = self.owner_claim(&m.id);
            if !self.setting(&item_key(&m.id), "").is_empty() {
                self.replay(&cs);
                return Some(Step { cs, outs: vec![] });
            }
            let key = format!("instant:{}", self.id("done"));
            let text = format!("{}\n{}", take_chars(&body.text, 600), ref_uri("room", &m.r#ref));
            let entry = json!({"key":key,"kind":"completed","ref":m.from,"text":text,"lane":"","at":self.now});
            cs.push(set(item_key(&m.id), &key, self.now));
            self.replay(&cs);
            return Some(Step { cs, outs: vec![] }.cat(self.tell_collect(bot, entry)));
        }
        let (thread, title, state, source) = if m.kind == "launch" {
            let (th, ti, st) = launch_report_status_of(body)?;
            if st != "completed" {
                let raw_reply = body.text.split_once('\n').map(|(_, r)| r).unwrap_or("").trim();
                if crate::agents::launch::strip_loop_note(raw_reply, &th).1.is_none() {
                    return None;
                }
            }
            (th, ti, st, "launch")
        } else if triage_end_thread_of_id(&m.id).is_some() {
            let Some((th, ti, st)) = triage_end_status(m, &body.text) else {
                let mut cs = self.owner_claim(&m.id);
                if self.setting(&item_key(&m.id), "").is_empty() { cs.push(set(item_key(&m.id), "ignored", self.now)); }
                self.replay(&cs);
                return Some(Step { cs, outs: vec![] });
            };
            if m.at >= 1_700_000_000 && self.now.saturating_sub(m.at) > TRIAGE_END_STALE_SECS {
                let mut cs = self.owner_claim(&m.id);
                if self.setting(&item_key(&m.id), "").is_empty() { cs.push(set(item_key(&m.id), "stale", self.now)); }
                self.replay(&cs);
                return Some(Step { cs, outs: vec![] });
            }
            (th, ti, st, "triage-end")
        } else {
            return None;
        };
        if !self.setting(&item_key(&m.id), "").is_empty() {
            let cs = self.owner_claim(&m.id);
            self.replay(&cs);
            return Some(Step { cs, outs: vec![] });
        }
        let title = if title.is_empty() { self.th(&thread).title } else { title };
        let body_reply = body.text.split_once('\n').map(|(_, r)| r).unwrap_or("").trim();
        let (last_reply, last_error) = self.f.last.get(&thread).map(|l| (l.0.as_str(), l.1.as_str())).unwrap_or(("", ""));
        // A launch report carries its own reply, even when empty. Looking up a
        // previous assistant message would announce it again for an empty turn.
        let reply = if source == "launch" {
            body_reply
        } else if !last_reply.trim().is_empty() {
            last_reply
        } else {
            body_reply
        };
        let error = if source == "launch" {
            ""
        } else if !last_error.trim().is_empty() {
            last_error
        } else if state == "failed" {
            body_reply
        } else {
            ""
        };
        let thread_status = self.f.status.get(&thread).map(String::as_str).unwrap_or("");
        // Replayed triage mail can be the only record of a completed turn
        // when the local thread has no turn history yet.
        let thread_status = if source == "triage-end" && thread_status == "idle" && last_reply.is_empty() { "" } else { thread_status };
        // The report of another machine's turn end can come before that machine's mirror shows the end, or after it shows a later one: gate.rs `tell_fate` judges it
        let thread_status = if crate::net::far::is(&thread) && matches!(thread_status, "running" | "idle" | "failed") { "" } else { thread_status };
        let turn_tok = self.thread_turn_token(&thread);
        let mut cs = self.owner_claim(&m.id);

        // Also consume reports already in the outbox, or sent with launch
        // reporting re-enabled. Falling through would start private triage.
        if thread_status == "swarm" || self.w.swarm_member(&thread) {
            cs.push(set(item_key(&m.id), "quiet", self.now));
            self.replay(&cs);
            return Some(Step { cs, outs: vec![] });
        }

        let has_loop_warn = source == "launch" && crate::agents::launch::strip_loop_note(reply, &thread).1.is_some();

        if self.is_actively_viewed(&thread) && !has_loop_warn {
            cs.push(set(item_key(&m.id), "viewed", self.now));
            if !turn_tok.is_empty() {
                cs.push(set(told_at_key(bot, &thread), &format!("{}:{turn_tok}", self.now), self.now));
            }
            if !m.conv.is_empty() {
                let seen = self.w.mail.conv(&m.conv).last.max(m.at);
                cs.push(json!({"$":"MailMarked","bot":bot,"conv":m.conv,"status":"done","seen":seen,"until":0,"at":self.now}));
            }
            cs.extend(self.drop_done_for_thread(bot, &thread));
            cs.extend(self.mark_thread_read(&thread));
            self.replay(&cs);
            return Some(Step { cs, outs: vec![] });
        }

        // An older machine's hub, or one that did not know the parent yet, still files a worker's subthread
        if source == "triage-end" && self.worker_owned(&thread) {
            cs.push(set(item_key(&m.id), "worker", self.now));
            self.replay(&cs);
            return Some(Step { cs, outs: vec![] });
        }

        let card_opt = if source == "launch" {
            synthesize_launch(&thread, &title, state, reply, error, thread_status)
        } else {
            synthesize(&thread, &title, state, reply, error, thread_status)
        };
        let Some(mut card) = card_opt else {
            cs.push(set(item_key(&m.id), "quiet", self.now));
            self.replay(&cs);
            return Some(Step { cs, outs: vec![] });
        };

        let report_stopped = source == "launch" && card.report_stopped;
        let mut is_thread_ref = card.ref_key.starts_with("thread:");
        let end = if state == "failed" { "failed" } else { "ok" };
        let last = self.setting(&end_key(bot, &thread), "");
        let mut last = last.split(':'); let was = last.next().unwrap_or("");
        let [was_at, was_seq] = [(); 2].map(|_| last.next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0));
        let (at, seq) = made(m);
        // mail can come newest first; two of one second are told apart by their sequence when both have one
        let older = at < was_at || at == was_at && seq > 0 && was_seq > 0 && seq < was_seq;
        let mut ref_dup = if is_thread_ref {
            // an older end is no news after a newer one. With no turn token to tell turns apart, the other outcome is another turn, and a newer end
            // takes the place of a card that still waits
            let another = turn_tok.is_empty() && (was != end || (at, seq) > (was_at, was_seq) && self.tell_waits(bot, &thread));
            older || source == "triage-end" && self.told_recently(bot, &thread) && !another
        } else {
            !self.setting(&private_told_key(bot, &card.ref_key), "").is_empty()
        };
        if report_stopped && ref_dup {
            if !is_thread_ref {
                card.ref_key = format!("thread:{thread}");
                is_thread_ref = true;
            }
            ref_dup = false;
        }
        // `item_key(&m.id)` already deduplicates exact mail redelivery; do not let a stale
        // mirror turn token or an earlier triage report suppress a genuine suspension warning.
        let turn_dup = !report_stopped && !turn_tok.is_empty() && self.told_same_turn(bot, &thread, &turn_tok);
        if ref_dup || turn_dup {
            cs.push(set(item_key(&m.id), "dedup", self.now));
            self.replay(&cs);
            return Some(Step { cs, outs: vec![] });
        }

        let key = format!("instant:{}", self.id("done"));
        let mut entry = json!({
            "key": key,
            "ref": card.ref_key,
            "thread": thread,
            "projectId": self.th(&thread).project,
            "text": card.text,
            "lane": "",
            "kind": card.kind,
            "at": self.now,
            "turn": turn_tok,
            "title": title,
            "source": source,
            "older": older,
            "done": true,
        });
        if report_stopped {
            entry["reportStopped"] = json!(true);
        }

        cs.push(set(item_key(&m.id), &key, self.now));
        let tok_val = if turn_tok.is_empty() { self.now.to_string() } else { format!("{}:{turn_tok}", self.now) };
        cs.push(set(told_at_key(bot, &thread), &tok_val, self.now));
        if !older { cs.push(set(end_key(bot, &thread), &format!("{end}:{at}:{seq}"), self.now)); }
        if is_thread_ref {
            cs.push(set(private_told_key(bot, &card.ref_key), &format!("turn:{}:{turn_tok}", self.now), self.now));
        } else {
            cs.push(set(private_told_key(bot, &card.ref_key), &key, self.now));
        }
        self.replay(&cs);
        Some(Step { cs, outs: vec![] }.cat(self.tell_collect(bot, entry)))
    }
    /// Whether `thread` was already told on `cur_tok` specifically.
    fn told_same_turn(&self, bot: &str, thread: &str, cur_tok: &str) -> bool {
        if cur_tok.is_empty() { return false }
        let val = self.setting(&told_at_key(bot, thread), "");
        val.split_once(':').is_some_and(|(_, tok)| !tok.is_empty() && tok == cur_tok)
    }
    /// Whether `thread` was already told on its current turn (or within cooldown when no turn token is available).
    fn told_recently(&self, bot: &str, thread: &str) -> bool {
        let val = self.setting(&told_at_key(bot, thread), "");
        if val.is_empty() { return false }
        let (at, tok) = val.split_once(':')
            .map(|(a, t)| (a.parse::<u64>().unwrap_or(0), t))
            .unwrap_or_else(|| (val.parse::<u64>().unwrap_or(0), ""));
        let cur_tok = self.thread_turn_token(thread);
        if !tok.is_empty() && !cur_tok.is_empty() {
            tok == cur_tok
        } else {
            at > 0 && self.now.saturating_sub(at) < COOLDOWN
        }
    }
    /// Update open `done.batch` and `done.pending` entries for `thread` in place with newer completion content;
    /// if the item was already claimed by a running lane, detach it into `done.batch` so a follow-up lane judges the new turn.
    pub(super) fn done_refresh_in_place(&mut self, bot: &str, thread: &str, title: &str, reply: &str) -> Step {
        if bot.is_empty() || thread.is_empty() { return Step::none() }
        let sum = first_lines(reply, 1, 200);
        let preview = first_lines(reply, 3, 300);
        let turn_tok = self.thread_turn_token(thread);
        let live_until = self.live_done_lane_until(bot);
        let next_due = (self.now + FALLBACK_AFTER).max(if live_until > 0 { live_until + FALLBACK_AFTER } else { 0 });
        let mut cs = vec![];
        let mut xs = items(&self.setting(&batch_key(bot), "[]"));
        let mut xs_changed = false;
        for i in &mut xs {
            if i["thread"].as_str() == Some(thread) {
                if let Some(o) = i.as_object_mut() {
                    if !title.trim().is_empty() { o.insert("title".into(), json!(title.trim())); }
                    if !sum.is_empty() { o.insert("summary".into(), json!(sum)); }
                    if !turn_tok.is_empty() { o.insert("turn".into(), json!(turn_tok)); }
                    o.insert("at".into(), json!(self.now));
                    xs_changed = true;
                }
            }
        }
        let mut pend = items(&self.setting(&pending_key(bot), "[]"));
        let mut pend_changed = false;
        let mut detached: Option<(String, String, String)> = None;
        for p in &mut pend {
            if p["thread"].as_str() == Some(thread) {
                let assigned = p["lane"].as_str().unwrap_or("");
                if !xs_changed && !assigned.is_empty() {
                    let inp = p["input"].as_str().unwrap_or("").to_string();
                    let src = p["source"].as_str().unwrap_or("triage-end").to_string();
                    let cur_title = if !title.trim().is_empty() { title.trim().to_string() } else { p["title"].as_str().unwrap_or("").to_string() };
                    if let Some(o) = p.as_object_mut() {
                        if !title.trim().is_empty() { o.insert("title".into(), json!(title.trim())); }
                        if !preview.is_empty() { o.insert("summary".into(), json!(preview)); }
                        if !turn_tok.is_empty() { o.insert("turn".into(), json!(turn_tok)); }
                        o.insert("at".into(), json!(self.now));
                        o.insert("due_at".into(), json!(next_due));
                        o.insert("lane".into(), json!(""));
                        pend_changed = true;
                    }
                    detached = Some((inp, src, cur_title));
                } else if let Some(o) = p.as_object_mut() {
                    if !title.trim().is_empty() { o.insert("title".into(), json!(title.trim())); }
                    if !preview.is_empty() { o.insert("summary".into(), json!(preview)); }
                    if !turn_tok.is_empty() { o.insert("turn".into(), json!(turn_tok)); }
                    pend_changed = true;
                }
            }
        }
        if let Some((inp, src, cur_title)) = detached {
            xs.push(json!({"input":inp,"conv":"","thread":thread,"title":cur_title,"summary":sum,"source":src,"turn":turn_tok,"at":self.now}));
            xs_changed = true;
            if self.setting(&due_key(bot), "").is_empty() {
                cs.push(set(due_key(bot), &(self.now + WINDOW).to_string(), self.now));
            }
        }
        if xs_changed { cs.push(set(batch_key(bot), &jshow(json!(xs)), self.now)); }
        if pend_changed { cs.push(set(pending_key(bot), &jshow(json!(pend)), self.now)); }
        if !cs.is_empty() { self.replay(&cs); }
        Step { cs, outs: vec![] }
    }
    /// Latest stall deadline across live done lanes for `bot` (0 when none is running within grace).
    pub(super) fn live_done_lane_until(&self, bot: &str) -> u64 {
        if bot.is_empty() { return 0 }
        self.w.mail.live_runs().filter(|r| {
            r.bot == bot && self.private_is(&r.thread)
                && !self.setting(&lane_key(&r.thread), "").is_empty()
                && self.th(&r.thread).turn == "running"
                && self.now.saturating_sub(r.at) < LANE_STALL_AFTER
        }).map(|r| r.at + LANE_STALL_AFTER).max().unwrap_or(0)
    }
    /// Whether `bot` currently has a live done lane still running inside its grace window.
    pub(super) fn has_live_done_lane(&self, bot: &str) -> bool { self.live_done_lane_until(bot) > 0 }
    fn pending_item_expired(&self, i: &Value, batch: &[Value], live_lane: bool) -> bool {
        let d = i["due_at"].as_u64().unwrap_or(0);
        if d == 0 || self.now < d { return false }
        let lane_empty = i["lane"].as_str().unwrap_or("").is_empty();
        let th = i["thread"].as_str().unwrap_or("");
        if lane_empty && live_lane && !th.is_empty() && batch.iter().any(|b| b["thread"].as_str() == Some(th)) {
            return false;
        }
        true
    }
    /// Remove any stale `mail.private.done.batch` / `done.pending` entries for `thread` when the person is actively viewing it.
    pub(super) fn drop_done_for_thread(&self, bot: &str, thread: &str) -> Vec<Value> {
        if bot.is_empty() || thread.is_empty() { return vec![] }
        let mut cs = vec![];
        let mut batch = items(&self.setting(&batch_key(bot), "[]"));
        let blen = batch.len();
        batch.retain(|i| {
            let hit = i["thread"].as_str() == Some(thread);
            if hit {
                if let Some(inp) = i["input"].as_str().filter(|s| !s.is_empty()) {
                    cs.push(set(item_key(inp), "viewed", self.now));
                }
            }
            !hit
        });
        if batch.len() != blen {
            cs.push(set(batch_key(bot), &jshow(json!(batch)), self.now));
            if batch.is_empty() { cs.push(set(due_key(bot), "", self.now)); }
        }
        let mut pend = items(&self.setting(&pending_key(bot), "[]"));
        let plen = pend.len();
        pend.retain(|i| {
            let hit = i["thread"].as_str() == Some(thread);
            if hit {
                if let Some(inp) = i["input"].as_str().filter(|s| !s.is_empty()) {
                    cs.push(set(item_key(inp), "viewed", self.now));
                }
            }
            !hit
        });
        if pend.len() != plen {
            cs.push(set(pending_key(bot), &jshow(json!(pend)), self.now));
        }
        cs
    }
    /// Done.flush: a batch whose window is over becomes one private lane (Private.spawn) that owes one tell_person
    pub fn done_flush(&mut self, bot: &str) -> Step { self.done_flush_inner(bot, false) }
    /// Flush any queued finishes immediately (used when a running mailcoord lane ends while completions arrived).
    pub fn done_flush_now(&mut self, bot: &str) -> Step { self.done_flush_inner(bot, true) }
    fn done_flush_inner(&mut self, bot: &str, force: bool) -> Step {
        if bot.is_empty() { return Step::none() }
        if !force {
            let due: u64 = self.setting(&due_key(bot), "").parse().unwrap_or(0);
            if due == 0 || self.now < due { return Step::none() }
        }
        let mut xs = items(&self.setting(&batch_key(bot), "[]"));
        if force && xs.is_empty() { return Step::none() }
        let mut cs = vec![set(batch_key(bot), "[]", self.now), set(due_key(bot), "", self.now)];
        if xs.is_empty() || self.triage_thread().is_empty() { self.replay(&cs); return Step { cs, outs: vec![] } }
        let mut viewed_threads: Vec<String> = vec![];
        xs.retain(|i| {
            let th = i["thread"].as_str().unwrap_or("");
            if !self.is_actively_viewed(th) { return true }
            if let Some(inp) = i["input"].as_str().filter(|s| !s.is_empty()) {
                cs.push(set(item_key(inp), "viewed", self.now));
            }
            let tok = i["turn"].as_str().filter(|t| !t.is_empty()).map(str::to_string).unwrap_or_else(|| self.thread_turn_token(th));
            if !tok.is_empty() {
                cs.push(set(told_at_key(bot, th), &format!("{}:{tok}", self.now), self.now));
            }
            if !viewed_threads.iter().any(|x| x == th) {
                viewed_threads.push(th.to_string());
                cs.extend(self.mark_thread_read(th));
            }
            false
        });
        if !viewed_threads.is_empty() {
            let mut pend = items(&self.setting(&pending_key(bot), "[]"));
            let plen = pend.len();
            pend.retain(|p| !viewed_threads.iter().any(|th| p["thread"].as_str() == Some(th.as_str())));
            if pend.len() != plen {
                cs.push(set(pending_key(bot), &jshow(json!(pend)), self.now));
            }
        }
        if xs.is_empty() { self.replay(&cs); return Step { cs, outs: vec![] } }
        for i in &mut xs {
            if let Some(th) = i["thread"].as_str().filter(|t| !t.is_empty()).map(str::to_string) {
                let th_title = self.th(&th).title;
                if !th_title.trim().is_empty() {
                    if let Some(o) = i.as_object_mut() { o.insert("title".into(), json!(th_title)); }
                }
                if let Some(last_r) = self.f.last.get(&th).map(|l| l.0.as_str()).filter(|s| !s.trim().is_empty()) {
                    let s = first_lines(last_r, 1, 200);
                    if !s.is_empty() {
                        if let Some(o) = i.as_object_mut() { o.insert("summary".into(), json!(s)); }
                    }
                    // the refs, the checks and the decision its reply names: the lane starts from them, and the plain digest says them
                    let fx = facts(last_r);
                    if !fx.is_empty() { if let Some(o) = i.as_object_mut() { o.insert("facts".into(), json!(fx)); } }
                }
            }
        }
        let mut turns = serde_json::Map::new();
        for i in &xs {
            if let Some(th) = i["thread"].as_str().filter(|t| !t.is_empty()) {
                let tok = i["turn"].as_str().filter(|t| !t.is_empty()).map(str::to_string).unwrap_or_else(|| self.thread_turn_token(th));
                if !tok.is_empty() { turns.insert(th.to_string(), json!(tok)); }
            }
        }
        let id = self.id("done"); let key = format!("done:{id}");
        let build = running_build();
        let list: String = xs.iter().map(|i| {
            let th = i["thread"].as_str().unwrap_or("");
            let proj_id = self.th(th).project;
            let proj_root = self.w.projects.get(&proj_id).filter(|(_, r, rem)| !rem && !r.is_empty()).map(|(_, r, _)| r.as_str()).unwrap_or("");
            let proj = if proj_root.is_empty() { String::new() } else { format!(" · project {proj_root}") };
            format!("- {}{} · input {}\n", line(i), proj, i["input"].as_str().unwrap_or(""))
        }).collect();
        let note = format!("{DONE_HEAD}tell_person key: {key}\nRunning hub build: {}\n\nFinished ({}):\n{list}", if build.is_empty() { "unknown (check with the person's build folder)".to_string() } else { build }, xs.len());
        for i in &xs { cs.push(set(item_key(i["input"].as_str().unwrap_or("")), &key, self.now)) }
        self.replay(&cs);
        let spawn = self.private_spawn(bot, &format!("done-batch:{id}"), &note);
        let lane = spawn.cs.iter().find(|e| e["$"] == "ThreadCreated").and_then(|e| e["id"].as_str()).unwrap_or("").to_string();
        let mut own = vec![set(lane_key(&lane), &jshow(json!({"key":key,"turns":turns})), self.now)];
        let mut pend = items(&self.setting(&pending_key(bot), "[]"));
        if !pend.is_empty() && !lane.is_empty() {
            let mut changed = false;
            for p in &mut pend {
                let inp = p["input"].as_str().unwrap_or("");
                let th = p["thread"].as_str().unwrap_or("");
                if xs.iter().any(|i| i["input"].as_str() == Some(inp) || (!th.is_empty() && i["thread"].as_str() == Some(th))) {
                    if let Some(o) = p.as_object_mut() {
                        o.insert("lane".into(), json!(lane));
                        let old_due = o.get("due_at").and_then(Value::as_u64).unwrap_or(0);
                        o.insert("due_at".into(), json!(old_due.max(self.now + LANE_STALL_AFTER)));
                        changed = true;
                    }
                }
            }
            if changed { own.push(set(pending_key(bot), &jshow(json!(pend)), self.now)); }
        }
        self.replay(&own);
        cs.append(&mut own);
        Step { cs, outs: vec![] }.cat(spawn)
    }
    /// Clear pending fallback entries when `tell_person` handles them.
    pub fn done_pending_clear(&mut self, bot: &str, lane: &str, r: Option<&super::gate::Ref>, text: &str) -> Vec<Value> {
        let mut pend = items(&self.setting(&pending_key(bot), "[]"));
        if pend.is_empty() { return vec![] }
        let is_done_lane = !lane.is_empty() && !self.setting(&lane_key(lane), "").is_empty();
        let mut cleared_threads: Vec<String> = vec![];
        let mut keep = vec![];
        let any_named = r.is_none() && pend.iter().any(|i| contains_id(text, i["thread"].as_str().unwrap_or("")));
        for i in pend.drain(..) {
            let th = i["thread"].as_str().unwrap_or("").to_string();
            let remove = match r {
                Some(super::gate::Ref::Thread { id }) => th == id.as_str() && (!is_done_lane || i["lane"].as_str() == Some(lane)),
                _ if any_named => !th.is_empty() && contains_id(text, &th),
                _ => !lane.is_empty() && i["lane"].as_str() == Some(lane),
            };
            if remove {
                if !th.is_empty() && !cleared_threads.contains(&th) { cleared_threads.push(th); }
            } else {
                keep.push(i);
            }
        }
        if cleared_threads.is_empty() {
            return vec![];
        }
        let mut cs = vec![set(pending_key(bot), &jshow(json!(keep)), self.now)];
        for th in cleared_threads {
            let tok = self.lane_turn_token(lane, &th);
            let val = if tok.is_empty() { self.now.to_string() } else { format!("{}:{tok}", self.now) };
            cs.push(set(told_at_key(bot, &th), &val, self.now));
        }
        cs
    }
    /// Done.lane.end: a done lane that ended (any end) settles its pending entries and queued fallbacks:
    /// a cleanly completed lane removes all its remaining entries and any queued `tell.batch` fallbacks from itself (it chose silence; no fallback digest);
    /// a failed/interrupted lane restores `at + FALLBACK_AFTER` so untold finishes recover via the gated fallback.
    pub fn done_lane_end(&mut self, lane: &str, state: &str) -> Option<Step> {
        let owed = self.setting(&lane_key(lane), ""); if owed.is_empty() { return None }
        if !["completed", "failed", "interrupted"].contains(&state) { return Some(Step::none()) }
        if !self.setting(&handed_key(lane), "").is_empty() { return Some(Step::none()) }
        let mut cs = vec![set(handed_key(lane), &self.now.to_string(), self.now)];
        let bot = self.private_owner(lane);
        let mut pend = items(&self.setting(&pending_key(&bot), "[]"));
        if !pend.is_empty() {
            let mut changed = false;
            let mut next_pend = vec![];
            for mut p in pend.drain(..) {
                if p["lane"].as_str() == Some(lane) {
                    if state == "completed" {
                        changed = true;
                        continue;
                    }
                    let base = p["at"].as_u64().unwrap_or(self.now);
                    let target_due = base + FALLBACK_AFTER;
                    if p["due_at"].as_u64() != Some(target_due) {
                        if let Some(o) = p.as_object_mut() { o.insert("due_at".into(), json!(target_due)); changed = true; }
                    }
                }
                next_pend.push(p);
            }
            if changed { cs.push(set(pending_key(&bot), &jshow(json!(next_pend)), self.now)); }
        }
        if state == "completed" {
            let mut tb = items(&self.setting(&super::gate::batch_key(&bot), "[]"));
            let tb_len = tb.len();
            let mut stripped_threads: Vec<String> = vec![];
            tb.retain(|i| {
                let drop = i["fallback"].as_bool().unwrap_or(false) && i["lane"].as_str() == Some(lane);
                if drop {
                    if let Some(th) = i["thread"].as_str().filter(|t| !t.is_empty()) {
                        let s = th.to_string();
                        if !stripped_threads.contains(&s) { stripped_threads.push(s); }
                    }
                }
                !drop
            });
            if tb.len() != tb_len {
                cs.push(set(super::gate::batch_key(&bot), &jshow(json!(tb)), self.now));
                if tb.is_empty() { cs.push(set(super::gate::due_key(&bot), "", self.now)); }
                for th in stripped_threads {
                    cs.push(set(fallback_at_key(&bot, &th), "", self.now));
                }
            }
        }
        self.replay(&cs);
        // Gate.tell: the hub's own digest names no verified landing, release or ask, so it is never told (Nov 20: 56 "Done: …" digests reached the person): a lane
        // that has something material tells it with tell_person and its ref; silence is the right end
        Some(Step { cs, outs: vec![] })
    }
    /// the owners with a done batch whose window is over (waiting if another done lane is still running inside its grace window)
    pub fn done_due(&self) -> Vec<String> {
        let ub = self.uber_bot(); let due: u64 = self.setting(&due_key(&ub), "").parse().unwrap_or(0);
        if ub.is_empty() || due == 0 || self.now < due || self.has_live_done_lane(&ub) { vec![] } else { vec![ub] }
    }
    /// the owners with an untold completion whose fallback deadline has expired
    pub fn done_fallback_due(&self) -> Vec<String> {
        let ub = self.uber_bot();
        if ub.is_empty() { return vec![] }
        let batch = items(&self.setting(&batch_key(&ub), "[]"));
        let live_lane = self.has_live_done_lane(&ub);
        let due = items(&self.setting(&pending_key(&ub), "[]")).iter().any(|i| self.pending_item_expired(i, &batch, live_lane));
        if due { vec![ub] } else { vec![] }
    }
    /// Route any completion still untold past its deadline through `gate::refusal()` and the 30-minute tell batch.
    pub fn done_fallback_flush(&mut self, bot: &str, verified: &std::collections::HashMap<String, Result<(), String>>) -> Step {
        if bot.is_empty() { return Step::none() }
        let pend = items(&self.setting(&pending_key(bot), "[]"));
        if pend.is_empty() { return Step::none() }
        let batch_snap = items(&self.setting(&batch_key(bot), "[]"));
        let live_lane = self.has_live_done_lane(bot);
        let (mut expired, mut keep) = (vec![], vec![]);
        for i in pend {
            if self.pending_item_expired(&i, &batch_snap, live_lane) { expired.push(i); } else { keep.push(i); }
        }
        if expired.is_empty() { return Step::none() }
        let mut cs = vec![set(pending_key(bot), &jshow(json!(keep)), self.now)];
        let mut batch = batch_snap;
        let blen = batch.len();
        batch.retain(|b| !expired.iter().any(|e| !e["thread"].as_str().unwrap_or("").is_empty() && e["thread"] == b["thread"]));
        if batch.len() != blen {
            cs.push(set(batch_key(bot), &jshow(json!(batch)), self.now));
            if batch.is_empty() { cs.push(set(due_key(bot), "", self.now)); }
        }
        self.replay(&cs);
        let mut st = Step { cs, outs: vec![] };
        for i in expired {
            let thread = i["thread"].as_str().unwrap_or("");
            let lane = i["lane"].as_str().unwrap_or("");
            let source = i["source"].as_str().unwrap_or("");
            let input = i["input"].as_str().unwrap_or("");
            if thread.is_empty() { continue }
            if self.is_actively_viewed(thread) {
                let mut mark = self.mark_thread_read(thread);
                if !input.is_empty() { mark.push(set(item_key(input), "viewed", self.now)); }
                let tok = self.thread_turn_token(thread);
                if !tok.is_empty() { mark.push(set(told_at_key(bot, thread), &format!("{}:{tok}", self.now), self.now)); }
                if !mark.is_empty() {
                    self.replay(&mark);
                    st = st.cat(Step { cs: mark, outs: vec![] });
                }
                continue;
            }
            if source == "triage-end" && self.told_recently(bot, thread) { continue }
            let th_title = self.th(thread).title;
            let title = if !th_title.trim().is_empty() { th_title } else { i["title"].as_str().unwrap_or("").to_string() };
            let reply = self.f.last.get(thread).map(|l| l.0.as_str()).filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| i["summary"].as_str().unwrap_or(""));
            let check = verified.get(thread).cloned().unwrap_or_else(|| Err("thread verification unavailable".into()));
            let proof: super::gate::Proof = Some((super::gate::Ref::Thread { id: thread.to_string() }, check));
            let text = fallback_text(&title, reply, thread);
            let fb_key = if input.is_empty() { format!("done-fallback:{thread}:{}", self.now) } else { format!("done-fallback:{input}") };
            match self.tell_gate_as(bot, lane, &text, &fb_key, "completed", &proof, true) {
                Ok((told, due)) if due > 0 && !told.cs.is_empty() => {
                    let tok = self.thread_turn_token(thread);
                    let val = if tok.is_empty() { self.now.to_string() } else { format!("{}:{tok}", self.now) };
                    let mark = vec![
                        set(told_at_key(bot, thread), &val, self.now),
                        set(fallback_at_key(bot, thread), &val, self.now),
                    ];
                    self.replay(&mark);
                    st = st.cat(Step { cs: mark, outs: vec![] }).cat(told);
                }
                Ok(_) => {}
                Err(_) if !input.is_empty() => {
                    let mark = vec![set(item_key(input), "refused", self.now)];
                    self.replay(&mark);
                    st = st.cat(Step { cs: mark, outs: vec![] });
                }
                Err(_) => {}
            }
        }
        st
    }
}

/// Earliest pending timer deadline across done batch, fallback guarantees, and tell batch (0 = none),
/// computed completely off-lock from a snapshot of live private run threads and the CoW `DiskMap`.
pub fn next_deadline_from(bot: &str, live_private_run_threads: &[String], settings: &crate::ckpt::DiskMap) -> u64 {
    if bot.is_empty() { return 0 }
    let mut best = 0u64;
    let mut consider = |v: u64| { if v > 0 && (best == 0 || v < best) { best = v; } };
    let live_done = live_private_run_threads.iter().any(|th| {
        settings.get(&lane_key(th)).is_some_and(|v| !v.is_empty())
    });
    if !live_done {
        consider(settings.get(&due_key(bot)).and_then(|v| v.parse().ok()).unwrap_or(0));
    }
    consider(settings.get(&super::gate::due_key(bot)).and_then(|v| v.parse().ok()).unwrap_or(0));
    if let Some(raw) = settings.get(&pending_key(bot)) {
        for i in items(&raw) {
            consider(i["due_at"].as_u64().unwrap_or(0));
        }
    }
    best
}

/// Earliest pending timer deadline across done batch, fallback guarantees, and tell batch (0 = none).
pub fn next_deadline(w: &crate::bots::world::World, bot: &str) -> u64 {
    if bot.is_empty() { return 0 }
    let live_private: Vec<String> = w.mail.live_runs()
        .filter(|r| r.bot == bot && w.private_is(&r.thread))
        .map(|r| r.thread.clone())
        .collect();
    next_deadline_from(bot, &live_private, &w.settings)
}

impl Bots {
    /// Done.tick: the minute tick, and the timer a batch's first finish sets, flush what is due
    pub async fn done_tick(self: &Arc<Self>) { self.done_tick_at(now_s()).await }
    pub async fn done_tick_at(self: &Arc<Self>, now: u64) {
        if crate::copy::on() { return }
        self.loops_tick_at(now).await;
        // Cheap pre-check outside `bots.world` using an O(1) `DiskMap` Arc clone so idle minutes
        // skip `decide_at()` / `facts_from()` / `model.read()` completely, with zero DiskMap preads under `bots.world`.
        let (live_bot_threads, settings) = {
            let w = self.world_read().await;
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            (bots, w.settings.clone())
        };
        let (ub, _) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
        if ub.is_empty() { return }
        let ub_thread = live_bot_threads.get(&ub).cloned().unwrap_or_default();
        let done_due_at: u64 = settings.get(&due_key(&ub)).and_then(|v| v.parse().ok()).unwrap_or(0);
        let done_due = done_due_at > 0 && now >= done_due_at;
        let tell_due_at: u64 = settings.get(&super::gate::due_key(&ub)).and_then(|v| v.parse().ok()).unwrap_or(0);
        let tell_due = tell_due_at > 0 && now >= tell_due_at;
        let pending_raw = settings.get(&pending_key(&ub)).map(|v| v.into_owned()).unwrap_or_else(|| "[]".into());
        let pending_items = items(&pending_raw);
        let mut expired_ids: Vec<String> = vec![];
        for i in &pending_items {
            let d = i["due_at"].as_u64().unwrap_or(0);
            if d > 0 && now >= d {
                if let Some(th) = i["thread"].as_str().filter(|t| !t.is_empty()) {
                    let s = th.to_string();
                    if !expired_ids.contains(&s) { expired_ids.push(s); }
                }
            }
        }
        if !done_due && !tell_due && expired_ids.is_empty() {
            return;
        }
        let mut report: Vec<String> = vec![];
        let mut preload_keys: Vec<String> = vec![
            batch_key(&ub),
            due_key(&ub),
            pending_key(&ub),
            super::gate::batch_key(&ub),
            super::gate::due_key(&ub),
            super::gate::last_key(&ub),
            super::gate::last_urgent_key(&ub),
        ];
        let preload_item = |preload_keys: &mut Vec<String>, i: &Value, th_override: Option<&str>| {
            let th = th_override.unwrap_or_else(|| i["thread"].as_str().unwrap_or(""));
            if !th.is_empty() {
                preload_keys.push(told_at_key(&ub, th));
                preload_keys.push(fallback_at_key(&ub, th));
                preload_keys.push(end_key(&ub, th));
                preload_keys.push(private_told_key(&ub, &format!("thread:{th}")));
            }
            if let Some(inp) = i["input"].as_str().filter(|s| !s.is_empty()) {
                preload_keys.push(item_key(inp));
                preload_keys.push(private_told_key(&ub, &format!("done-fallback:{inp}")));
            }
            if let Some(lane) = i["lane"].as_str().filter(|s| !s.is_empty()) {
                preload_keys.push(lane_key(lane));
                preload_keys.push(handed_key(lane));
                let inp_k = format!("mail.private.input.{lane}");
                if let Some(linp) = settings.get(&inp_k).filter(|v| !v.is_empty()) {
                    preload_keys.push(Ctx::triage_key(&ub, &linp));
                }
                preload_keys.push(inp_k);
                preload_keys.push(super::escalate::said_key(lane));
            }
            if let Some(r) = i["ref"].as_str().filter(|s| !s.is_empty()) {
                preload_keys.push(private_told_key(&ub, r));
            }
            if let Some(k) = i["key"].as_str().filter(|s| !s.is_empty()) {
                preload_keys.push(private_told_key(&ub, k));
            }
        };
        for i in &pending_items {
            if let Some(th) = i["thread"].as_str().filter(|t| !t.is_empty()) {
                let s = th.to_string();
                if !report.contains(&s) { report.push(s); }
                preload_keys.push(private_told_key(&ub, &format!("done-fallback:{th}:{now}")));
            }
            preload_item(&mut preload_keys, i, None);
        }
        let batch_raw = settings.get(&batch_key(&ub)).map(|v| v.into_owned()).unwrap_or_else(|| "[]".into());
        for i in items(&batch_raw) {
            if let Some(th) = i["thread"].as_str().filter(|t| !t.is_empty()) {
                let s = th.to_string();
                if !report.contains(&s) { report.push(s); }
            }
            preload_item(&mut preload_keys, &i, None);
        }
        // the threads a due batch tells of: each card is checked against what its thread does now (gate.rs `tell_moot`)
        if tell_due {
            let tell_raw = settings.get(&super::gate::batch_key(&ub)).map(|v| v.into_owned()).unwrap_or_else(|| "[]".into());
            for i in items(&tell_raw) {
                let s = super::gate::card_thread(&i).to_string();
                if !s.is_empty() && !report.contains(&s) { report.push(s.clone()); }
                preload_item(&mut preload_keys, &i, (!s.is_empty()).then_some(s.as_str()));
            }
        }
        let expired_threads: Vec<(String, bool)> = if expired_ids.is_empty() {
            vec![]
        } else {
            // Check private_is + triage_thread match off-lock so zero DiskMap preads happen under `bots.world`.
            let pre_internal: Vec<(String, bool)> = expired_ids.into_iter().map(|th| {
                let is_priv = th.strip_prefix("mailcoord-")
                    .and_then(|r| r.strip_prefix(ub.as_str()))
                    .is_some_and(|r| r.starts_with('-'))
                    && settings.get(&format!("mail.private.owner.{th}")).as_deref() == Some(ub.as_str());
                let is_triage_th = !ub_thread.is_empty() && ub_thread == th;
                (th, is_priv || is_triage_th)
            }).collect();
            let w = self.world_read().await;
            let origins = w.ub.settings.get(&format!("uber.origins.{}", w.uid())).cloned().unwrap_or_default();
            pre_internal.into_iter().map(|(th, already)| {
                let is_far_chat = th.contains('~') && origins.split(' ').any(|m| {
                    if m.is_empty() { return false }
                    let (l, t) = (w.ub_link(m), w.bound_thread(m));
                    !l.is_empty() && !t.is_empty() && format!("{l}~{t}") == th
                });
                let internal = already || w.mail.run_of(&th).is_some() || is_far_chat;
                (th, internal)
            }).collect()
        };
        let mut verified = std::collections::HashMap::new();
        for (th, internal) in expired_threads {
            let res = if internal {
                Err("it is an internal mailroom or coordinator thread".into())
            } else {
                super::gate::verify(&self.hub, &super::gate::Ref::Thread { id: th.clone() }, now).await
            };
            verified.insert(th, res);
        }
        let outs = self.decide_acc_at_extra_preload(&report, &[], &preload_keys, true, now, None, |c| ((), {
            let mut st = Step::none();
            for b in c.done_due() { let s = c.done_flush(&b); st = st.cat(s); }
            for b in c.done_fallback_due() { let s = c.done_fallback_flush(&b, &verified); st = st.cat(s); }
            for b in c.tell_due() { let s = c.tell_flush(&b); st = st.cat(s); }
            st
        })).await.1;
        self.perform(outs).await;
        self.arm_done_timer().await;
    }
    /// Arm `done_timer` for the earliest pending batch, fallback, or tell deadline.
    pub(crate) async fn arm_done_timer(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let (live_bot_threads, live_mailcoord, settings) = {
            let w = self.world_read().await;
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            let live_mailcoord: Vec<(String, String)> = w.mail.live_runs()
                .filter(|r| r.thread.starts_with("mailcoord-"))
                .map(|r| (r.bot.clone(), r.thread.clone()))
                .collect();
            (bots, live_mailcoord, w.settings.clone())
        };
        let (ub, _) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
        if ub.is_empty() { return }
        let live_private: Vec<String> = live_mailcoord.into_iter()
            .filter(|(bot, th)| {
                bot == &ub
                    && th.strip_prefix("mailcoord-")
                        .and_then(|r| r.strip_prefix(ub.as_str()))
                        .is_some_and(|r| r.starts_with('-'))
                    && settings.get(&format!("mail.private.owner.{th}")).as_deref() == Some(ub.as_str())
            })
            .map(|(_, th)| th)
            .collect();
        let due = next_deadline_from(&ub, &live_private, &settings);
        self.done_timer(due);
    }
    /// Done.timer: once a batch opens, a flush when its window is over (the minute tick covers a restart in between)
    pub(super) fn done_timer(self: &Arc<Self>, due: u64) {
        if crate::copy::on() || due == 0 { return }
        loop {
            let cur = self.done_timer_at.load(std::sync::atomic::Ordering::Acquire);
            if cur != 0 && cur <= due { return }
            if self.done_timer_at.compare_exchange(cur, due, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_ok() { break }
        }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let now = now_s();
            let wait = if due > now {
                std::time::Duration::from_secs(due - now) + std::time::Duration::from_millis(200)
            } else {
                std::time::Duration::from_secs(1)
            };
            tokio::time::sleep(wait).await;
            let Some(b) = me.upgrade() else { return };
            let _ = b.done_timer_at.compare_exchange(due, 0, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire);
            b.done_tick().await
        });
    }
}

