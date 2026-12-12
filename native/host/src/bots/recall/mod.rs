//! Infinite context for bots (and any thread that asks for it): UniiChat's memory tree on the hub's log.
//!
//! A thread's conversation is its own rows, in log order: the person's and others' messages (user), its replies (you), its tool
//! calls (tool) and Backplane's notes (note). Message i is the i-th of them, so the numbering is the log's and never changes;
//! it is read from the model, not kept. Over the messages grows a binary tree of one-line summaries (tree.rs). A line the
//! compactor writes is a `RecallNoted` event (one per call, every line it wrote), and the view as a batch merge last left it a
//! `RecallView`: both fold into the bots world (world.rs `recall`), checkpointed with it, so a restart has the tree as it was
//! and the compactor goes on with what is not written.
//!
//! A thread with infinite context runs each new turn in a fresh provider session whose message starts with the view
//! (agents/recall.rs), and its agent has memory_zoom. The compactor is a cheap one-shot model (Settings `recall.provider`,
//! `recall.model`; Haiku by default) run through the agents' one-shot seam, which goes to a login that can take it in the
//! failover's order; a round it cannot run waits and is asked again later, so an outage only delays a line. Several lines go
//! in one call. The thread's whole history is the tree from the start: its old lines are written in the background, oldest
//! first (a recent long message first), and until then the view shows each message cut to a line.
pub mod tree;
pub mod kept;
pub mod progress;
pub use kept::Kept;

use crate::{agents::{mcp::ToolSet, Agents}, api::Fut, hub::Hub, store::Store};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::{HashMap, HashSet}, sync::{Arc, Mutex as StdMutex, Weak}, time::Duration};
use super::{rpc::{now_s, Bots}, world::World};
use tree::{Part, HIGH, NODE};

/// The nodes one compactor call writes at most, and the most bytes of input it reads.
const BATCH: usize = 16;
const BATCH_BYTES: usize = 32_000;
/// How much of a long message the compactor reads to compress it.
const SOURCE: usize = 8_000;
/// Calls that answered without a node's line before it is its source, cut (a refusal is its input's doing).
const TRIES: u32 = 3;
/// How much of a message one zoom gives.
const PAGE: usize = 16_000;
/// The messages at the end whose long leaves are written before the backlog.
const RECENT: usize = 64;
/// Who wrote a message, as the view says it.
const WHO: [&str; 4] = ["user", "you", "tool", "note"];

/// The compactor's brief: it writes the lines, nothing else.
pub const SYSTEM: &str = "You write the memory of an AI agent: one step of a binary tree of one-line summaries of its endless conversation in a thread. \
Each <task> below is either one message to compress into one line (kind=\"compress\"), or two adjacent lines of the conversation, oldest first, to merge into one line (kind=\"merge\"). \
Each line you write stands in for its input from now on, so keep what may matter later: names, numbers, paths, decisions, requests, results, promises and open questions; drop pleasantries and repetition. \
Messages are tagged with who wrote them: user (the person, or a report or another bot's message), you (the agent), tool (the agent's tool calls), note (the app's notes). \
Start a compressed message's line with its tag (\"user: \", \"you: \"); in a merged line name who said what. \
Each line is at most 512 bytes (about 70 words), plain text, no markdown, no line breaks. Do not answer the messages, do not do any work and do not use tools. \
Reply with exactly one line per task, each the task's id, a bar and the line: <id>|<line>. Nothing else.";

/// The flag (Settings > Agents, `recall.bots`): off by default, and while it is off nothing here runs (no thread has infinite
/// context, the compactor writes nothing, no memory_zoom).
pub fn enabled(w: &World) -> bool { w.setting("recall.bots", "off") == "on" }
/// The threads that run with infinite context, with the flag on: every live bot's own thread here unless its bot's `recall.bot.<id>`
/// is "off", and any thread whose `recall.thread.<id>` is "on" (a long-lived thread the person chose). None with the flag off.
pub fn on_threads(w: &World) -> HashSet<String> {
    if !enabled(w) { return HashSet::new() }
    let mut s: HashSet<String> = w.bots.values().filter(|b| !b.deleted && !b.thread.is_empty() && !b.id.contains('~') && w.setting(&format!("recall.bot.{}", b.id), "on") != "off").map(|b| b.thread.clone()).collect();
    s.extend(w.settings.entries_with_prefix("recall.thread.").into_iter().filter(|(_, v)| v == "on").map(|(k, _)| k["recall.thread.".len()..].to_string()));
    s
}
/// A bot's switch as its Settings show it (only shown with the flag on).
pub fn bot_on(w: &World, bot: &str) -> bool { enabled(w) && w.setting(&format!("recall.bot.{bot}"), "on") != "off" }

/// A message of the conversation: its log line, its line's bytes (fits: at most NODE), its shown bytes (clipped when > NODE), who wrote it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leaf { pub seq: u32, pub bytes: u32, pub shown_bytes: u16, pub who: u8 }
/// A row of the log as a message of the conversation: (who, text, when); None for a row that is not one (an empty message, an activity that is no tool call).
pub fn leaf_of(line: &str) -> Option<(u8, String, u64)> {
    let v: Value = serde_json::from_str(&crate::store::clean(line)).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string(); let at = v["at"].as_u64().unwrap_or(0);
    let (who, text) = match v["$"].as_str()? {
        "MessagePosted" => (match v["role"].as_str()? { "user" => 0, "assistant" => 1, "system" => 3, _ => return None }, crate::model::voice_mark::split(&s("text")).0),
        "ActivityLogged" if v["tone"] == "tool" => (2, s("summary")),
        _ => return None,
    };
    if text.trim().is_empty() { None } else { Some((who, text, at)) }
}

/// What writes the lines: a one-shot model call (the system prompt, the tasks) answering the lines, or why it could not.
pub trait Writer: Send + Sync {
    fn write<'a>(&'a self, thread: &'a str, system: &'a str, input: &'a str) -> Fut<'a, Result<String, String>>;
}
/// The real compactor: the agents' one-shot on `recall.provider` / `recall.model` (Haiku on Claude by default). Claude goes to a login
/// that can take it in the failover's order (the default login unless it is held, then the named accounts, a limit skipping one for an hour).
pub struct AgentsWriter(pub Weak<Agents>);
impl Writer for AgentsWriter {
    fn write<'a>(&'a self, thread: &'a str, system: &'a str, input: &'a str) -> Fut<'a, Result<String, String>> {
        Box::pin(async move {
            let ag = self.0.upgrade().ok_or("the hub is stopping")?;
            let p = ag.hub.setting("recall.provider").await.unwrap_or_default(); let m = ag.hub.setting("recall.model").await.unwrap_or_default();
            let (provider, model) = crate::agents::textgen::pick(&p, if m.trim().is_empty() { "haiku" } else { &m });
            let r = if provider == "claude" { ag.shot_healthy(&model, system, input, &format!("recall: {thread}")).await } else { ag.shot(provider, &model, system, input, &Default::default()).await };
            r.ok_or_else(|| format!("{provider} {model} gave no answer"))
        })
    }
}

/// A thread's messages as last read: how many of its own rows were read, and the messages among them.
#[derive(Default)]
struct Msgs { scanned: usize, leaves: Vec<Leaf> }

/// Cached `tree::flat(text).len()` for each node in a `RecallNoted` log line (1-based line -> vec of node flat lengths).
/// `RecallNoted` log lines are immutable once written, so entries never go stale.
type NotedLens = Arc<StdMutex<HashMap<usize, Vec<Option<u16>>>>>;

/// Two-generation bounded cache of parsed `RecallNoted` node texts keyed by 1-based log line.
/// `RecallNoted` log lines are immutable once written, so caching their node texts eliminates
/// repeated archive `store.get_many` decompression on every `Recall::view` call.
#[derive(Default)]
struct NotedTextsCache {
    new: HashMap<usize, Vec<Option<String>>>,
    old: HashMap<usize, Vec<Option<String>>>,
    bytes: usize,
}
impl NotedTextsCache {
    const MAX_EVENTS: usize = 2048;
    const MAX_BYTES: usize = 16 << 20;
    fn get(&mut self, line: usize) -> Option<Vec<Option<String>>> {
        if let Some(v) = self.new.get(&line) { return Some(v.clone()) }
        let v = self.old.remove(&line)?;
        self.put(line, v.clone());
        Some(v)
    }
    fn put(&mut self, line: usize, nodes: Vec<Option<String>>) {
        let sz: usize = 64 + nodes.iter().map(|o| 24 + o.as_ref().map_or(0, String::len)).sum::<usize>();
        if self.new.len() >= Self::MAX_EVENTS || self.bytes + sz > Self::MAX_BYTES {
            self.old = std::mem::take(&mut self.new);
            self.bytes = 0;
        }
        if self.new.insert(line, nodes).is_none() {
            self.bytes += sz;
        }
    }
}
type NotedTexts = Arc<StdMutex<NotedTextsCache>>;

fn parse_noted_texts(raw: &str) -> Vec<Option<String>> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v["nodes"].as_array().map(|arr| {
            arr.iter()
                .map(|n| n[2].as_str().map(str::to_string))
                .collect()
        }))
        .unwrap_or_default()
}

fn parse_noted_lens(raw: &str) -> Vec<Option<u16>> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v["nodes"].as_array().map(|arr| {
            arr.iter()
                .map(|n| n[2].as_str().map(|t| tree::flat(t).len().min(u16::MAX as usize) as u16))
                .collect()
        }))
        .unwrap_or_default()
}

fn name_len((l, i): Part) -> usize {
    fn digits(mut n: u64) -> usize {
        let mut d = 1;
        while n >= 10 { n /= 10; d += 1; }
        d
    }
    digits(i << l) + 1 + digits(1u64 << l)
}

/// The engine: reads conversations, gives views and zooms, and runs the compactor.
pub struct Recall {
    hub: Arc<Hub>, bots: Weak<Bots>, writer: Arc<dyn Writer>,
    msgs: tokio::sync::Mutex<HashMap<String, Msgs>>,
    noted_lens: NotedLens,
    noted_texts: NotedTexts,
    /// nodes a call is writing, the calls a node went unanswered, a thread held after a call failed (until, wait)
    busy: StdMutex<HashSet<(String, Part)>>, tries: StdMutex<HashMap<(String, Part), u32>>, hold: StdMutex<HashMap<String, (u64, u64)>>,
    kick: tokio::sync::Notify,
    /// what a thread's progress was last measured from (messages, lines written, the kept view's lines, held until): a round measures it again only when one moved
    measured: StdMutex<HashMap<String, (usize, usize, usize, Option<u64>)>>,
}

/// Reads a tree's lines and messages from the log for one view, zoom or batch (no lock held, nothing awaited).
struct Reader<'a> {
    store: &'a Store,
    kept: &'a Kept,
    leaves: &'a [Leaf],
    noted_lens: Option<&'a NotedLens>,
    noted_texts: Option<&'a NotedTexts>,
    events: RefCell<HashMap<usize, Vec<Option<String>>>>,
    raw_msgs: RefCell<HashMap<usize, String>>,
    shown: RefCell<HashMap<Part, String>>,
    lens: RefCell<HashMap<usize, Vec<Option<u16>>>>,
}
impl<'a> Reader<'a> {
    fn new(store: &'a Store, kept: &'a Kept, leaves: &'a [Leaf]) -> Self {
        Reader { store, kept, leaves, noted_lens: None, noted_texts: None, events: Default::default(), raw_msgs: Default::default(), shown: Default::default(), lens: Default::default() }
    }
    fn with_lens(store: &'a Store, kept: &'a Kept, leaves: &'a [Leaf], noted_lens: &'a NotedLens) -> Self {
        Self::with_caches(store, kept, leaves, noted_lens, None)
    }
    fn with_caches(store: &'a Store, kept: &'a Kept, leaves: &'a [Leaf], noted_lens: &'a NotedLens, noted_texts: Option<&'a NotedTexts>) -> Self {
        Reader { store, kept, leaves, noted_lens: Some(noted_lens), noted_texts, events: Default::default(), raw_msgs: Default::default(), shown: Default::default(), lens: Default::default() }
    }
    /// Batch-load flat line lengths for `RecallNoted` log lines not yet in `noted_lens` (256-line `store.get_many` chunks).
    fn preload_noted_lens(&self, lines: &[usize]) {
        if lines.is_empty() { return }
        let mut missing: Vec<usize> = Vec::new();
        {
            let mut local = self.lens.borrow_mut();
            if let Some(shared) = self.noted_lens {
                let g = shared.lock().unwrap();
                for &line in lines {
                    if line == 0 || local.contains_key(&line) { continue }
                    if let Some(v) = g.get(&line) {
                        local.insert(line, v.clone());
                    } else {
                        missing.push(line);
                    }
                }
            } else {
                for &line in lines {
                    if line > 0 && !local.contains_key(&line) { missing.push(line); }
                }
            }
        }
        if missing.is_empty() { return }
        missing.sort_unstable();
        missing.dedup();
        let mut newly: Vec<(usize, Vec<Option<u16>>)> = Vec::with_capacity(missing.len());
        for chunk in missing.chunks(256) {
            let idxs: Vec<usize> = chunk.iter().map(|&l| l - 1).collect();
            if let Ok(raws) = self.store.get_many(&idxs) {
                for (&line, raw) in chunk.iter().zip(raws) {
                    newly.push((line, parse_noted_lens(&raw)));
                }
            } else {
                for &line in chunk {
                    let v = self.store.get(line - 1).ok().map(|r| parse_noted_lens(&r)).unwrap_or_default();
                    newly.push((line, v));
                }
            }
        }
        {
            let mut local = self.lens.borrow_mut();
            for (line, v) in &newly { local.insert(*line, v.clone()); }
        }
        if let Some(shared) = self.noted_lens {
            let mut g = shared.lock().unwrap();
            for (line, v) in newly { g.insert(line, v); }
        }
    }
    /// Batch-prefetch `RecallNoted` events and leaf message lines for `parts` via `store.get_many`,
    /// serving previously-seen `RecallNoted` lines from `noted_texts` without disk/archive reads.
    fn preload_parts(&self, parts: &[Part]) {
        let mut noted_lines: Vec<usize> = Vec::new();
        let mut msg_lines: Vec<usize> = Vec::new();
        {
            let mut ev = self.events.borrow_mut();
            let rm = self.raw_msgs.borrow();
            let mut shared = self.noted_texts.map(|nt| nt.lock().unwrap());
            for &p in parts {
                if let Some((line, _)) = self.kept.at(p) {
                    if line > 0 && !ev.contains_key(&line) {
                        if let Some(hit) = shared.as_mut().and_then(|c| c.get(line)) {
                            ev.insert(line, hit);
                        } else {
                            noted_lines.push(line);
                        }
                    }
                } else if p.0 == 0 {
                    if let Some(l) = self.leaves.get(p.1 as usize) {
                        let line = l.seq as usize;
                        if line > 0 && !rm.contains_key(&line) { msg_lines.push(line); }
                    }
                }
            }
        }
        noted_lines.sort_unstable();
        noted_lines.dedup();
        msg_lines.sort_unstable();
        msg_lines.dedup();
        let mut newly_noted: Vec<(usize, Vec<Option<String>>)> = Vec::with_capacity(noted_lines.len());
        for chunk in noted_lines.chunks(256) {
            let idxs: Vec<usize> = chunk.iter().map(|&l| l - 1).collect();
            if let Ok(raws) = self.store.get_many(&idxs) {
                let mut ev = self.events.borrow_mut();
                for (&line, raw) in chunk.iter().zip(raws) {
                    let parsed = parse_noted_texts(&raw);
                    ev.insert(line, parsed.clone());
                    newly_noted.push((line, parsed));
                }
            }
        }
        if !newly_noted.is_empty() {
            if let Some(shared) = self.noted_texts {
                let mut c = shared.lock().unwrap();
                for (line, nodes) in newly_noted { c.put(line, nodes); }
            }
        }
        for chunk in msg_lines.chunks(256) {
            let idxs: Vec<usize> = chunk.iter().map(|&l| l - 1).collect();
            if let Ok(raws) = self.store.get_many(&idxs) {
                let mut rm = self.raw_msgs.borrow_mut();
                for (&line, raw) in chunk.iter().zip(raws) {
                    rm.insert(line, raw);
                }
            }
        }
    }
    fn fits(&self, i: u64) -> bool { self.leaves.get(i as usize).map_or(false, |l| l.bytes as usize <= NODE) }
    /// a node has its line: written, or a leaf that fits
    fn built(&self, p: Part) -> bool { self.kept.at(p).is_some() || (p.0 == 0 && self.fits(p.1)) }
    /// message i: (who, text, when)
    fn message(&self, i: u64) -> Option<(u8, String, u64)> {
        let l = self.leaves.get(i as usize)?;
        let line = l.seq as usize;
        if let Some(raw) = self.raw_msgs.borrow().get(&line) {
            return leaf_of(raw);
        }
        leaf_of(&self.store.get(line - 1).ok()?)
    }
    fn said(&self, i: u64) -> Option<String> { self.message(i).map(|(w, t, _)| tree::said(WHO[w as usize], &t)) }
    /// a node's line: written, or a leaf's own when it fits
    fn line(&self, p: Part) -> Option<String> {
        if let Some((line, k)) = self.kept.at(p) {
            let mut ev = self.events.borrow_mut();
            if !ev.contains_key(&line) {
                let nodes = self.noted_texts
                    .and_then(|nt| nt.lock().unwrap().get(line))
                    .unwrap_or_else(|| {
                        let parsed = self.store.get(line - 1).ok().map(|r| parse_noted_texts(&r)).unwrap_or_default();
                        if let Some(nt) = self.noted_texts { nt.lock().unwrap().put(line, parsed.clone()); }
                        parsed
                    });
                ev.insert(line, nodes);
            }
            if let Some(t) = ev.get(&line).and_then(|v| v.get(k)).and_then(|o| o.as_deref()) { return Some(t.to_string()) }
        }
        if p.0 == 0 && self.fits(p.1) { return self.said(p.1) }
        None
    }
    /// what the view shows for a node: its line, a long leaf cut, or WAIT
    fn shown(&self, p: Part) -> String {
        if let Some(s) = self.shown.borrow().get(&p) { return s.clone() }
        let s = self.line(p).or_else(|| if p.0 == 0 { self.said(p.1).map(|s| tree::clip(&s)) } else { None }).unwrap_or_else(|| tree::WAIT.to_string());
        self.shown.borrow_mut().insert(p, s.clone()); s
    }
    fn fallback_shown_len(&self, p: Part) -> usize {
        if p.0 == 0 {
            if let Some(l) = self.leaves.get(p.1 as usize) {
                return l.shown_bytes as usize;
            }
        }
        tree::WAIT.len()
    }
    /// Exact byte length of `tree::line(p, &self.shown(p))` + 1 (`\n`) computed from cached `Leaf.shown_bytes`
    /// and `noted_lens` without reading leaf messages from `Store`.
    fn size(&self, p: Part) -> usize {
        let text_len = if let Some((line, k)) = self.kept.at(p) {
            let cached = {
                let mut lens = self.lens.borrow_mut();
                if !lens.contains_key(&line) {
                    let from_shared = self.noted_lens.and_then(|nl| nl.lock().unwrap().get(&line).cloned());
                    let entry = match from_shared {
                        Some(v) => v,
                        None => {
                            let v = self.store.get(line - 1).ok().map(|r| parse_noted_lens(&r)).unwrap_or_default();
                            if let Some(nl) = self.noted_lens { nl.lock().unwrap().insert(line, v.clone()); }
                            v
                        }
                    };
                    lens.insert(line, entry);
                }
                lens.get(&line).and_then(|v| v.get(k)).copied().flatten()
            };
            match cached {
                Some(n) => n as usize,
                None => self.fallback_shown_len(p),
            }
        } else {
            self.fallback_shown_len(p)
        };
        name_len(p) + 2 + text_len
    }
    /// what the compactor reads for a node: a message (most of it), or the two lines it merges
    fn source(&self, p: Part) -> Option<String> {
        if p.0 == 0 { let (w, t, _) = self.message(p.1)?; return Some(tree::flat(&format!("{}: {}", WHO[w as usize], tree::cut(t.trim(), SOURCE)))) }
        let hs = tree::halves(p); let (a, b) = (self.line(hs[0])?, self.line(hs[1])?);
        Some(format!("{}\n{}", tree::line(hs[0], &a), tree::line(hs[1], &b)))
    }
}

/// The compactor's tasks, one per node.
pub fn tasks(batch: &[(Part, String)]) -> String {
    batch.iter().map(|((l, i), src)| { let kind = if *l == 0 { "compress" } else { "merge" }; format!("<task id=\"{l}/{i}\" kind=\"{kind}\" covers=\"{}\">\n{src}\n</task>\n", tree::name((*l, *i))) }).collect()
}
/// The compactor's answer as lines by node: `l/i|line`, nothing else counts.
pub fn answers(text: &str) -> HashMap<Part, String> {
    let mut out = HashMap::new();
    for raw in text.lines() {
        let l = raw.trim().trim_start_matches(['-', '*', '`', ' ']);
        let Some((id, line)) = l.split_once('|') else { continue };
        let Some((a, b)) = id.trim().trim_start_matches("id=").trim_matches('"').split_once('/') else { continue };
        let (Ok(a), Ok(b)) = (a.trim().parse::<u32>(), b.trim().parse::<u64>()) else { continue };
        let line = tree::flat(line.trim().trim_matches('`')).trim().to_string();
        if !line.is_empty() { out.insert((a, b), clean(&line)); }
    }
    out
}
/// A line within NODE bytes: cut at a word, "..." after it.
pub fn clean(line: &str) -> String {
    if line.len() <= NODE { return line.to_string() }
    let c = tree::cut(line, NODE - 3); let c = match c.rfind(' ') { Some(k) if k > NODE / 2 => &c[..k], _ => c };
    format!("{}...", c.trim_end())
}

impl Recall {
    pub fn new(bots: &Arc<Bots>, writer: Arc<dyn Writer>) -> Arc<Recall> {
        let r = Arc::new(Recall { hub: bots.hub.clone(), bots: Arc::downgrade(bots), writer, msgs: Default::default(), noted_lens: Default::default(), noted_texts: Default::default(), busy: Default::default(), tries: Default::default(), hold: Default::default(), kick: Default::default(), measured: Default::default() });
        let _ = bots.recall.set(r.clone()); r
    }
    /// Whether the thread runs with infinite context, as last folded.
    pub fn on(&self, thread: &str) -> bool { self.bots.upgrade().map_or(false, |b| b.recall_on.read().unwrap().contains(thread)) }

    /// The thread's messages, the new ones read from the log (off the runtime's workers: a long history is read once).
    pub async fn leaves(&self, th: &str) -> Vec<Leaf> {
        let mut g = self.msgs.lock().await;
        let m = g.entry(th.to_string()).or_default();
        let snap = { let model = self.hub.model().await; if model.count(th) <= m.scanned { return m.leaves.clone() } model.own_ents_snap(th) };
        let (store, from) = (self.hub.store.clone(), m.scanned);
        let (upto, new) = tokio::task::spawn_blocking(move || {
            let ents = snap.read();
            let upto = ents.len();
            let mut out = Vec::new();
            for chunk in ents[from..].chunks(256) {
                let idxs: Vec<usize> = chunk.iter().filter(|e| e.seq > 0).map(|e| e.seq as usize - 1).collect();
                let seqs: Vec<u32> = chunk.iter().filter(|e| e.seq > 0).map(|e| e.seq).collect();
                let Ok(lines) = store.get_many(&idxs) else { continue };
                for (seq, line) in seqs.into_iter().zip(lines) {
                    if let Some((w, t, _)) = leaf_of(&line) {
                        let said = tree::said(WHO[w as usize], &t);
                        let shown_bytes = if said.len() <= NODE { said.len() } else { tree::clip(&said).len() } as u16;
                        out.push(Leaf { seq, bytes: said.len() as u32, shown_bytes, who: w });
                    }
                }
            }
            (upto, out)
        }).await.unwrap_or((from, Vec::new()));
        m.scanned = upto; // a row filed meanwhile is read next time
        m.leaves.extend(new); m.leaves.clone()
    }
    async fn kept(&self, th: &str) -> Kept { match self.bots.upgrade() { Some(b) => b.world_read().await.recall.get(th).cloned().unwrap_or_default(), None => Kept::default() } }

    /// The block a fresh turn starts with: the doc and the view of the conversation up to the turn's own messages (the person's and
    /// the notes at its end, which the turn's message carries whole). A batch merge it makes is kept (`RecallView`). "" for no conversation.
    pub async fn view(&self, th: &str) -> String {
        let leaves = self.leaves(th).await;
        let mut to = leaves.len(); while to > 0 && matches!(leaves[to - 1].who, 0 | 3) { to -= 1 }
        if to == 0 { return String::new() }
        let kept = self.kept(th).await;
        let (store, noted_lens, noted_texts) = (self.hub.store.clone(), self.noted_lens.clone(), self.noted_texts.clone());
        let (parts, changed, block) = tokio::task::spawn_blocking(move || {
            let r = Reader::with_caches(&store, &kept, &leaves, &noted_lens, Some(&noted_texts));
            r.preload_noted_lens(&kept.all_lines());
            let (parts, changed) = tree::fit(&kept.parts, to as u64, &|p| r.size(p), &|p| r.built(p), HIGH);
            let mut from = 0usize;
            let mut total: usize = parts.iter().map(|p| r.size(*p)).sum();
            while total > HIGH && from < parts.len() {
                total -= r.size(parts[from]);
                from += 1;
            }
            r.preload_parts(&parts[from..]);
            let lines: Vec<String> = parts[from..].iter().map(|p| tree::line(*p, &r.shown(*p))).collect();
            let block = tree::block_with_left(&lines, HIGH, from > 0);
            (parts, changed, block)
        }).await.unwrap_or_else(|_| (vec![], false, String::new()));
        if changed { if let Err(e) = self.hub.commit_many(&[json!({"$":"RecallView","thread":th,"parts":parts,"at":now_s()})]).await { eprintln!("recall: {th}: the view was not kept: {e:#}") } }
        block
    }

    /// memory_zoom: message `id` whole when n = 1 (a page from `at`), else the two lines line id+n was made from; a name that is
    /// no line lists the tree's roots.
    pub async fn zoom(&self, th: &str, id: u64, n: u64, at: usize) -> String {
        let leaves = self.leaves(th).await; let count = leaves.len() as u64;
        let kept = self.kept(th).await;
        let zone = match self.bots.upgrade() { Some(b) => { let w = b.world_read().await; let z = super::clock::Zones { settings: &w.settings }; z.rule(&z.person()) } None => None }.unwrap_or_else(super::clock::TzRule::utc0);
        let r = Reader::new(&self.hub.store, &kept, &leaves);
        if n == 1 && id < count {
            let Some((w, text, t)) = r.message(id) else { return format!("Message {id} could not be read.") };
            let page: String = text.chars().skip(at).take(PAGE).collect(); let more = text.chars().count() > at + PAGE;
            return format!("{id}+1|{} ({}): {page}{}", WHO[w as usize], zone.iso(t), if more { format!("\n(more: memory_zoom with at {})", at + PAGE) } else { String::new() });
        }
        match tree::part(count, id, n) {
            Some(p) => tree::halves(p).into_iter().map(|h| tree::line(h, &r.shown(h))).collect::<Vec<_>>().join("\n"),
            None => format!("No line {id}+{n}: n is a power of 2, id a multiple of n, and the conversation has {count} messages. The tree's roots: {}.", tree::roots(count).into_iter().map(tree::name).collect::<Vec<_>>().join(", ")),
        }
    }

    /// What the bot's Settings show: (messages, lines the compactor wrote, nodes it has still to write).
    pub async fn stats(&self, th: &str) -> (usize, usize, usize) {
        let leaves = self.leaves(th).await; let kept = self.kept(th).await;
        let r = Reader::new(&self.hub.store, &kept, &leaves);
        let left = tree::todo(leaves.len() as u64, &|p| r.built(p)).len();
        (leaves.len(), kept.written(), left)
    }

    /// How far the thread's tree is written (progress.rs), read from the log off the runtime's workers.
    pub async fn measure(&self, th: &str) -> progress::Progress {
        let leaves = self.leaves(th).await; let kept = self.kept(th).await;
        let retry = self.hold.lock().unwrap().get(th).map(|(u, _)| *u).filter(|u| *u > now_s());
        let (store, noted_lens) = (self.hub.store.clone(), self.noted_lens.clone());
        tokio::task::spawn_blocking(move || measure_of(&store, &kept, &leaves, retry, &noted_lens)).await.unwrap_or_default()
    }
    /// Measures the thread again (unless `force` is false and nothing it is measured from moved) and keeps its words for every client
    /// (progress.rs); when they changed, the phones and the web hear the thread again (data/1 `thread`) and the desktop's views are drawn
    /// again. Answers the words.
    pub async fn publish(&self, th: &str, force: bool) -> Value {
        let leaves = self.leaves(th).await.len(); let kept = self.kept(th).await;
        let retry = self.hold.lock().unwrap().get(th).map(|(u, _)| *u).filter(|u| *u > now_s());
        let sig = (leaves, kept.written(), kept.parts.len(), retry);
        let home = self.hub.cfg.home.clone();
        if !force && self.measured.lock().unwrap().get(th) == Some(&sig) { if let Some(v) = progress::shown(&home, th) { return v } }
        let p = self.measure(th).await;
        let zone = match self.bots.upgrade() { Some(b) => { let w = b.world_read().await; let z = super::clock::Zones { settings: &w.settings }; z.rule(&z.person()) } None => None }.unwrap_or_else(super::clock::TzRule::utc0);
        let v = progress::json(&p, &|t| { let w = zone.wall(t); format!("{:02}:{:02}", w % 86400 / 3600, w % 3600 / 60) });
        self.measured.lock().unwrap().insert(th.to_string(), sig);
        if progress::keep(&home, th, v.clone()) { let _ = self.hub.frames.send(json!({"t":"memory","thread":th})); self.hub.bump_views(); }
        v
    }
    /// Forgets the words of threads that no longer have infinite context, and tells the clients.
    fn unpublish(&self, on: &HashSet<String>) {
        let gone = progress::retain(&self.hub.cfg.home, &|t| on.contains(t));
        { let mut m = self.measured.lock().unwrap(); m.retain(|t, _| on.contains(t)); }
        for t in &gone { let _ = self.hub.frames.send(json!({"t":"memory","thread":t})); }
        if !gone.is_empty() { self.hub.bump_views(); }
    }

    /// The compactor's loop: a round every 20 s, or when kicked. Nothing runs on a copy of a log or in safe mode.
    pub fn start(self: &Arc<Self>) {
        if crate::copy::on() || crate::guard::safe() { return }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            // the hub's start first; the progress every client shows a few seconds in, before the first round
            tokio::time::sleep(Duration::from_secs(5)).await;
            if let Some(r) = me.upgrade() { let ths: Vec<String> = match r.bots.upgrade() { Some(b) => { let _ = b.world_read().await; b.recall_on.read().unwrap().iter().cloned().collect() } None => return }; for th in &ths { r.publish(th, false).await; } }
            tokio::time::sleep(Duration::from_secs(25)).await;
            loop {
                let Some(r) = me.upgrade() else { return };
                r.round().await;
                tokio::select! { _ = r.kick.notified() => {}, _ = tokio::time::sleep(Duration::from_secs(20)) => {} }
            }
        });
    }
    pub fn kick(&self) { self.kick.notify_one() }

    /// One round: batches of every thread with infinite context, `recall.jobs` calls at once (2 by default), until nothing is left
    /// to write or every thread with work is held. Answers how many lines were written.
    pub async fn round(self: &Arc<Self>) -> usize {
        let jobs = self.hub.setting("recall.jobs").await.and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(2).clamp(1, 8);
        let mut ths: Vec<String> = match self.bots.upgrade() { Some(b) => { let _ = b.world_read().await; b.recall_on.read().unwrap().iter().cloned().collect() } None => return 0 };
        ths.sort();
        self.unpublish(&ths.iter().cloned().collect());
        for th in &ths { self.publish(th, false).await; }
        let (mut set, mut written) = (tokio::task::JoinSet::new(), 0usize);
        loop {
            loop {
                let mut more = false;
                for th in &ths {
                    if set.len() >= jobs { break }
                    if self.hold.lock().unwrap().get(th).map_or(false, |(until, _)| *until > now_s()) { continue }
                    let Some(batch) = self.batch(th).await else { continue };
                    // again: a call on this thread that failed while the batch was made (it awaits) has held the thread and let its nodes go, so the batch may be them, re-sent
                    // straight after the outage, and its answer would clear the hold. A call sets the hold before it lets its nodes go, and nothing awaits from here to the spawn
                    if self.hold.lock().unwrap().get(th).map_or(false, |(until, _)| *until > now_s()) { continue }
                    { let mut b = self.busy.lock().unwrap(); for (p, _) in &batch { b.insert((th.clone(), *p)); } }
                    let (me, th2) = (self.clone(), th.clone()); set.spawn(async move { me.write(&th2, batch).await }); more = true;
                }
                if !more || set.len() >= jobs { break }
            }
            match set.join_next().await { Some(Ok(n)) => written += n, Some(Err(_)) => {} None => break }
        }
        written
    }

    /// The next nodes of a thread to write, at most BATCH and BATCH_BYTES of input (one at least): its recent long messages first,
    /// then the rest in the order the messages came. None when it has nothing to write that no call is writing.
    async fn batch(&self, th: &str) -> Option<Vec<(Part, String)>> {
        let leaves = self.leaves(th).await; let kept = self.kept(th).await;
        let busy: HashSet<Part> = self.busy.lock().unwrap().iter().filter(|(t, _)| t == th).map(|(_, p)| *p).collect();
        let r = Reader::new(&self.hub.store, &kept, &leaves);
        let todo: Vec<Part> = tree::todo(leaves.len() as u64, &|p| r.built(p)).into_iter().filter(|p| !busy.contains(p)).collect();
        let recent = |p: &Part| p.0 == 0 && p.1 as usize + RECENT >= leaves.len();
        let (mut out, mut bytes) = (vec![], 0usize);
        for p in todo.iter().filter(|p| recent(p)).chain(todo.iter().filter(|p| !recent(p))) {
            let Some(src) = r.source(*p) else { continue };
            if !out.is_empty() && (out.len() >= BATCH || bytes + src.len() > BATCH_BYTES) { break }
            bytes += src.len(); out.push((*p, src));
        }
        if out.is_empty() { None } else { Some(out) }
    }

    /// One compactor call for a batch: its lines kept in one RecallNoted. A node it did not answer waits for the next round; after
    /// TRIES unanswered calls its line is its source, cut. A call that fails holds the thread (a minute, doubling to half an hour).
    async fn write(&self, th: &str, batch: Vec<(Part, String)>) -> usize {
        let res = self.writer.write(th, SYSTEM, &tasks(&batch)).await;
        let mut nodes = vec![];
        match res {
            Err(e) => {
                let mut h = self.hold.lock().unwrap(); let wait = h.get(th).map_or(60, |(_, w)| (w * 2).min(1800));
                h.insert(th.to_string(), (now_s() + wait, wait)); eprintln!("recall: {th}: the compactor gave nothing ({e}); asked again in {wait} s");
            }
            Ok(ans) => {
                self.hold.lock().unwrap().remove(th);
                let got = answers(&ans);
                for (p, src) in &batch {
                    if let Some(l) = got.get(p) { nodes.push(json!([p.0, p.1, l])); self.tries.lock().unwrap().remove(&(th.to_string(), *p)); continue }
                    let mut t = self.tries.lock().unwrap(); let n = t.entry((th.to_string(), *p)).or_insert(0); *n += 1;
                    if *n >= TRIES { nodes.push(json!([p.0, p.1, clean(&tree::flat(src))])); t.remove(&(th.to_string(), *p)); }
                }
            }
        }
        let n = nodes.len();
        if n > 0 { if let Err(e) = self.hub.commit_many(&[json!({"$":"RecallNoted","thread":th,"nodes":nodes,"at":now_s()})]).await { eprintln!("recall: {th}: lines not kept: {e:#}") } }
        if let Some(b) = self.bots.upgrade() { let _ = b.world_read().await; } // the lines folded before the nodes are let go, so the next batch sees them written
        { let mut b = self.busy.lock().unwrap(); for (p, _) in &batch { b.remove(&(th.to_string(), *p)); } }
        self.publish(th, false).await;
        n
    }
}

/// A thread's progress from its messages, its tree as kept and its hold (progress.rs): the lines there and to write, the messages
/// whose own line is not written, and the view's bytes as the next turn would read it (a batch merge it would make included).
fn measure_of(store: &Store, kept: &Kept, leaves: &[Leaf], retry: Option<u64>, noted_lens: &NotedLens) -> progress::Progress {
    let r = Reader::with_caches(store, kept, leaves, noted_lens, None); let count = leaves.len() as u64;
    let (mut done, mut behind) = (0u64, 0u64);
    for l in 0..=40u32 { let n = count >> l; if n == 0 { break } for i in 0..n { if r.built((l, i)) { done += 1 } else if l == 0 { behind += 1 } } }
    let left = tree::todo(count, &|p| r.built(p)).len() as u64;
    let mut to = leaves.len(); while to > 0 && matches!(leaves[to - 1].who, 0 | 3) { to -= 1 }
    let view = if to == 0 {
        0
    } else {
        r.preload_noted_lens(&kept.all_lines());
        let (parts, _) = tree::fit(&kept.parts, to as u64, &|p| r.size(p), &|p| r.built(p), HIGH);
        parts.iter().map(|p| r.size(*p) as u64).sum()
    };
    progress::Progress { messages: count, done, total: progress::lines(count), left, behind, view, retry }
}

/// The agents' seam (agents/recall.rs).
pub struct Seam(pub Arc<Recall>);
impl crate::agents::recall::Recall for Seam {
    fn on(&self, thread: &str) -> bool { self.0.on(thread) }
    fn view<'a>(&'a self, thread: &'a str) -> Fut<'a, String> { Box::pin(async move { let v = self.0.view(thread).await; self.0.kick(); v }) }
}

/// memory_zoom on the agents' MCP server: listed in a thread with infinite context only.
pub struct Tools(pub Arc<Recall>);
pub fn zoom_def() -> Value {
    json!({"name":"memory_zoom","description":"Open a line of your memory view (the <chat> your turn started with). memory_zoom(id, n) gives the two lines line id+n was made from; memory_zoom(id, 1) gives message id whole, with who wrote it and when (a long one a page at a time: pass `at` as the answer says). A name that is no line, such as memory_zoom(0, 0), lists the tree's roots.",
        "inputSchema":{"type":"object","properties":{"id":{"type":"integer","description":"the first message the line covers (the number before +)"},"n":{"type":"integer","description":"how many messages it covers (the number after +)"},"at":{"type":"integer","description":"where a long message's page starts, in characters"}},"required":["id","n"]}})
}
impl ToolSet for Tools {
    fn list(&self, thread: &str) -> Vec<Value> { if self.0.on(thread) { vec![zoom_def()] } else { vec![] } }
    fn owns(&self, name: &str) -> bool { name == "memory_zoom" }
    fn call<'a>(&'a self, thread: &'a str, _name: &'a str, a: &'a Value) -> Fut<'a, (bool, Value)> {
        Box::pin(async move {
            if !self.0.on(thread) { return (false, json!({"error":"this thread has no memory tree (its infinite context is off)"})) }
            let num = |k: &str| match &a[k] { Value::Number(n) => n.as_u64(), Value::String(s) => s.trim().parse().ok(), _ => None };
            let (Some(id), Some(n)) = (num("id"), num("n")) else { return (false, json!({"error":"memory_zoom needs id and n, the two numbers of a line's name id+n"})) };
            (true, Value::String(self.0.zoom(thread, id, n, num("at").unwrap_or(0) as usize).await))
        })
    }
}

#[cfg(test)]
mod tests;
