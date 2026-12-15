//! A project's standing with the person: its disposition, the next action, the goal, and the one line its newest finished turn left
//! (`ProjectStateSet`, folded into `World::project_state`). The event is partial: a field it does not name keeps what the project had, so the
//! hub's own note of a finished turn (`noted`: `last_state` only) can never change a disposition or a next action somebody set, whatever the order
//! the two are logged in. Everything here is pure: the fold, the events, and the cleaning of text into one safe line.
use serde_json::{json, Map, Value};

pub const EVENT: &str = "ProjectStateSet";
/// In the order the index lists them. A project nobody set is `active`.
pub const DISPOSITIONS: [&str; 5] = ["priority", "active", "snoozed", "settled", "archived"];
/// The fields a person or a bot sets (`project_state_set`), and the one the hub also writes itself.
pub const MANUAL: [&str; 3] = ["disposition", "next_action", "goal"];
pub const LAST_STATE: &str = "last_state";
/// The most characters a field keeps.
pub const TEXT_MAX: usize = 240;
pub const STATE_MAX: usize = 160;
const TITLE_MAX: usize = 48;
const REDACTED: &str = "[redacted]";

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProjectState {
    /// "" until somebody sets one (read as `active`)
    #[serde(default)] pub disposition: String,
    #[serde(default)] pub next_action: String,
    #[serde(default)] pub goal: String,
    #[serde(default)] pub last_state: String,
    #[serde(default)] pub last_state_at: u64,
    /// when the disposition, next action or goal last changed
    #[serde(default)] pub set_at: u64,
}
impl ProjectState {
    pub fn disposition(&self) -> &'static str { DISPOSITIONS.iter().copied().find(|d| *d == self.disposition).unwrap_or("active") }
    /// Fold a `ProjectStateSet`: only the fields the event names change; an unknown disposition changes nothing; "" clears a text.
    /// Defense-in-depth: `by == "auto"` never touches manual fields (`disposition`, `next_action`, `goal`) and enforces monotonic `last_state_at`.
    pub fn apply(&mut self, e: &Value) {
        let at = e.get("at").and_then(Value::as_u64).unwrap_or(0);
        let text = |k: &str| e.get(k).and_then(Value::as_str);
        let auto = text("by") == Some("auto");
        if !auto {
            let mut manual = false;
            if let Some(d) = text("disposition").filter(|d| DISPOSITIONS.contains(d)) { self.disposition = d.into(); manual = true }
            if let Some(t) = text("next_action") { self.next_action = flat(t, TEXT_MAX); manual = true }
            if let Some(t) = text("goal") { self.goal = flat(t, TEXT_MAX); manual = true }
            if manual { self.set_at = self.set_at.max(at) }
        }
        if let Some(t) = text(LAST_STATE) {
            let ls_at = e.get("last_state_at").and_then(Value::as_u64).unwrap_or(at);
            if !auto || ls_at >= self.last_state_at {
                self.last_state = flat(t, STATE_MAX);
                self.last_state_at = ls_at;
            }
        }
    }
    /// The fields that say something, for `project_list` (a project nobody touched adds none: its row is `{id, name, folder}` as before).
    pub fn json_into(&self, o: &mut Map<String, Value>) {
        if !self.disposition.is_empty() { o.insert("disposition".into(), json!(self.disposition())); }
        for (k, v) in [("next_action", &self.next_action), ("goal", &self.goal), (LAST_STATE, &self.last_state)] { if !v.is_empty() { o.insert(k.into(), json!(v)); } }
        if self.last_state_at > 0 { o.insert("last_state_at".into(), json!(self.last_state_at)); }
    }
}

/// What a `project_state_set` asks for, checked: the event to log, or what is wrong. `args` may name disposition, next_action, goal and last_state.
pub fn set_ev(id: &str, args: &Value, by: &str, at: u64) -> Result<Value, String> {
    // the event's name leads its line: the folds tell a line's kind from its start
    let mut e = Map::new(); e.insert("$".into(), json!(EVENT)); e.insert("id".into(), json!(id));
    if let Some(d) = args.get("disposition").and_then(Value::as_str) {
        let d = d.trim().to_lowercase();
        if !DISPOSITIONS.contains(&d.as_str()) { return Err(format!("disposition is one of: {}", DISPOSITIONS.join(", "))) }
        e.insert("disposition".into(), json!(d));
    }
    for k in ["next_action", "goal", LAST_STATE] {
        if let Some(t) = args.get(k).and_then(Value::as_str) { e.insert(k.into(), json!(flat(t, if k == LAST_STATE { STATE_MAX } else { TEXT_MAX }))); }
    }
    if e.len() == 2 { return Err("give at least one of disposition, next_action, goal, last_state".into()) }
    if e.contains_key(LAST_STATE) { e.insert("last_state_at".into(), json!(at)); }
    e.insert("by".into(), json!(by)); e.insert("at".into(), json!(at));
    Ok(Value::Object(e))
}
/// The hub's own note of a finished turn. It names `last_state` and nothing else, so the fold cannot touch what was set by hand.
pub fn noted_ev(id: &str, last_state: &str, at: u64) -> Value { json!({"$":EVENT,"id":id,LAST_STATE:last_state,"last_state_at":at,"by":"auto","at":at}) }

/// The line a finished turn leaves: the thread's title and the gist of its last reply (or of its error, for a failed turn). No model is asked.
pub fn turn_line(title: &str, state: &str, reply: &str, error: &str) -> String {
    let body = if state == "failed" {
        let why = Some(gist(error, STATE_MAX)).filter(|g| !g.is_empty()).unwrap_or_else(|| gist(reply, STATE_MAX));
        if why.is_empty() { "turn failed".into() } else { format!("failed: {why}") }
    } else { Some(gist(reply, STATE_MAX)).filter(|g| !g.is_empty()).unwrap_or_else(|| "turn finished".into()) };
    let title = flat(title, TITLE_MAX);
    clip(&if title.is_empty() { body } else { format!("{title}: {body}") }, STATE_MAX)
}

/// The first line of `text` that says something: fenced code, tool and data dumps (JSON, XML, tables, rules), and lines with no words are passed
/// over, standalone filler headings (like `## Summary` or `**Done**`) are deferred when a substantive line follows, markdown marks are taken off,
/// and the line is made safe (`flat`).
pub fn gist(text: &str, max: usize) -> String {
    const FILLER: [&str; 13] = ["summary", "result", "results", "status", "update", "overview", "details", "done", "completed", "changes", "what changed", "output", "conclusion"];
    let mut fenced = false;
    let mut fallback = String::new();
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with("```") || t.starts_with("~~~") { fenced = !fenced; continue }
        if fenced || t.is_empty() || t.starts_with(['{', '[', '<', '|', '}', ']']) || t.contains("-----BEGIN") { continue }
        let t = t.trim_start_matches(['#', '>', ' ']).trim_start_matches(['-', '*', '+']).trim_start();
        let t = t.split_once(". ").filter(|(n, _)| !n.is_empty() && n.len() <= 3 && n.bytes().all(|c| c.is_ascii_digit())).map_or(t, |(_, rest)| rest);
        let t: String = t.replace("**", "").replace("__", "").replace('`', "");
        if t.chars().filter(|c| c.is_alphabetic()).count() < 3 { continue }
        let out = flat(&t, max);
        if out.is_empty() { continue }
        let norm = out.trim_end_matches([':', '!', '.']).to_lowercase();
        if FILLER.contains(&norm.as_str()) { if fallback.is_empty() { fallback = out } continue }
        return out
    }
    fallback
}

/// Unicode bidi formatting/override/isolate controls that can spoof rendered lines.
fn is_bidi(c: char) -> bool { matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') }

/// One safe line: bidi controls are stripped, line breaks and control characters become spaces, runs of space collapse, secrets are taken out, at most `max` characters.
pub fn flat(text: &str, max: usize) -> String {
    let clean: String = text.chars().filter(|c| !is_bidi(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    // `hide`: the word before was `Bearer`, or a key that names a secret with its value still to come (`password: x`)
    let mut out: Vec<String> = Vec::new(); let mut hide = false;
    for w in clean.split_whitespace() {
        let r = if hide { REDACTED.to_string() } else { redact(w) };
        let l = w.to_lowercase();
        let lw = l.trim_end_matches(':');
        hide = lw == "bearer" || (hide && lw == "basic") || (l.ends_with([':', '=']) && SECRET_KEY.iter().any(|s| l.contains(s)));
        out.push(r);
    }
    clip(&out.join(" "), max)
}
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { return s.to_string() }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect(); t.truncate(t.trim_end().len()); t.push('…'); t
}

const SECRET_PREFIX: [&str; 19] = ["sk-", "pk-", "rk-", "ghp_", "gho_", "ghs_", "ghu_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "xoxa-", "bpst_", "eyJ", "tskey-", "whsec_", "hf_", "npm_", "pypi-"];
const SECRET_KEY: [&str; 9] = ["password", "passwd", "secret", "token", "apikey", "api_key", "api-key", "authorization", "credential"];
/// A word with what looks like a secret taken out: a known token shape, a `key=value` whose key names a secret, a URL's `user:pass@`, or a long
/// opaque run of letters and digits (a 40-digit hash goes too: nothing here can tell it from a key, and a state line loses nothing by it).
fn redact(word: &str) -> String {
    let core = word.trim_matches(|c: char| !(c.is_ascii_alphanumeric() || "_-+=/".contains(c)));
    if core.is_empty() { return word.to_string() }
    if let Some((scheme, rest)) = word.split_once("://") { if let Some((cred, host)) = rest.split_once('@') { if !cred.contains('/') { return format!("{scheme}://{REDACTED}@{host}") } } }
    if let Some(i) = word.find(['=', ':']) {
        let (k, v) = (word[..i].to_lowercase(), &word[i + 1..]);
        if !v.is_empty() && !v.starts_with("//") && SECRET_KEY.iter().any(|s| k.contains(s)) { return format!("{}{REDACTED}", &word[..=i]) }
    }
    let known = core.len() >= 16 && (SECRET_PREFIX.iter().any(|p| core.starts_with(p)) || ((core.starts_with("AKIA") || core.starts_with("ASIA") || core.starts_with("AIza")) && core.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')));
    let opaque = core.len() >= 32 && !core.contains('/') && core.bytes().any(|c| c.is_ascii_digit()) && core.bytes().any(|c| c.is_ascii_alphabetic())
        && core.bytes().filter(|c| *c == b'-' || *c == b'_').count() <= 2;
    if known || opaque { word.replace(core, REDACTED) } else { word.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn the_fold_changes_only_the_fields_an_event_names() {
        let mut s = ProjectState::default();
        assert_eq!(s.disposition(), "active", "a project nobody set is active");
        s.apply(&set_ev("p", &json!({"disposition":"Priority","next_action":"order the\nrev B boards","goal":"ship rev B"}), "bot:b1", 10).unwrap());
        assert_eq!((s.disposition(), s.next_action.as_str(), s.goal.as_str(), s.set_at), ("priority", "order the rev B boards", "ship rev B", 10));
        // the hub's note of a finished turn: the state line and its time, nothing else
        s.apply(&noted_ev("p", "Layout: routed the DDR lanes", 20));
        assert_eq!((s.disposition(), s.next_action.as_str(), s.goal.as_str(), s.set_at), ("priority", "order the rev B boards", "ship rev B", 10), "what was set by hand stays");
        assert_eq!((s.last_state.as_str(), s.last_state_at), ("Layout: routed the DDR lanes", 20));
        // a set that names one field keeps the rest, the state line included
        s.apply(&set_ev("p", &json!({"disposition":"snoozed"}), "person", 30).unwrap());
        assert_eq!((s.disposition(), s.next_action.as_str(), s.last_state_at, s.set_at), ("snoozed", "order the rev B boards", 20, 30));
        s.apply(&set_ev("p", &json!({"next_action":""}), "person", 40).unwrap());
        assert_eq!(s.next_action, "", "an empty text clears the field");
        // a line from elsewhere with a disposition nobody knows changes nothing
        s.apply(&json!({"$":EVENT,"id":"p","disposition":"on-fire","at":50}));
        assert_eq!((s.disposition(), s.set_at), ("snoozed", 40));
        // defense-in-depth: an auto event cannot touch manual fields even if malformed, and stale/out-of-order auto events are ignored
        s.apply(&json!({"$":EVENT,"id":"p","disposition":"archived","next_action":"clobber","goal":"clobber","last_state":"stale auto","last_state_at":15,"by":"auto","at":15}));
        assert_eq!((s.disposition(), s.next_action.as_str(), s.goal.as_str(), s.last_state.as_str(), s.last_state_at, s.set_at), ("snoozed", "", "ship rev B", "Layout: routed the DDR lanes", 20, 40));
        // a newer auto event still updates last_state without touching manual fields
        s.apply(&noted_ev("p", "Layout: DRC clean", 25));
        assert_eq!((s.disposition(), s.last_state.as_str(), s.last_state_at), ("snoozed", "Layout: DRC clean", 25));
    }
    #[test] fn a_set_is_checked_before_it_is_logged() {
        assert_eq!(set_ev("p", &json!({}), "person", 1).unwrap_err(), "give at least one of disposition, next_action, goal, last_state");
        assert_eq!(set_ev("p", &json!({"disposition":"urgent"}), "person", 1).unwrap_err(), "disposition is one of: priority, active, snoozed, settled, archived");
        let e = set_ev("p", &json!({"last_state":"waiting on the fab","other":"x"}), "person", 7).unwrap();
        assert_eq!(e, json!({"$":EVENT,"id":"p","last_state":"waiting on the fab","last_state_at":7,"by":"person","at":7}), "only the fields named, and no unknown one");
        assert!(e.to_string().starts_with("{\"$\":\"ProjectStateSet\",") && noted_ev("p", "x", 1).to_string().starts_with("{\"$\":\"ProjectStateSet\","), "a line starts with its kind");
        assert!(noted_ev("p", "x", 1).as_object().unwrap().keys().all(|k| !MANUAL.contains(&k.as_str())), "the hub's note names no field a person sets");
    }
    #[test] fn only_fields_that_say_something_are_listed() {
        let mut o = Map::new(); ProjectState::default().json_into(&mut o); assert!(o.is_empty(), "an untouched project lists as it always did");
        let mut s = ProjectState::default(); s.apply(&noted_ev("p", "built", 5)); s.json_into(&mut o);
        assert_eq!(Value::Object(o), json!({"last_state":"built","last_state_at":5}));
    }
    #[test] fn a_turn_leaves_one_clean_line() {
        let reply = "```json\n{\"tool\":\"bash\",\"output\":\"x\"}\n```\n\n<result>raw</result>\n{\"a\":1}\n| a | b |\n---\n## **Done**: routed `DDR` lanes,\tDRC clean\n\nDetails follow\n- one";
        assert_eq!(turn_line("Layout pass", "completed", reply, ""), "Layout pass: Done: routed DDR lanes, DRC clean");
        assert_eq!(turn_line("Layout pass", "completed", "1. First the board outline was fixed", ""), "Layout pass: First the board outline was fixed");
        assert_eq!(turn_line("Layout pass", "completed", "## Summary\n\nRouted 48 DDR lanes with 0 DRC errors", ""), "Layout pass: Routed 48 DDR lanes with 0 DRC errors");
        assert_eq!(turn_line("Layout pass", "completed", "Done.", ""), "Layout pass: Done.", "filler alone still falls back cleanly");
        assert_eq!(turn_line("", "completed", "```\nonly code\n```", ""), "turn finished", "nothing but a dump: said plainly");
        assert_eq!(turn_line("Fab", "failed", "half a reply", "rate limited\nretry later"), "Fab: failed: rate limited");
        assert_eq!(turn_line("Fab", "failed", "", ""), "Fab: turn failed");
        let long = turn_line(&"T".repeat(100), "completed", &"word ".repeat(200), "");
        assert!(long.chars().count() <= STATE_MAX && long.ends_with('…') && !long.contains('\n'), "{long}");
    }
    #[test] fn secrets_never_reach_a_line() {
        for (raw, want) in [
            ("pushed with ghp_abcdefghijklmnopqrstuvwxyz0123456789 ok", "pushed with [redacted] ok"),
            ("key sk-proj-ABCDEFGHIJKLMNOP1234 works", "key [redacted] works"),
            ("set API_KEY=hunter2 and PASSWORD: hunter3", "set API_KEY=[redacted] and PASSWORD: [redacted]"),
            ("db_password=\"p@ss\",", "db_password=[redacted]"),
            ("Authorization: Bearer abc.def.ghi done", "Authorization: [redacted] [redacted] done"),
            ("Authorization: Basic dXNlcjpwYXNz ok", "Authorization: [redacted] [redacted] ok"),
            ("key tskey-auth-k1234567890abcdef-xyz ok", "key [redacted] ok"),
            ("clone https://alex:s3cr3t@git.example.com/r.git", "clone https://[redacted]@git.example.com/r.git"),
            ("digest 9f86d081884c7d659a2feae0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08.", "digest [redacted]."),
            ("AKIAIOSFODNN7EXAMPLE leaked", "[redacted] leaked"),
        ] { assert_eq!(flat(raw, 200), want) }
        // ordinary words, paths, short hashes and links stay
        let plain = "merged 42e98cb61e into main: see native/host/src/bots/projstate.rs and https://example.com/docs/a-long-page-name-with-2-dashes (token budget: 6000)";
        assert_eq!(flat(plain, 400), plain);
        assert_eq!(flat("a\u{0}b\r\n\tc\u{1b}[31m", 50), "a b c [31m");
        assert_eq!(flat("Ro\u{202e}uter\u{2066}X\u{2069}\u{200e}", 50), "RouterX", "bidi control chars are stripped");
    }
}
