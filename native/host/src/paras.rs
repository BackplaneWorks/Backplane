//! The finished paragraphs of a reply an agent is still writing. A desktop view that asks (`paragraphs: 1` in its requests) and a web
//! or phone subscription that asks (`paras: 1`, data/live.rs) show them above "Working"; the message takes their place when it is posted. Memory
//! only: the log, notifications, read marks, search and bots know the posted message alone. A phone's voice asks for them with a page (`thread.entries`). `BACKPLANE_PARAGRAPHS=0` turns it off: a reply shows once it is whole.
//!
//! A paragraph is finished when a line that is not indented has begun after a blank line, or after a closing code fence. The chat's Markdown
//! (bp-md block.rs) holds no open block there, so what is shown draws exactly as the start of the whole message will. A code block (however
//! long: half of one would have a Copy button that copies half), a table, a list item with its indented lines and an HTML block are never cut,
//! and a heading waits for what stands under it. The last paragraph comes with the message.
use crate::settings::mask;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::{atomic::{AtomicU64, Ordering::Relaxed}, Mutex, MutexGuard};
use tokio::sync::broadcast;

/// A longer reply shows no more until it is whole (as agents LIVE_CAP).
const CAP: usize = 262_144;
/// Every step sends the whole row again. Past this much text a step adds at least a sixteenth, so a long reply costs its length times a constant.
const SMALL: usize = 8_192;
const TOOK: usize = 4_096;

fn lead(l: &str) -> &str { l.trim_start_matches(|c: char| c == ' ' || ('\t'..='\r').contains(&c)) }
fn outdented(l: &str) -> bool { l.chars().next().is_some_and(|c| !c.is_whitespace()) }

/// Reads a growing text once, whole lines only, and says where it may be cut.
#[derive(Default)]
struct Scan {
    at: usize,
    /// a code block as the chat draws it (any line of ``` turns it), and as CommonMark has it (~~~ and longer fences too): cut only outside both
    code: bool, fence: Option<(char, usize)>,
    html: Option<(String, usize)>,
    head: bool,
    /// a place that is a cut if the next line with text is not indented
    maybe: Option<usize>,
}
impl Scan {
    /// The new places `text` may be cut at; `text` is what was given before with more after it.
    fn more(&mut self, text: &str) -> Vec<usize> {
        let mut cuts = vec![];
        while let Some(n) = text[self.at..].find('\n') {
            let end = self.at + n + 1;
            self.line(&text[self.at..end - 1], end, &mut cuts);
            self.at = end;
        }
        if outdented(&text[self.at..]) { cuts.extend(self.maybe.take()); }
        cuts
    }
    fn line(&mut self, l: &str, end: usize, cuts: &mut Vec<usize>) {
        let t = lead(l);
        let inside = self.code || self.fence.is_some();
        if t.trim().is_empty() {
            if !inside && self.html.is_none() && !self.head { self.maybe = Some(end) }
            return
        }
        if let Some(m) = self.maybe.take() { if outdented(l) { cuts.push(m) } }
        if t.starts_with("```") { self.code = !self.code }
        let c = t.chars().next().unwrap_or(' ');
        let run = t.chars().take_while(|x| *x == c).count();
        match self.fence {
            Some((f, n)) => if c == f && run >= n && t[run..].trim().is_empty() { self.fence = None },
            None => if run >= 3 && matches!(c, '`' | '~') { self.fence = Some((c, run)) },
        }
        if inside || self.code || self.fence.is_some() {
            self.head = false;
            if !self.code && self.fence.is_none() && self.html.is_none() { self.maybe = Some(end) }
            return
        }
        let marks = t.chars().take_while(|c| *c == '#').count();
        self.head = (1..7).contains(&marks) && t[marks..].starts_with(' ');
        self.tags(t);
    }
    /// An HTML block opened at a line's start stays open until as many closing tags of its name.
    fn tags(&mut self, t: &str) {
        const BLOCKS: &[&str] = &["details", "div", "table", "pre", "section", "blockquote", "ul", "ol", "p", "center", "picture", "svg", "style", "script"];
        let low = t.to_ascii_lowercase();
        if self.html.is_none() {
            if low.starts_with("<!--") { self.html = Some(("!--".into(), 0)) }
            else if let Some(r) = low.strip_prefix('<') {
                let name: String = r.chars().take_while(char::is_ascii_alphanumeric).collect();
                if BLOCKS.contains(&name.as_str()) && r[name.len()..].starts_with([' ', '>', '\t']) { self.html = Some((name, 0)) }
            }
        }
        let Some((name, depth)) = self.html.as_mut() else { return };
        if name == "!--" { if low.contains("-->") { self.html = None } return }
        let opens = low.match_indices(&format!("<{name}")).filter(|(i, m)| !low.as_bytes().get(i + m.len()).is_some_and(u8::is_ascii_alphanumeric)).count();
        *depth = (*depth + opens).saturating_sub(low.matches(&format!("</{name}")).count());
        if *depth == 0 { self.html = None }
    }
}

/// Whether a stored value stands, or may yet stand once more is written, across `cut`: what is before it could be the start of a secret.
fn splits_secret(vals: &[String], raw: &str, cut: usize) -> bool {
    let b = raw.as_bytes();
    vals.iter().map(String::as_bytes).any(|v| (cut.saturating_sub(v.len().saturating_sub(1))..cut).any(|i| { let n = v.len().min(b.len() - i); b[i..i + n] == v[..n] }))
}

/// `raw[..cut]` as the whole text's masking leaves it. None when masking changed where the text may be cut.
fn masked(vals: &[String], raw: &str, cut: usize) -> Option<String> {
    if vals.is_empty() || mask::clean_with(vals, raw) { return Some(raw[..cut].to_string()) }
    // the mask keeps the number of characters
    let n = raw[..cut].chars().count();
    let head: String = mask::mask_with(vals, raw).chars().take(n).collect();
    let probe = format!("{head}x");
    Scan::default().more(&probe).contains(&head.len()).then_some(head)
}

struct Stream { n: u64, raw: String, scan: Scan, cuts: Vec<usize>, shown: String, ended: bool }

pub struct Paras {
    on: bool,
    threads: Mutex<HashMap<String, Vec<Stream>>>,
    /// the conversation each connection that asked for paragraphs shows
    views: Mutex<HashMap<u64, String>>,
    next: AtomicU64,
    /// the rows a log line took away (a row's number, the line's one-based seq), the newest `TOOK` of them: a data socket that is behind keeps a row until it sends that line
    took: Mutex<VecDeque<(u64, u64)>>,
    /// the thread that has a new paragraph, or lost what it showed (`dropped`)
    pub grew: broadcast::Sender<String>,
}
impl Default for Paras { fn default() -> Self { Self::new(std::env::var("BACKPLANE_PARAGRAPHS").map_or(true, |v| !matches!(v.trim(), "0" | "off" | "false"))) } }
impl Paras {
    pub fn new(on: bool) -> Self { Self { on, threads: Default::default(), views: Default::default(), next: AtomicU64::new(1), took: Default::default(), grew: broadcast::channel(256).0 } }
    fn held(&self) -> MutexGuard<'_, HashMap<String, Vec<Stream>>> { self.threads.lock().unwrap_or_else(|e| e.into_inner()) }

    /// More of the reply `thread`'s agent is writing, unmasked. A linked machine's text comes masked piece by piece with that machine's secrets,
    /// which this hub cannot match over the join: it shows nothing until the message.
    pub fn delta(&self, thread: &str, text: &str) {
        if !self.on || thread.contains('~') { return }
        let mut g = self.held();
        let v = g.entry(thread.to_string()).or_default();
        if v.last().map_or(true, |s| s.ended) {
            v.push(Stream { n: self.next.fetch_add(1, Relaxed), raw: String::new(), scan: Scan::default(), cuts: vec![], shown: String::new(), ended: false });
        }
        let Some(s) = v.last_mut() else { return };
        if s.raw.len() + text.len() > CAP { s.cuts.clear(); s.scan.at = usize::MAX }
        if s.scan.at == usize::MAX { return }
        s.raw.push_str(text);
        let new = s.scan.more(&s.raw);
        s.cuts.extend(new);
        // an API error is drawn as a sentence of its own (present/thread.rs api_say)
        if s.cuts.is_empty() || s.raw.starts_with("API Error") { return }
        let vals = mask::snapshot();
        let Some(i) = s.cuts.iter().rposition(|c| !splits_secret(&vals, &s.raw, *c)) else { return };
        let cut = s.cuts[i];
        if s.shown.len() > SMALL && cut < s.shown.len() + s.shown.len() / 16 { return }
        s.cuts.drain(..=i);
        let Some(shown) = masked(&vals, &s.raw, cut) else { return };
        let shown = shown.trim_end_matches('\n');
        if shown.trim().is_empty() || shown == s.shown { return }
        s.shown = shown.to_string();
        drop(g);
        let _ = self.grew.send(thread.to_string());
    }
    /// The agent finished writing this reply. What is shown stays until its message is in the thread (`committed`): taken away here, it would be
    /// gone from the screen for the moment between the two.
    pub fn end(&self, thread: &str) {
        let mut g = self.held();
        let Some(v) = g.get_mut(thread) else { return };
        for s in v.iter_mut() { s.ended = true; s.raw = String::new(); s.cuts = vec![] }
        v.retain(|s| !s.shown.is_empty());
        if v.is_empty() { g.remove(thread); }
    }
    /// The program threw away the reply being written and writes it again: its paragraphs go, whatever the new text is. One already finished waits for its message.
    pub fn dropped(&self, thread: &str) {
        let mut g = self.held();
        let Some(v) = g.get_mut(thread) else { return };
        let had = v.iter().any(|s| !s.ended && !s.shown.is_empty());
        v.retain(|s| s.ended);
        if v.is_empty() { g.remove(thread); }
        drop(g);
        if had { let _ = self.grew.send(thread.to_string()); }
    }
    /// Called with the model's write lock held, as these events join it: a view reads the thread with either the paragraphs or their message.
    /// `first`: the seq of the first one's log line.
    pub fn committed(&self, first: u64, events: &[Value]) {
        let mut g = self.held();
        if g.is_empty() { return }
        let took = |gone: &[Stream], seq: u64| {
            let mut t = self.took.lock().unwrap_or_else(|e| e.into_inner());
            t.extend(gone.iter().filter(|s| !s.shown.is_empty()).map(|s| (s.n, seq))); let over = t.len().saturating_sub(TOOK); t.drain(..over);
        };
        for (e, seq) in events.iter().zip(first..) {
            let th = e["thread"].as_str().unwrap_or("");
            let Some(v) = g.get_mut(th) else { continue };
            match e["$"].as_str() {
                Some("MessagePosted") if e["role"] == "assistant" => {
                    let text = e["text"].as_str().unwrap_or("");
                    // masked again: a secret saved since the paragraph showed is masked in the message. Messages come in the order they were
                    // written, so an older reply still held will have none.
                    let is = |s: &Stream| s.ended && text.trim_start().starts_with(mask::mask(&s.shown).trim_start());
                    if let Some(i) = v.iter().position(is) { took(&v[..=i], seq); v.drain(..=i); }
                }
                Some("TurnChanged") if e["state"] != "running" => { took(v, seq); v.clear() }
                _ => {}
            }
            if v.is_empty() { g.remove(th); }
        }
    }
    /// What `thread` shows of its replies not posted yet, oldest first: (row id, text).
    pub fn shown(&self, thread: &str) -> Vec<(String, String)> {
        self.held().get(thread).into_iter().flatten().filter(|s| !s.shown.is_empty()).map(|s| (format!("@paras:{thread}:{}", s.n), mask::mask(&s.shown))).collect()
    }
    /// Leaves in `rows` (id, text) those that still show to a client that was sent the log's first `upto` lines: a row whose message comes later stays.
    pub fn left(&self, rows: &mut Vec<(String, String)>, upto: u64) {
        let g = self.held(); let t = self.took.lock().unwrap_or_else(|e| e.into_inner());
        rows.retain(|(id, _)| {
            let Some((th, n)) = id.strip_prefix("@paras:").and_then(|r| r.rsplit_once(':')).and_then(|(th, n)| Some((th, n.parse::<u64>().ok()?))) else { return false };
            g.get(th).is_some_and(|v| v.iter().any(|s| s.n == n)) || t.iter().rev().any(|(x, seq)| *x == n && *seq > upto)
        });
    }
    pub fn watch(&self, client: u64, thread: Option<&str>) {
        let mut g = self.views.lock().unwrap_or_else(|e| e.into_inner());
        match thread { Some(t) if self.on => { g.insert(client, t.to_string()); } _ => { g.remove(&client); } }
    }
    pub fn watched_by(&self, client: u64, thread: &str) -> bool { self.views.lock().unwrap_or_else(|e| e.into_inner()).get(&client).is_some_and(|t| t == thread) }
}

#[cfg(test)]
#[path = "paras_tests.rs"]
mod tests;
