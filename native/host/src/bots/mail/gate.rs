//! The tell gate (Nov 20, the person: "I'm getting 30 billion KiCad messages, please fix that"; pref.fewer-progress-notes). Busy lead threads end a turn every few
//! minutes, and each end reached the person as a tell_person saying "nothing landed, nothing to try, still waiting on …". The person hears only what is material:
//! a landing on main or a release they can try (`landed`, `release`), a finished non-PR deliverable or user-requested thread with no PR/commit/release ref (`completed`),
//! or a decision, approval or blocker that needs them (`needs_you`). This is decided here, by the hub, not only by the lanes' briefs:
//! - `refusal`: a tell whose words amount to no change ("nothing landed", "nothing to try", "still testing", "queued", "rebased", …), or whose words do not
//!   back its kind, is refused; the lane is told why and nothing is posted.
//! - `quiet_report`: a launched thread's turn-end report that opens with no-change words never becomes a done lane at all.
//! - Batch: material tells and finished threads' cards (done.rs) are collected per owner and go out as ONE message: `HOLD` seconds after the first one, and at least
//!   `spacing` after the last such message. A `needs_you` goes at once (with whatever is collected), but never sooner than `GAP` seconds after the last one.
//! No message text or address is logged here.
use super::{escalate::private_told_key, route::{jshow, Ctx, Step}};
use serde_json::{json, Value};

/// Gate.hold: seconds the first collected tell waits for others that finish with it (Dec 24: with no hold, 40 workers' finishes were 40 messages in two minutes)
pub const HOLD: u64 = 30;
/// Gate.spacing: least seconds between two messages of collected tells; `SPACING_FEWER` when the person asked for fewer (pref.fewer-progress-notes: one in 30 minutes)
pub const SPACING: u64 = 300;
pub const SPACING_FEWER: u64 = 1800;
/// Gate.unknown: seconds a card waits for the hub to know whose thread it is about; past it, it is told rather than lost
pub const UNKNOWN: u64 = 600;
/// Gate.gap: burst guard in seconds between consecutive urgent `needs_you` pushes (first goes immediately)
pub const GAP: u64 = 10;
fn set(k: String, v: &str, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
pub fn batch_key(bot: &str) -> String { format!("mail.private.tell.batch.{bot}") }
pub fn due_key(bot: &str) -> String { format!("mail.private.tell.due.{bot}") }
pub fn last_key(bot: &str) -> String { format!("mail.private.tell.last.{bot}") }
pub fn last_urgent_key(bot: &str) -> String { format!("mail.private.tell.last_urgent.{bot}") }
fn said_key(lane: &str) -> String { format!("mail.private.said.{lane}") }

/// Words that say nothing happened the person can use. Lowercase, straight apostrophes. A second layer only: a tell first needs a verified `Ref` (below).
const NO_CHANGE: &[&str] = &[
    "nothing landed", "nothing has landed", "nothing new", "nothing to try", "nothing's been", "nothing has been released", "nothing is released", "nothing released",
    "nothing changed", "nothing has changed", "nothing was merged", "nothing merged", "nothing yet", "no change", "unchanged", "no new results", "no results yet",
    "no news", "no update", "still waiting", "still testing", "still running", "still nothing", "still isn't", "still hasn't", "still not ", "still in progress",
    "still being", "still on hold", "still going", "still an ", "not on main yet", "isn't on main yet", "not landed yet", "isn't landed", "not landed", "hasn't landed", "has not landed",
    "isn't merged", "not merged", "hasn't merged", "queued", "rebased", "rebasing", "waiting its turn", "waiting on its", "is landing now", "landing now",
    "in review", "being reviewed", "under review", "awaiting review", "prep step only", "groundwork only",
    // Nov 20 afternoon: the notes that reached the person after #1437 (gate.rs laws: the_notes_that_leaked_after_1437_are_refused)
    "nothing for you", "nothing here needs", "nothing needs you", "nothing needs your", "nothing to do", "nothing to decide", "no decision needed", "nothing for you to",
    "next in line", "in line to land", "waiting behind", "waiting for a free", "is waiting on", "are waiting on", "is waiting for", "are waiting for", "on hold", "paused",
    "correction", "corrected", "internal only", "only reviews", "no new release", "isn't released", "not released yet", "isn't published", "not published",
    "unpublished", "staged but", "being written", "being built", "being tested", "being rerun", "heads-up", "i'll tell you when", "i'll tell you once",
    "will tell you when", "once it lands", "when it lands", "once it's on main", "once it's live", "once it's released", "todo digest", "morning summary",
];
/// Words a landing or release tell must have
const LANDED: &[&str] = &["landed", "merged", "on main", "released", "release", "in your build", "in your running build", "shipped", "published", "is live", "is out"];
/// Words a tell that needs the person must have
const NEEDS: &[&str] = &["?", "your call", "decide", "decision", "approve", "approval", "need you", "needs you", "needs your", "need your", "blocked", "blocker",
    "your answer", "confirm", "choose", "pick ", "your ok", "sign in", "log in", "password", "permission", "waiting on you"];
/// Words that a turn-end report asks the person something (narrower than NEEDS: a lead's "passed my decision to the lanes" asks nothing)
const ASKS: &[&str] = &["?", "needs your", "need your", "needs you", "need you", "your answer", "your call", "your approval", "your ok", "waiting on you", "yours to make"];
/// Gate.recent: a landing or release older than this is not news (a lane citing an old merge in a status note)
pub const RECENT: u64 = 2 * 86400;

fn norm(t: &str) -> String { t.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'") }
fn has(t: &str, ws: &[&str]) -> Option<String> { ws.iter().find(|w| t.contains(**w)).map(|w| w.trim().to_string()) }

/// Gate.kind: what a tell is: a landing on main, a release to try, a finished non-PR deliverable, or something that needs the person now
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Landed, Release, Completed, NeedsYou }
impl Kind {
    pub fn parse(s: &str) -> Option<Kind> { match s.trim() { "landed" => Some(Kind::Landed), "release" => Some(Kind::Release), "completed" => Some(Kind::Completed), "needs_you" => Some(Kind::NeedsYou), _ => None } }
    #[cfg(test)]
    pub fn urgent(self) -> bool { self == Kind::NeedsYou }
}

/// Gate.ref: the one thing a tell is about, which the hub checks before anything is told: a pull request merged to its repository's default branch, a commit
/// on it, a published release, a completed thread (local `<id>` or mirrored `<link>~<id>`), or an ask open in the hub. A tell without one is not told.
#[derive(Clone, PartialEq, Debug)]
pub enum Ref { Pr { repo: String, n: u64 }, Commit { repo: String, sha: String }, Release { repo: String, tag: String }, Thread { id: String }, Ask { id: String } }
fn repo_ok(r: &str) -> bool { let mut p = r.split('/'); matches!((p.next(), p.next(), p.next()), (Some(o), Some(n), None) if !o.is_empty() && !n.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))) }
fn tag_ok(t: &str) -> bool { !t.is_empty() && t.len() <= 120 && t.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c)) }
fn thread_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 120
        && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.~".contains(c))
        && match id.split_once('~') { Some((l, r)) => !l.is_empty() && !r.is_empty() && !r.contains('~'), None => true }
}
impl Ref {
    /// `owner/repo#N` or a pull URL; `commit:owner/repo@sha`; `release:owner/repo@tag` or a release-tag URL; `thread:<id>` or `backplane://thread/<id>`; `ask:<id>`
    pub fn parse(s: &str) -> Result<Ref, String> {
        let s = s.trim(); let bad = || Err(format!("ref must be owner/repo#N (a merged pull request), commit:owner/repo@sha (a commit on main), release:owner/repo@tag (a published release), thread:<id> (a completed thread) or ask:<id> (an open ask), not \"{}\"", take(s, 80)));
        let s2 = s.strip_prefix("https://github.com/").or_else(|| s.strip_prefix("pr:")).unwrap_or(s);
        if let Some(id) = s.strip_prefix("ask:") { let id = id.trim(); return if !id.is_empty() && id.len() <= 120 && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c)) { Ok(Ref::Ask { id: id.into() }) } else { bad() } }
        if let Some(id) = s.strip_prefix("thread:").or_else(|| s.strip_prefix("backplane://thread/")) {
            let id = id.trim().trim_end_matches('/');
            return if thread_id_ok(id) { Ok(Ref::Thread { id: id.into() }) } else { bad() };
        }
        if let Some(r) = s.strip_prefix("commit:") { let Some((repo, sha)) = r.split_once('@') else { return bad() }; let sha = sha.to_lowercase();
            return if repo_ok(repo) && (7..=40).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit()) { Ok(Ref::Commit { repo: repo.into(), sha }) } else { bad() } }
        if let Some(r) = s.strip_prefix("release:") { let Some((repo, tag)) = r.split_once('@') else { return bad() };
            return if repo_ok(repo) && tag_ok(tag) { Ok(Ref::Release { repo: repo.into(), tag: tag.into() }) } else { bad() } }
        if let Some((repo, tag)) = s2.split_once("/releases/tag/") { return if repo_ok(repo) && tag_ok(tag) { Ok(Ref::Release { repo: repo.into(), tag: tag.into() }) } else { bad() } }
        let (repo, n) = if let Some((r, n)) = s2.split_once("/pull/") { (r, n) } else if let Some((r, n)) = s2.split_once('#') { (r, n) } else { return bad() };
        match n.trim_end_matches('/').parse::<u64>() { Ok(n) if n > 0 && repo_ok(repo) => Ok(Ref::Pr { repo: repo.into(), n }), _ => bad() }
    }
    /// the told key: one tell per landed PR, commit, release, or ask; for `Ref::Thread`, dedup is scoped to the current turn / cooldown (not permanent).
    pub fn key(&self) -> String { match self { Ref::Pr { repo, n } => format!("pr:{repo}#{n}"), Ref::Commit { repo, sha } => format!("commit:{repo}@{}", take(sha, 10)), Ref::Release { repo, tag } => format!("release:{repo}@{tag}"), Ref::Thread { id } => format!("thread:{id}"), Ref::Ask { id } => format!("ask:{id}") } }
    fn fits(&self, k: Kind) -> bool { matches!((self, k), (Ref::Pr { .. } | Ref::Commit { .. }, Kind::Landed) | (Ref::Release { .. }, Kind::Release) | (Ref::Thread { .. }, Kind::Completed) | (Ref::Ask { .. }, Kind::NeedsYou)) }
    /// the text names what it is about: the PR's number, the commit's short sha, the release's tag (an ask or thread is linked by the hub, so no words are asked of it)
    fn named(&self, t: &str) -> bool {
        match self {
            Ref::Pr { n, .. } => { let n = n.to_string(); [format!("#{n}"), format!("/pull/{n}")].iter().any(|w| t.match_indices(w.as_str()).any(|(i, _)| !t[i + w.len()..].starts_with(|c: char| c.is_ascii_digit()))) }
            Ref::Commit { sha, .. } => t.contains(&sha[..7]), Ref::Release { tag, .. } => t.contains(&tag.to_lowercase()), Ref::Thread { .. } | Ref::Ask { .. } => true,
        }
    }
}
fn take(s: &str, n: usize) -> String { s.chars().take(n).collect() }

/// Gate.proof: what the hub found about a tell's ref before the gate ran (`verify`): None, no ref given; Some(Err), the check refused it
pub type Proof = Option<(Ref, Result<(), String>)>;

/// Gate.refusal: why a tell is not material (None: it may go out). Default deny: a kind, a ref the hub verified (merged, on main, published, completed or open), and words
/// that name it and say no no-change status.
pub fn refusal(kind: &str, text: &str, proof: &Proof) -> Option<String> {
    let Some(k) = Kind::parse(kind) else { return Some("kind must be landed (merged to main), release (a build or release the person can try now), completed (a finished non-PR deliverable or user-requested thread with no PR/commit/release ref) or needs_you (a decision, approval or blocker only the person can resolve). Anything else is not told.".into()) };
    let t = norm(text);
    if let Some(w) = has(&t, NO_CHANGE) { return Some(format!("refused: \"{w}\" is a no-change status. The person hears only landings, releases they can try, finished deliverables, and what needs them; progress, waiting, review, queues, corrections and rebases stay private. Drop the status words and tell only the material item, or end silently.")) }
    let Some((r, checked)) = proof else { return Some("refused: a tell must give ref: the merged pull request (owner/repo#N), the commit on main (commit:owner/repo@sha), the published release (release:owner/repo@tag), the completed thread (thread:<id>) or the open ask (ask:<id>) it is about. Without one nothing is told; end silently.".into()) };
    if !r.fits(k) { return Some(format!("refused: a {kind} tell needs a {} ref, not {}.", match k { Kind::Landed => "merged pull request or commit", Kind::Release => "release", Kind::Completed => "completed thread", Kind::NeedsYou => "open ask" }, r.key())) }
    if let Err(why) = checked { return Some(format!("refused: {} is not verified: {why}. Only what is merged, published, completed or open is told.", r.key())) }
    if !r.named(&t) { return Some(format!("refused: the text must name {} (its number, short sha or tag).", r.key())) }
    match k {
        Kind::Landed | Kind::Release if has(&t, LANDED).is_none() => Some("refused: a landed or release tell must say what landed on main or what was released for the person to try.".into()),
        Kind::NeedsYou if has(&t, NEEDS).is_none() => Some("refused: a needs_you tell must name the decision, approval or blocker and what the person should answer.".into()),
        _ => None,
    }
}
/// Gate.verify.pr: `gh api repos/R/pulls/N --jq '[(.merged_at // "" | if . == "" then 0 else fromdateiso8601 end), .base.ref, .base.repo.default_branch] | map(tostring) | join(" ")'`
pub fn pr_landed(out: &str, now: u64) -> Result<(), String> {
    let f: Vec<&str> = out.split_whitespace().collect();
    let (Some(at), Some(base), Some(main)) = (f.first().and_then(|a| a.parse::<u64>().ok()), f.get(1), f.get(2)) else { return Err("GitHub did not say".into()) };
    if at == 0 { return Err("it is not merged".into()) } if base != main { return Err(format!("it merged into {base}, not {main}")) }
    if now.saturating_sub(at) > RECENT { return Err("it merged more than two days ago: not news".into()) } Ok(())
}
/// Gate.verify.commit: `gh api repos/R/compare/<default>...<sha> --jq .status` (behind or identical: the commit is on the default branch)
pub fn commit_landed(status: &str) -> Result<(), String> { match status.trim() { "behind" | "identical" => Ok(()), "" => Err("GitHub did not say".into()), s => Err(format!("it is not on the default branch ({s})")) } }
/// Gate.verify.release: `gh api repos/R/releases/tags/T --jq '[.draft, (.published_at // "" | if . == "" then 0 else fromdateiso8601 end)] | map(tostring) | join(" ")'`
pub fn release_out(out: &str, now: u64) -> Result<(), String> {
    let f: Vec<&str> = out.split_whitespace().collect();
    match (f.first().copied(), f.get(1).and_then(|a| a.parse::<u64>().ok())) {
        (Some("false"), Some(at)) if at > 0 => if now.saturating_sub(at) > RECENT { Err("it was published more than two days ago: not news".into()) } else { Ok(()) },
        (Some("true"), _) => Err("it is a draft, not published".into()), _ => Err("GitHub has no such release".into()),
    }
}
/// Gate.quiet: a launched thread's turn-end report whose first line says no change, and asks nothing of the person, is no finish to tell
pub fn quiet_report(summary: &str) -> bool {
    let t = norm(summary);
    // Match a status at the start, not a deliverable that mentions waiting
    // (e.g. "Fixed the hang while waiting for the build").
    let lead = t.trim_start_matches(['*', '_', ' ', '#', '-', '>']);
    let lead = lead.strip_prefix("i'm ").or_else(|| lead.strip_prefix("i am ")).or_else(|| lead.strip_prefix("i'll ")).unwrap_or(lead);
    let progress = ["waiting", "wait for", "awaiting", "standing by", "stand by", "acknowledged",
        "monitoring", "watching for", "checking in", "in progress", "work in progress"]
        .iter().any(|word| lead.strip_prefix(word).is_some_and(|rest| !rest.starts_with(char::is_alphanumeric)));
    if !progress && !partial_count(lead) && has(&t, NO_CHANGE).is_none() { return false }
    let stripped = t
        .replace("nothing here needs your", "")
        .replace("nothing here needs you", "")
        .replace("nothing needs your", "")
        .replace("nothing needs you", "");
    has(&stripped, ASKS).is_none()
}

/// "8 of 15 reviewers have finished; waiting for the remaining 6": it opens with a count short of its total and waits for the rest of it ("3 of 5 tests
/// failed while waiting for the device" does not). `lead` is normalized (`norm`).
fn partial_count(lead: &str) -> bool {
    let waits = ["waiting for ", "waiting on "].iter().any(|w| lead.match_indices(w).any(|(i, _)| {
        let rest = &lead[i + w.len()..]; let rest = rest.strip_prefix("the ").unwrap_or(rest);
        rest.starts_with(|c: char| c.is_ascii_digit()) || ["remaining", "final", "rest", "last", "other"].iter().any(|w| rest.starts_with(w))
    }));
    let ws: Vec<&str> = lead.split_whitespace().collect();
    let num = |w: &str| w.trim_matches(|c: char| !c.is_ascii_digit()).parse::<u64>().ok();
    let short = |a: Option<u64>, b: Option<u64>| matches!((a, b), (Some(a), Some(b)) if a < b);
    let at = usize::from(ws.first().is_some_and(|w| w.ends_with(':'))); // "Progress: 8 of 15 …"
    waits && match ws.get(at..).unwrap_or(&[]) {
        [a, "of", b, ..] => short(num(a), num(b)),
        [w, ..] => w.split_once('/').is_some_and(|(a, b)| short(num(a), num(b))),
        [] => false,
    }
}
/// A worker's verdict counts for the thread that asked ("keep: 152, trim: 0, delete: 0"): nothing but tally words, file names and numbers.
pub fn tally_only(reply: &str) -> bool {
    const TALLY: &[&str] = &["keep", "kept", "trim", "trimmed", "delete", "deleted", "drop", "dropped", "skip", "skipped", "unsure", "total", "part", "parts", "and"];
    if reply.chars().count() > 600 { return false }
    let (mut counts, mut verdicts) = (0, 0);
    for w in norm(reply).split(|c: char| c.is_whitespace() || ",;:=|()[]{}\"*`_+\u{2013}\u{2014}".contains(c)) {
        let w = w.trim_matches(|c: char| matches!(c, '.' | '-' | '/'));
        if w.is_empty() { continue }
        if w.chars().all(|c| c.is_ascii_digit()) { counts += 1 }
        else if TALLY.contains(&w) { if !matches!(w, "part" | "parts" | "and" | "total") { verdicts += 1 } }
        else if !(w.ends_with(".jsonl") || w.ends_with(".json")) { return false }
    }
    counts >= 2 && verdicts >= 1
}

/// Gate.items: an owner's collected tells
fn items(v: &str) -> Vec<Value> { serde_json::from_str::<Value>(v).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default() }
fn num(s: String) -> u64 { s.parse().unwrap_or(0) }

impl<'a> Ctx<'a> {
    /// Gate.lines: the owner's reporting preferences, quoted back with a refusal so the lane sees the rule it broke
    fn report_prefs(&self, bot: &str) -> String {
        let mut ps: Vec<_> = self.w.mems.values().filter(|m| m.bot == bot && (m.kind == "pref" || m.key.starts_with("pref.")))
            .filter(|m| { let h = norm(&format!("{} {}", m.key, m.text)); ["notif", "progress", "report", "tell", "quiet", "fewer"].iter().any(|w| h.contains(w)) }).collect();
        ps.sort_by(|a, b| b.updated.cmp(&a.updated));
        ps.iter().take(3).map(|m| format!("\n- {}: {}", m.key, super::route::take_chars(&m.text, 400))).collect()
    }
    /// Current turn token for a thread (`last_entry`, falling back to `act:<activity>` when present, empty for mirrored/unknown threads which fall back to cooldown).
    pub(super) fn thread_turn_token(&self, id: &str) -> String {
        let t = self.th(id);
        if !t.last_entry.is_empty() { t.last_entry }
        else if t.activity > 0 { format!("act:{}", t.activity) }
        else { String::new() }
    }
    /// Turn token snapshotted on `lane` when it was spawned for `thread`, falling back to current `thread_turn_token`.
    pub(super) fn lane_turn_token(&self, lane: &str, thread: &str) -> String {
        if !lane.is_empty() {
            let raw = self.setting(&super::done::lane_key(lane), "");
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(tok) = v["turns"][thread].as_str().filter(|t| !t.is_empty()) {
                    return tok.to_string();
                }
            }
        }
        self.thread_turn_token(thread)
    }
    fn thread_already_told(&self, bot: &str, id: &str, rkey: &str, xs: &[Value], fallback: bool, cur_tok: &str) -> bool {
        let same_queued = xs.iter().any(|i| {
            if i["ref"] != rkey { return false }
            let entry_tok = i["turn"].as_str().unwrap_or("");
            let same_turn = entry_tok.is_empty() || cur_tok.is_empty() || entry_tok == cur_tok;
            if !same_turn { return false }
            fallback || !i["fallback"].as_bool().unwrap_or(false)
        });
        if same_queued { return true }
        let val = self.setting(&private_told_key(bot, rkey), "");
        if let Some(rest) = val.strip_prefix("turn:") {
            let (at_s, tok) = rest.split_once(':').unwrap_or((rest, ""));
            let at: u64 = at_s.parse().unwrap_or(0);
            if !tok.is_empty() && !cur_tok.is_empty() {
                if tok == cur_tok { return true }
            } else if at > 0 && self.now.saturating_sub(at) < super::done::COOLDOWN {
                return true;
            }
        } else if let Some(due_s) = val.strip_prefix("queued:") {
            let due: u64 = due_s.parse().unwrap_or(0);
            if due > 0 && self.now < due.saturating_add(super::done::COOLDOWN) { return true }
        }
        let has_queued_fallback = xs.iter().any(|i| i["fallback"].as_bool().unwrap_or(false) && i["thread"] == id);
        if fallback || !has_queued_fallback {
            let fb_val = self.setting(&super::done::fallback_at_key(bot, id), "");
            let (fb_at, fb_tok) = fb_val.split_once(':').map(|(a, t)| (a.parse::<u64>().unwrap_or(0), t))
                .unwrap_or_else(|| (fb_val.parse::<u64>().unwrap_or(0), ""));
            if fb_at > 0 && self.now.saturating_sub(fb_at) < super::done::COOLDOWN {
                if fb_tok.is_empty() || cur_tok.is_empty() || fb_tok == cur_tok {
                    return true;
                }
            }
        }
        false
    }
    /// Gate.tell (tell_person): a material tell, its ref verified (`proof`), joins the owner's batch; Err is the refusal, nothing posted. Ok carries when the
    /// batch goes out (0: no change, the ref was told already). The told key is the ref's, so one landing, release or ask is told once whatever key a lane gives.
    pub fn tell_gate(&mut self, lane: &str, text: &str, key: &str, kind: &str, proof: &Proof) -> Result<(Step, u64), String> {
        let bot = self.private_owner(lane);
        self.tell_gate_as(&bot, lane, text, key, kind, proof, false)
    }
    /// Internal tell gate allowing a fallback tell (`fallback = true`) when `lane` may be empty; real lane tells (`fallback = false`) replace queued fallbacks.
    pub(super) fn tell_gate_as(&mut self, bot: &str, lane: &str, text: &str, key: &str, kind: &str, proof: &Proof, fallback: bool) -> Result<(Step, u64), String> {
        if let Some(why) = refusal(kind, text, proof) { let p = self.report_prefs(bot); return Err(if p.is_empty() { why } else { format!("{why}\nThe person's rules:{p}") }) }
        let rkey = proof.as_ref().map(|(r, _)| r.key()).unwrap_or_default();
        let ref_parsed = proof.as_ref().map(|(r, _)| r);
        if let Some(Ref::Thread { id }) = ref_parsed {
            if self.worker_owned(id) { return Err(format!("refused: {rkey} reports to the thread that started it, not to the person. End silently.")) }
        }
        if kind != "needs_you" {
            if let Some(Ref::Thread { id }) = ref_parsed {
                if self.is_actively_viewed(id) {
                    let mut clr = if fallback { vec![] } else { self.done_pending_clear(bot, lane, ref_parsed, text) };
                    clr.extend(self.mark_thread_read(id));
                    if !clr.is_empty() { self.replay(&clr); }
                    return Ok((Step { cs: clr, outs: vec![] }, 0));
                }
            }
        }
        let cur_tok = match ref_parsed {
            Some(Ref::Thread { id }) => if fallback { self.thread_turn_token(id) } else { self.lane_turn_token(lane, id) },
            _ => String::new(),
        };
        let mut xs = items(&self.setting(&batch_key(bot), "[]"));
        let key_is_thread_ref = matches!(ref_parsed, Some(Ref::Thread { .. })) && (key == rkey || key.starts_with("thread:"));
        let key_already = !key_is_thread_ref && !self.setting(&private_told_key(bot, key), "").is_empty();
        let ref_already = match ref_parsed {
            Some(Ref::Thread { id }) => self.thread_already_told(bot, id, &rkey, &xs, fallback, &cur_tok),
            _ => !self.setting(&private_told_key(bot, &rkey), "").is_empty()
                || xs.iter().any(|i| i["ref"] == rkey.as_str() && !i["fallback"].as_bool().unwrap_or(false)),
        };
        if key_already || ref_already {
            let clr = if fallback { vec![] } else { self.done_pending_clear(bot, lane, ref_parsed, text) };
            if !clr.is_empty() { self.replay(&clr); return Ok((Step { cs: clr, outs: vec![] }, 0)) }
            return Ok((Step::none(), 0))
        }
        let now = self.now;
        let mut cs = vec![];
        let thread_id = match ref_parsed { Some(Ref::Thread { id }) => Some(id.as_str()), _ => None };
        let mut stripped_threads: Vec<String> = vec![];
        xs.retain(|i| {
            if i["reportStopped"] == true { return true }
            let is_fb = i["fallback"].as_bool().unwrap_or(false);
            let older_turn = thread_id.is_some() && i["ref"] == rkey.as_str() && {
                let entry_tok = i["turn"].as_str().unwrap_or("");
                !entry_tok.is_empty() && !cur_tok.is_empty() && entry_tok != cur_tok
            };
            let matches_lane = !fallback && !lane.is_empty() && i["lane"].as_str() == Some(lane);
            let matches_thread = !fallback && thread_id.is_some_and(|tid| i["thread"].as_str() == Some(tid));
            if (is_fb && (matches_lane || matches_thread)) || older_turn {
                if let Some(th) = i["thread"].as_str().filter(|t| !t.is_empty()) {
                    let s = th.to_string();
                    if !stripped_threads.contains(&s) { stripped_threads.push(s); }
                }
                false
            } else {
                true
            }
        });
        for th in stripped_threads {
            cs.push(set(super::done::fallback_at_key(bot, &th), "", now));
        }
        let due = self.tell_when(bot, kind);
        let mut entry = json!({"key":key,"ref":rkey,"text":text,"lane":lane,"kind":kind,"at":now});
        // Keep the source of a verified tell. The private lane itself has no project.
        match ref_parsed {
            Some(Ref::Thread { id }) => entry["projectId"] = json!(self.th(id).project),
            Some(Ref::Ask { id }) => {
                if let Some((thread, ..)) = self.w.asks.get(id) { entry["threadId"] = json!(thread); }
            }
            _ if !lane.is_empty() => {
                let input = self.setting(&format!("mail.private.input.{lane}"), "");
                let conv = self.setting(&Self::triage_key(bot, &input), "");
                if let Some(m) = self.w.mail.headers(&conv).iter().find(|m| m.id == input) {
                    if let Some(thread) = m.from.strip_prefix("thread:") { entry["threadId"] = json!(thread); }
                    entry["projectId"] = json!(self.w.mail.conv(&conv).project);
                } else {
                    let pending = items(&self.setting(&super::done::pending_key(bot), "[]"));
                    let mut threads = pending.iter().filter(|i| i["lane"] == lane).filter_map(|i| i["thread"].as_str());
                    if let Some(thread) = threads.next() {
                        if threads.all(|t| t == thread) { entry["threadId"] = json!(thread); }
                    }
                }
            }
            _ => {}
        }
        if let Some(o) = entry.as_object_mut() {
            if matches!(ref_parsed, Some(Ref::Thread { .. })) && !cur_tok.is_empty() {
                o.insert("turn".into(), json!(cur_tok));
            }
            if fallback {
                o.insert("fallback".into(), json!(true));
                if let Some(Ref::Thread { id }) = ref_parsed { o.insert("thread".into(), json!(id)); }
            }
        }
        xs.push(entry);
        cs.extend([set(batch_key(bot), &jshow(json!(xs)), now), set(due_key(bot), &due.to_string(), now)]);
        if !key_is_thread_ref {
            cs.push(set(private_told_key(bot, key), &format!("queued:{due}"), now));
        }
        if !fallback {
            let ref_val = match ref_parsed {
                Some(Ref::Thread { .. }) => format!("turn:{now}:{cur_tok}"),
                _ => format!("queued:{due}"),
            };
            cs.push(set(private_told_key(bot, &rkey), &ref_val, now));
            if !lane.is_empty() { cs.push(set(said_key(lane), &format!("queued:{key}"), now)); }
            cs.extend(self.done_pending_clear(bot, lane, ref_parsed, text));
        }
        self.replay(&cs);
        Ok((Step { cs, outs: vec![] }, due)) // the caller's tick sends what is due (`Bots::done_tick`): it reads the facts of every card in the batch
    }
    /// Gate.spacing: the person's own rule when they gave one
    fn tell_spacing(&self, bot: &str) -> u64 { if self.w.mems.contains_key(&crate::bots::world::mem_at(bot, "pref.fewer-progress-notes")) { SPACING_FEWER } else { SPACING } }
    /// Gate.when: when a tell of `kind` that joins the batch now goes out: at once when it needs the person, else with the open batch or as a new one
    fn tell_when(&self, bot: &str, kind: &str) -> u64 {
        let [last, last_u, open] = [last_key(bot), last_urgent_key(bot), due_key(bot)].map(|k| num(self.setting(&k, "")));
        if kind != "needs_you" { return if open > 0 { open } else { (self.now + HOLD).max(last + self.tell_spacing(bot)) } }
        let at = self.now.max(last_u + GAP);
        if open > 0 { open.min(at) } else { at }
    }
    /// Whether an end of `thread` waits in the batch
    pub(super) fn tell_waits(&self, bot: &str, thread: &str) -> bool {
        items(&self.setting(&batch_key(bot), "[]")).iter().any(|i| i["done"] == true && i["thread"] == thread && !lasting(i))
    }
    /// Gate.collect: a finished thread's card (done.rs `done_admit`, `done: true`) joins the batch. A newer end of the same thread replaces its older one;
    /// what it landed or released stays, being news of its own.
    pub(super) fn tell_collect(&mut self, bot: &str, entry: Value) -> Step {
        let kind = entry["kind"].as_str().unwrap_or("").to_string();
        let mut xs = items(&self.setting(&batch_key(bot), "[]"));
        let th = entry["thread"].as_str().unwrap_or("");
        let older = entry["older"] == true; // a landing whose mail came late is news beside the newer end, not in its place
        xs.retain(|i| older || !(i["done"] == true && !th.is_empty() && i["thread"] == th && !lasting(i)));
        xs.push(entry);
        let due = self.tell_when(bot, &kind);
        let cs = vec![set(batch_key(bot), &jshow(json!(xs)), self.now), set(due_key(bot), &due.to_string(), self.now)];
        self.replay(&cs);
        Step { cs, outs: vec![] }
    }
    /// What a waiting card comes to when its batch goes out. News still: `Tell`. Not one the person has open, or a worker's (`Drop`); nor an end its thread has since
    /// worked on from (`Again`: its told marks go too, so the next end is told). `Wait`: the hub cannot say yet (its state is still loading, a machine is away).
    fn tell_fate(&self, i: &Value) -> Fate {
        let th = card_thread(i);
        if th.is_empty() || i["kind"] == "needs_you" && i["done"] != true { return Fate::Tell }
        if self.is_actively_viewed(th) && i["reportStopped"] != true { return Fate::Drop }
        if i["source"] != "launch" && self.worker_owned(th) { return Fate::Drop }
        let known = self.f.parents.contains_key(th) || i["kind"] == "needs_you";
        if !known && self.now < i["at"].as_u64().unwrap_or(0) + UNKNOWN { return Fate::Wait }
        if lasting(i) { return Fate::Tell }
        let word = if self.th(th).turn == "running" { "running" } else { self.f.status.get(th).map_or("", String::as_str) };
        let on = match i["kind"].as_str().unwrap_or("") { "completed" => matches!(word, "running" | "monitoring" | "limit" | "failed"), "failed" => matches!(word, "running" | "done"), _ => word == "running" };
        // another machine's mirror can be behind the report it is held against: the card waits for it to agree, or for the thread's next end to replace it
        let behind = crate::net::far::is(th) && self.now < i["at"].as_u64().unwrap_or(0) + UNKNOWN;
        if !on { Fate::Tell } else if behind { Fate::Wait } else { Fate::Again }
    }
    /// Gate.flush: a batch whose time has come is ONE message in the person's chat
    pub fn tell_flush(&mut self, bot: &str) -> Step {
        let due = num(self.setting(&due_key(bot), "")); if due == 0 || self.now < due { return Step::none() }
        let mut xs = items(&self.setting(&batch_key(bot), "[]"));
        let (mut cs, mut wait) = (vec![], vec![]);
        xs.retain(|i| {
            let th = card_thread(i);
            match self.tell_fate(i) {
                Fate::Tell => return true,
                Fate::Wait => wait.push(i.clone()),
                Fate::Drop => if self.is_actively_viewed(th) { cs.extend(self.mark_thread_read(th)) },
                Fate::Again => for k in [super::done::told_at_key(bot, th), super::done::fallback_at_key(bot, th), private_told_key(bot, i["ref"].as_str().unwrap_or("")), private_told_key(bot, i["key"].as_str().unwrap_or(""))] { cs.push(set(k, "", self.now)) },
            }
            false
        });
        // what waits goes with the next batch, which keeps its distance from this one
        let last = if xs.iter().any(|i| i["kind"] != "needs_you") { self.now } else { num(self.setting(&last_key(bot), "")) };
        let again = if wait.is_empty() { String::new() } else { (self.now + HOLD).max(last + self.tell_spacing(bot)).to_string() };
        cs.extend([set(batch_key(bot), &jshow(json!(wait)), self.now), set(due_key(bot), &again, self.now)]);
        if xs.is_empty() { self.replay(&cs); return Step { cs, outs: vec![] } }
        let lane = xs.iter().rev().find_map(|i| i["lane"].as_str().filter(|l| !l.is_empty())).unwrap_or("").to_string();
        if xs.iter().any(|i| i["kind"] != "needs_you") { cs.push(set(last_key(bot), &self.now.to_string(), self.now)); }
        if xs.iter().any(|i| i["kind"] == "needs_you") {
            cs.push(set(last_urgent_key(bot), &self.now.to_string(), self.now));
        }
        self.replay(&cs);
        // a big batch reads as a list of headlines; its card has every item whole
        let brief = xs.len() > 3;
        let t = |i: &Value| {
            let s = i["text"].as_str().unwrap_or("").trim();
            if !brief { return s.to_string() }
            let head = s.lines().next().unwrap_or("");
            if i["reportStopped"] == true {
                if let (_, Some(warn)) = crate::present::mailpush::split_trailing_loop_note(s) {
                    return if head.is_empty() || head == warn { warn.to_string() } else { format!("{head}\n\n{warn}") };
                }
            }
            head.to_string()
        };
        // the urgent ones first
        let mut xs = xs; xs.sort_by_key(|i| i["kind"] != "needs_you");
        let texts: Vec<String> = xs.iter().map(t).collect();
        let text = format_tell_batch(&texts);
        let push = crate::present::mailpush::from_batch(&xs, |th| {
            let title = self.th(th).title;
            if !title.is_empty() { return title }
            xs.iter().find(|i| i["thread"] == th).and_then(|i| i["title"].as_str()).unwrap_or("").to_string() // a far thread's, from its mail
        }, self.now);
        let key = format!("tell-batch:{}", self.id("tb"));
        let told = self.private_tell_as_with_push(bot, &lane, &text, &key, Some(push));
        Step { cs, outs: vec![] }.cat(told)
    }
    /// the owner with a tell batch whose time has come
    pub fn tell_due(&self) -> Vec<String> {
        let ub = self.uber_bot(); let due = num(self.setting(&due_key(&ub), ""));
        if ub.is_empty() || due == 0 || self.now < due { vec![] } else { vec![ub] }
    }
}

enum Fate { Tell, Drop, Again, Wait }
/// The thread a batched tell is about: the one its card names, or its ref does
pub(super) fn card_thread(i: &Value) -> &str {
    i["thread"].as_str().filter(|t| !t.is_empty()).or_else(|| i["ref"].as_str().and_then(|r| r.strip_prefix("thread:"))).unwrap_or("")
}
/// A landing, a release, or a loop-cap report-suspension warning stays news whatever its thread does next
fn lasting(i: &Value) -> bool { matches!(i["kind"].as_str(), Some("landed" | "release")) || i["reportStopped"] == true }

/// Format one or more batched tells into a single chat message.
/// Single-line batches stay compact (`- a\n- b`); any batch containing a multi-line tell
/// separates items with a horizontal rule (`\n\n---\n\n`) so headings, sub-bullets and
/// paragraphs keep their markdown structure instead of collapsing into a wall of text.
pub(crate) fn format_tell_batch(texts: &[String]) -> String {
    let items: Vec<String> = texts.iter().map(|s| s.replace("\r\n", "\n").trim().to_string()).filter(|s| !s.is_empty()).collect();
    match items.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        many if many.iter().any(|s| s.contains('\n')) => many.join("\n\n---\n\n"),
        many => many.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n"),
    }
}

/// Tests stand in for GitHub: the ref keys that count as merged or published
#[cfg(test)] pub fn test_verified() -> &'static std::sync::Mutex<std::collections::HashSet<String>> { static V: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new(); V.get_or_init(Default::default) }
/// Gate.verify: the hub's own check of a tell's ref, before the gate: GitHub for a pull request, commit or release (bounded, a read), the hub's asks for an ask,
/// and the hub's local/mirrored thread state for a completed thread. Anything that cannot be checked is refused.
pub async fn verify(hub: &crate::hub::Hub, r: &Ref, now: u64) -> Result<(), String> {
    use crate::files::git::read_within;
    let gh = |args: Vec<String>| async move { let a: Vec<&str> = args.iter().map(String::as_str).collect(); read_within(std::time::Duration::from_secs(20), "gh", &a, "/", &[]).await };
    let said = |r: crate::files::git::Ran| if r.code == 0 { Ok(r.out.trim().to_string()) } else { Err(format!("GitHub could not be asked (gh exit {})", r.code)) };
    #[cfg(test)] if !matches!(r, Ref::Ask { .. } | Ref::Thread { .. }) { let _ = (&gh, &said, now); return if test_verified().lock().unwrap().contains(&r.key()) { Ok(()) } else { Err("not merged or published (test)".into()) } }
    match r {
        Ref::Ask { id } => crate::data::ask_thread(hub, id).map(|_| ()).ok_or_else(|| "no such open ask in the hub".to_string()),
        Ref::Thread { id } => verify_thread(hub, id).await,
        Ref::Pr { repo, n } => pr_landed(&said(gh(vec!["api".into(), format!("repos/{repo}/pulls/{n}"), "--jq".into(),
            "[(.merged_at // \"\" | if . == \"\" then 0 else fromdateiso8601 end), .base.ref, .base.repo.default_branch] | map(tostring) | join(\" \")".into()]).await)?, now),
        Ref::Commit { repo, sha } => {
            let main = said(gh(vec!["api".into(), format!("repos/{repo}"), "--jq".into(), ".default_branch".into()]).await)?;
            commit_landed(&said(gh(vec!["api".into(), format!("repos/{repo}/compare/{main}...{sha}"), "--jq".into(), ".status".into()]).await)?)
        }
        Ref::Release { repo, tag } => release_out(&said(gh(vec!["api".into(), format!("repos/{repo}/releases/tags/{tag}"), "--jq".into(),
            "[.draft, (.published_at // \"\" | if . == \"\" then 0 else fromdateiso8601 end)] | map(tostring) | join(\" \")".into()]).await).unwrap_or_default(), now),
    }
}

fn state_thread_completed(st: &crate::state::State, id: &str) -> Result<(), String> {
    if st.swarm_of.contains_key(id) { return Err("a swarm peer reports through its room's synthesis".into()) }
    if st.run_hidden(id) { return Err("it is an internal mailroom or coordination thread".into()) }
    if st.threads.get(id).map_or(true, |t| t.deleted) { return Err("no such thread in the hub".into()) }
    match crate::state::visible::status(st, id) {
        "done" => Ok(()),
        "monitoring" => Err("thread is still monitoring background work".into()),
        "needs" => Err("thread is waiting for an answer".into()),
        "limit" => Err("thread is held on a provider limit".into()),
        other => Err(format!("thread is {other}, not completed")),
    }
}

async fn verify_thread(hub: &crate::hub::Hub, id: &str) -> Result<(), String> {
    if crate::state::is_mail_run_id(id) { return Err("it is an internal mailroom or coordination thread".into()) }
    if crate::net::far::is(id) {
        return hub.mirrors().with_thread(id, |st| state_thread_completed(st, id))
            .unwrap_or_else(|| Err("no such thread in the hub".into()));
    }
    if let Some(res) = crate::statehost::with_state_of(hub, |st| state_thread_completed(st, id)) {
        return res;
    }
    let n = hub.store.len();
    if n <= 4096 {
        if let Ok(lines) = hub.store.range(0, n) {
            let mut st = crate::state::State::new();
            st.lean = true;
            for l in lines { st.apply_line(&l); }
            return state_thread_completed(&st, id);
        }
    }
    let priv_k = format!("mail.private.owner.{id}");
    let auth_k = format!("auth.wait.{id}");
    let resume_k = format!("provider.resume.{id}");
    let bg_k = format!("bg.{id}");
    let watch_k = format!("watch.{id}");
    let order_k = format!("order.wait.{id}");
    let settings = hub.settings_batch(&["secret.ask."], &[&priv_k, &auth_k, &resume_k, &bg_k, &watch_k, &order_k]).await;
    let has = |k: &str| settings.get(k).is_some_and(|v| !v.is_empty());
    if has(&priv_k) {
        return Err("it is an internal mailroom or coordination thread".into());
    }
    let t = {
        let m = hub.model().await;
        m.threads.get(id).filter(|t| !t.deleted).cloned()
    };
    let Some(t) = t else {
        return Err("no such thread in the hub".into());
    };
    if t.turn != "completed" {
        return Err(format!("thread is {}, not completed", if t.turn.is_empty() { "idle" } else { t.turn.as_str() }));
    }
    let secret_asked = settings.iter().filter(|(k, _)| k.starts_with("secret.ask.")).any(|(_, v)| {
        serde_json::from_str::<Value>(v).ok().is_some_and(|j| j["thread"].as_str() == Some(id))
    });
    if t.pending > 0 || secret_asked || crate::data::thread_has_open_ask(hub, id) || has(&auth_k) {
        return Err("thread is waiting for an answer".into());
    }
    if has(&resume_k) {
        return Err("thread is held on a provider limit".into());
    }
    let bg_active = |k: &str| settings.get(k).map_or(false, |s| crate::agents::bg::lines(s).iter().any(|l| !crate::agents::bg::ended(l)));
    if bg_active(&bg_k) || bg_active(&watch_k) || has(&order_k) {
        return Err("thread is still monitoring background work".into());
    }
    Ok(())
}

#[cfg(test)]
mod laws {
    use super::*;
    const BP: &str = "BackplaneWorks/Backplane";
    fn pr(n: u64) -> Ref { Ref::Pr { repo: BP.into(), n } }
    fn ok(r: Ref) -> Proof { Some((r, Ok(()))) }
    fn no(r: Ref) -> Proof { Some((r, Err("it is not merged".into()))) }

    #[test] fn a_tell_needs_a_verified_ref_that_fits_its_kind_and_is_named() {
        let land = "KiCad: PR #1361 has landed on main (`5f3811dc45`). Your running build doesn't have it yet; it'll be in the next one.";
        assert_eq!(refusal("landed", land, &ok(pr(1361))), None);
        assert!(refusal("landed", land, &None).unwrap().contains("must give ref"));
        assert!(refusal("landed", land, &no(pr(1361))).unwrap().contains("not verified"), "GitHub says it is not merged");
        assert!(refusal("landed", land, &ok(pr(1362))).unwrap().contains("must name"), "a ref the text does not name");
        assert!(refusal("landed", "PR #13610 landed on main.", &ok(pr(1361))).is_some(), "#13610 is not #1361");
        assert_eq!(refusal("landed", land, &ok(Ref::Commit { repo: BP.into(), sha: "5f3811dc45".into() })), None, "a commit on main");
        assert!(refusal("release", land, &ok(pr(1361))).unwrap().contains("needs a release ref"));
        let rel = "Backplane KiCad bp.13.3 is released: restart Backplane and open a board to try it (backplane-kicad-v10.99.0-bp.13.3).";
        assert_eq!(refusal("release", rel, &ok(Ref::Release { repo: "BackplaneWorks/Backplane_KiCad".into(), tag: "backplane-kicad-v10.99.0-bp.13.3".into() })), None);
        let ask = "There is a macOS privacy prompt on the Mac mini that needs your answer: allow Documents access?";
        assert_eq!(refusal("needs_you", ask, &ok(Ref::Ask { id: "q1".into() })), None);
        assert!(refusal("needs_you", ask, &Some((Ref::Ask { id: "q1".into() }, Err("no such open ask in the hub".into())))).is_some(), "an ask that is not open");
        assert!(refusal("needs_you", ask, &ok(pr(1))).is_some(), "needs_you is about an open ask");
        assert!(refusal("needs_you", "Carbon measured the Windows focus pause.", &ok(Ref::Ask { id: "q1".into() })).is_some(), "no ask in its words");
        assert!(refusal("", land, &ok(pr(1361))).is_some() && refusal("progress", land, &ok(pr(1361))).is_some(), "a kind is required");
    }
    #[test] fn a_workers_tally_and_a_partial_count_are_no_finish() {
        for t in ["keep: 152, trim: 0, delete: 0", "keep: 150\ntrim: 0\ndelete: 1", "168 keep, 0 trim, 0 delete.", "part 12: keep=68, delete=3\npart 13: keep=66, delete=3\ntotal: keep=134, delete=6",
            "`06.jsonl`: `keep`: 79, `delete`: 3", "`30.jsonl` (48): keep 40, delete 6, trim 2", "Part 28 (49): keep 46, delete 3", r#"{"keep":152,"trim":0,"delete":0}"#] { assert!(tally_only(t), "{t}") }
        for t in ["Deleted 12 stale tests and kept 140.", "Exported 3 boards.", "42", "keep: the old footprint", "Total: 14 parts, 3 out of stock", "128 passed, 0 failed", ""] { assert!(!tally_only(t), "{t}") }
        for t in ["8 of 15 reviewers have finished (`#1606`, `#2099`); waiting for the remaining 7.", "**11 of 15** parallel reviewers have completed; waiting for the final 4", "Progress: 5/12 lanes done, waiting for the rest."] { assert!(quiet_report(t), "{t}") }
        for t in ["15 of 15 reviewers have finished.", "3 of 5 boards pass DRC; the other two need new footprints.", "Fixed 3 of 5 hangs while waiting for the build.", "3 of 5 tests failed while waiting for the device.", "8 of 15 are done; the rest are waiting on your approval."] { assert!(!quiet_report(t), "{t}") }
    }
    #[test] fn refs_parse_strictly_and_key_one_tell_each() {
        assert_eq!(Ref::parse("BackplaneWorks/Backplane#1437"), Ok(pr(1437)));
        assert_eq!(Ref::parse("https://github.com/BackplaneWorks/Backplane/pull/1437"), Ok(pr(1437)));
        assert_eq!(Ref::parse("commit:BackplaneWorks/Backplane@09D43D3BD1"), Ok(Ref::Commit { repo: BP.into(), sha: "09d43d3bd1".into() }));
        assert_eq!(Ref::parse("https://github.com/BackplaneWorks/Backplane_KiCad/releases/tag/backplane-kicad-v10.99.0-bp.13.3"), Ok(Ref::Release { repo: "BackplaneWorks/Backplane_KiCad".into(), tag: "backplane-kicad-v10.99.0-bp.13.3".into() }));
        assert_eq!(Ref::parse("ask:q1795-3"), Ok(Ref::Ask { id: "q1795-3".into() }));
        let th = Ref::Thread { id: "t1794400000-1".into() };
        assert_eq!(Ref::parse("thread:t1794400000-1"), Ok(th.clone()));
        assert_eq!(Ref::parse("backplane://thread/t1794400000-1"), Ok(th.clone()));
        assert_eq!(Ref::parse("thread:desk~t1794400000-1"), Ok(Ref::Thread { id: "desk~t1794400000-1".into() }));
        assert_eq!(th.key(), "thread:t1794400000-1");
        assert_eq!(Ref::parse(&th.key()), Ok(th));
        for b in ["", "#1437", "1437", "pr:1437", "commit:abc", "commit:BackplaneWorks/Backplane@xyz1234", "release:x@", "ask:", "thread:", "thread:~t1", "thread:l1~", "thread:a~b~c", "thread:a/b", "thread:a b", "https://github.com/BackplaneWorks/Backplane/issues/1403", "a/b/c#1", "done:done1795"] {
            assert!(Ref::parse(b).is_err(), "{b}") }
        assert_eq!(pr(1437).key(), "pr:BackplaneWorks/Backplane#1437"); assert_eq!(Ref::parse(&pr(1437).key()), Ok(pr(1437)), "a told key reads back");
    }
    #[test] fn completed_deliverables_require_verified_thread_and_reject_progress_chatter() {
        let tr = Ref::Thread { id: "t1794400000-9".into() };
        assert!(!Kind::Completed.urgent());
        let ok_msg = "CH32X035 firmware built cleanly (build/firmware.elf, 18.4 KB flash) and flashed to the target board.";
        assert_eq!(refusal("completed", ok_msg, &ok(tr.clone())), None);
        assert!(refusal("completed", ok_msg, &None).unwrap().contains("must give ref"));
        assert!(refusal("completed", ok_msg, &Some((tr.clone(), Err("thread is running, not completed".into())))).unwrap().contains("not verified"));
        assert!(refusal("completed", ok_msg, &ok(pr(1))).unwrap().contains("needs a completed thread ref"));
        assert!(refusal("completed", ok_msg, &ok(Ref::Ask { id: "q1".into() })).unwrap().contains("needs a completed thread ref"));
        for chatter in [
            "Still waiting on the hardware test bench.",
            "Nothing landed yet; firmware compile finished locally.",
            "In review with the coordinator before flashing.",
            "Queued for testing after the board power cycle.",
            "Rebased onto main, no new results yet.",
            "Nothing to try yet: still testing the render.",
        ] {
            assert!(refusal("completed", chatter, &ok(tr.clone())).is_some(), "chatter must be refused: {chatter}");
        }
    }
}
