//! A request asked twice runs once. The asking hub sends a `/far/rpc` body over `/far/ws` and, when no answer comes within 20 s or the socket is
//! in doubt before that (net/life.rs), the same bytes again over plain HTTP: the first one may have been lost, or may only be slow. Every body
//! carries a number of its own (`n`, rpc.rs `nonced`), so the owner knows the second copy: it waits for the first one's answer and gets that. A
//! request that failed for the person and is asked again by hand has a new number and runs.
//!
//! The key is the link, the number and a hash of the body: a number that comes again after a restart or a clock set back never gets another
//! request's answer. Reads run again and nothing of theirs is kept; what is not known to be a read counts as a change (`reads`). A first copy that
//! ends without an answer (a panic, its task dropped), or with "not ready" from a hub that still starts, leaves nothing: the second one runs. Kept in memory only, so a restart of this hub between
//! the two copies still runs it twice.
use crate::api::HttpReply;
use serde_json::Value;
use std::{collections::{HashMap, VecDeque}, future::Future, sync::{Arc, Mutex}, time::Duration};
use tokio::{sync::OwnedMutexGuard, time::Instant};

/// Kept per link: this many requests, for this long, each with an answer of at most `ANSWER` bytes.
const KEEP: usize = 512;
const AGE: Duration = Duration::from_secs(15 * 60);
const ANSWER: usize = 64 << 10;

/// What the second copy gets. `Long`: it ran, its answer was too long to keep.
#[derive(Clone)]
enum Again { Reply(&'static str, String, Vec<u8>), Long }
/// Locked while the first copy runs; still None after that when it ended without an answer.
type Cell = Arc<tokio::sync::Mutex<Option<Again>>>;
/// `small`: a window's viewer, whose keys, wheel and resizes come many times a second.
struct Entry { key: String, small: bool, at: Instant, cell: Cell }
#[derive(Default)]
pub struct Once(Mutex<HashMap<String, VecDeque<Entry>>>);

impl Once {
    /// `run` for the first copy of a request from `link`, its answer for the next ones. `o` is the request, `body` its bytes as they came.
    pub async fn run(&self, link: &str, o: &Value, body: &[u8], run: impl Future<Output = HttpReply>) -> HttpReply {
        let (n, m) = (o["n"].as_str().unwrap_or(""), o["m"].as_str().unwrap_or(""));
        if n.is_empty() || reads(m, &o["p"]) { return run.await }
        let mut answer = match self.take(link, m == "viewer.call", format!("{n} {}", super::farblob::sha256_hex(body))) { Ok(first) => first, Err(cell) => cell.lock_owned().await };
        if let Some(a) = &*answer {
            eprintln!("far: {m} from {link} came twice and ran once");
            return match a.clone() {
                Again::Reply(status, ctype, body) => HttpReply { status, ctype, extra: String::new(), body },
                Again::Long => HttpReply { status: "200 OK", ctype: "application/json".into(), extra: String::new(),
                    body: serde_json::json!({"t":"reply","id":0,"ok":false,"code":"already_done","error":"That was already done there. Its answer was too long to send again."}).to_string().into_bytes() },
            }
        }
        let r = run.await;
        if super::rpc::is_not_ready(&r) { return r } // (nothing was done: the same request, asked again, runs)
        *answer = Some(if r.body.len() > ANSWER { Again::Long } else { Again::Reply(r.status, r.ctype.clone(), r.body.clone()) });
        r
    }
    /// The first copy gets the lock on its new entry, any other one the entry to wait for.
    fn take(&self, link: &str, small: bool, key: String) -> Result<OwnedMutexGuard<Option<Again>>, Cell> {
        let now = Instant::now(); let over = |e: &Entry| e.cell.try_lock().is_ok();
        let mut g = self.0.lock().unwrap();
        let q = g.entry(link.to_string()).or_default();
        while q.front().is_some_and(|e| now.duration_since(e.at) >= AGE && over(e)) { q.pop_front(); }
        if let Some(e) = q.iter().rev().find(|e| e.key == key) { return Err(e.cell.clone()) }
        // (a finished small one makes room first, so typing pushes out no new thread whose answer was lost; one that still runs goes last)
        if q.len() >= KEEP { let i = q.iter().position(|e| e.small && over(e)).or_else(|| q.iter().position(over)).unwrap_or(0); q.remove(i); }
        let cell = Cell::default(); let first = cell.clone().try_lock_owned().expect("a new lock is free");
        q.push_back(Entry { key, small, at: now, cell });
        Ok(first)
    }
}

/// The requests that change nothing here, so that running one again is only work. Each was read; a new one belongs here only when it is one too,
/// and must when its answer can pass `ANSWER`.
pub(super) fn reads(m: &str, p: &Value) -> bool {
    match m {
        "fs.list" | "fs.find" | "boards.list" | "git.diff" | "git.review" | "files.dir" | "files.get" | "files.git" | "viewer.documents" | "file.piece"
        | "browser.screen" | "browser.download.get" | "stage.has" | "design.sig" | "registry.get" | "bots.list" | "bots.room_image_get"
        | "kicad.manifest" | "kicad.blob" | "kicad.blobs" | "kicad.project" | "solidcraft.manifest" | "solidcraft.blob" | "solidcraft.blobs" | "solidcraft.project"
        | "fleet.node.info" | "fleet.node.status" | "home.ping" | "home.ready" | "home.ring" => true,
        // takes frames out of an outbox: a second one gets the next frames, as ever, and asks every 900 ms
        "viewer.pull" => true,
        // (`kicad.watch` says what a window looks at, the same however often)
        "viewer.call" => matches!(p["m"].as_str().unwrap_or(""), "kicad.watch" | "kicad.watch.set" | "kicad.resync" | "kicad.box_select" | "kicad.mech_select" | "kicad.info" | "kicad.warm" | "kicad.probe" | "history.steps" | "machine.term.read"),
        "mcp.call" => matches!(p["tool"].as_str().unwrap_or(""), "machine_list" | "thread_list" | "thread_read" | "plane_read"),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
