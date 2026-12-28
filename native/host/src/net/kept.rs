//! The terminals this hub's windows have open on other machines, by window. When the line to such a machine is lost, that machine keeps them for a
//! while (term/mod.rs `lose_machine_shells`); this hub asks for them again by their keys, so a window gets its program back without asking itself.
//! While the line is gone keys are refused at once: nothing is held and typed later.
use super::peerver;
use serde_json::{json, Value};
use tokio::sync::watch;
use std::{collections::{HashMap, HashSet}, sync::Mutex, time::{Duration, Instant}};

/// How long a lost terminal is asked for: what the owner keeps it, and a minute.
pub const ASK: Duration = Duration::from_secs(11 * 60);
/// What a key gets meanwhile.
pub const GONE: &str = "The line to that machine is gone: this was not typed.";

/// `Stop`: its line is gone, and the person has closed it since; it is stopped there when the line is back.
#[derive(Clone, Copy)]
enum Line { Good, Gone(Instant), Stop(Instant) }
impl Line { fn since(&self) -> Option<Instant> { match self { Line::Good => None, Line::Gone(t) | Line::Stop(t) => Some(*t) } } }
/// By (window, link, terminal there); the terminals (link, key) whose window has gone and whose machine is being told so; and the links whose lost terminals are being asked for (one asker each, however many there are).
#[derive(Default)]
struct Table { terms: HashMap<(u64, String, String), Line>, leaving: HashMap<(String, String), watch::Receiver<()>>, asking: HashSet<String> }
#[derive(Default)]
pub struct Kept(Mutex<Table>);
impl Kept {
    fn key(client: u64, link: &str, key: &str) -> (u64, String, String) { (client, link.into(), key.into()) }
    /// It answered: it is open, and its line is good.
    pub fn open(&self, client: u64, link: &str, key: &str) { self.0.lock().unwrap().terms.insert(Self::key(client, link, key), Line::Good); }
    pub fn closed(&self, client: u64, link: &str, key: &str) { self.0.lock().unwrap().terms.remove(&Self::key(client, link, key)); }
    /// The window is gone (closed, or a phone in the background). What is given back is held until its machine has been told.
    pub fn client_gone(&self, client: u64) -> watch::Sender<()> {
        let (tx, rx) = watch::channel(()); let mut t = self.0.lock().unwrap();
        t.leaving.retain(|_, rx| rx.has_changed().is_ok());
        let mine: Vec<_> = t.terms.keys().filter(|(c, _, _)| *c == client).cloned().collect();
        for k in mine { t.terms.remove(&k); t.leaving.insert((k.1, k.2), rx.clone()); }
        tx
    }
    /// The same terminal is asked for by a window that comes back: only once its machine knows that the old one is gone does it give it to another.
    pub async fn left(&self, link: &str, key: &str) {
        let rx = self.0.lock().unwrap().leaving.get(&(link.to_string(), key.to_string())).cloned();
        if let Some(mut rx) = rx { let _ = tokio::time::timeout(Duration::from_secs(20), rx.changed()).await; }
    }
    pub fn lost(&self, client: u64, link: &str, key: &str) -> bool { self.0.lock().unwrap().terms.get(&Self::key(client, link, key)).is_some_and(|l| l.since().is_some()) }
    pub fn stop(&self, client: u64, link: &str, key: &str) -> bool { matches!(self.0.lock().unwrap().terms.get(&Self::key(client, link, key)), Some(Line::Stop(_))) }
    /// The terminals open on `link`; `lose`: its line is gone.
    pub fn on(&self, link: &str, lose: bool) -> Vec<(u64, String)> {
        self.0.lock().unwrap().terms.iter_mut().filter(|((_, l, _), _)| l == link).map(|((c, _, k), at)| { if lose && at.since().is_none() { *at = Line::Gone(Instant::now()) } (*c, k.clone()) }).collect()
    }
    /// Whether the caller is the one that asks for the lost terminals of `link` now (`next` ends it).
    pub fn ask(&self, link: &str) -> bool { self.0.lock().unwrap().asking.insert(link.into()) }
    /// The lost terminals of `link`, each with whether it has been asked for long enough; None: there is none, and nobody asks any more.
    pub fn next(&self, link: &str) -> Option<Vec<(u64, String, bool)>> {
        let mut t = self.0.lock().unwrap();
        let v: Vec<_> = t.terms.iter().filter(|((_, l, _), _)| l == link).filter_map(|((c, _, k), at)| Some((*c, k.clone(), at.since()?.elapsed() > ASK))).collect();
        if v.is_empty() { t.asking.remove(link); return None }
        Some(v)
    }
    /// What a reply for a window says about its terminal. `local`: the parameters as the owner took them.
    pub fn answered(&self, client: u64, link: &str, m: &str, local: &Value, reply: &Value) {
        let (ok, asked) = (reply["ok"] == true, local["thread"].as_str().unwrap_or(""));
        match m {
            "machine.term.new" if ok => if let Some(k) = reply["result"]["key"].as_str().and_then(|k| k.rsplit_once('~')) { self.open(client, link, k.1) },
            "machine.term.read" if crate::term::machine_id(asked).is_some() => if ok { self.open(client, link, asked) } else { self.closed(client, link, asked) },
            "machine.term.stop" if ok || !self.lost(client, link, asked) => self.closed(client, link, asked),
            "machine.term.stop" => if let Some(l) = self.0.lock().unwrap().terms.get_mut(&Self::key(client, link, asked)) { *l = Line::Stop(l.since().unwrap_or_else(Instant::now)) },
            _ => {}
        }
    }
}
/// What the window is told of a terminal whose line is gone: `lost` when the owner keeps it, else "" (disconnected): one of an older build, or one
/// that said it restarts.
pub fn gone_state(home: &std::path::Path, link: &str) -> &'static str {
    if peerver::has_feature(home, link, peerver::KEPT) && !super::peerws::is_draining(home, link) { "lost" } else { "" }
}
pub fn state_frame(link: &str, key: &str, state: &str) -> Value { json!({"t":"term","thread":super::far::id(link, key),"b":[],"state":state}) }
/// The answer of `machine.term.read` as the frame that draws the screen anew.
pub fn screen_frame(link: &str, key: &str, r: &Value) -> Value {
    use base64::Engine;
    let b = r["b"].as_str().and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok()).unwrap_or_default();
    json!({"t":"term","thread":super::far::id(link, key),"b":b,"reset":[r["cols"], r["rows"]],"state":r["state"],"g":r["g"],"o":r["o"]})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)] async fn kept_for_a_window_that_comes_back_once_its_going_was_told() {
        let k = std::sync::Arc::new(Kept::default()); k.open(1, "p", "rterm:5"); k.left("p", "rterm:5").await;
        let told = k.client_gone(1); let k2 = k.clone(); let back = tokio::spawn(async move { k2.left("p", "rterm:5").await });
        tokio::time::sleep(Duration::from_secs(5)).await; assert!(!back.is_finished()); k.left("q", "rterm:5").await;
        drop(told); tokio::time::timeout(Duration::from_secs(1), back).await.unwrap().unwrap(); k.left("p", "rterm:5").await;
    }
    #[test] fn a_window_knows_its_terminals_and_which_line_is_gone() {
        let k = Kept::default(); let new = |key: &str| json!({"ok":true,"result":{"key":key}});
        k.answered(1, "p", "machine.term.new", &json!({}), &new("p~rterm:5")); k.answered(1, "q", "machine.term.new", &json!({}), &new("q~rterm:6"));
        k.answered(2, "p", "machine.term.new", &json!({}), &json!({"ok":false}));
        assert_eq!(k.on("p", true), [(1, "rterm:5".to_string())]);
        assert!(k.lost(1, "p", "rterm:5") && !k.lost(1, "q", "rterm:6") && !k.lost(2, "p", "rterm:5"));
        k.answered(1, "p", "machine.term.read", &json!({"thread":"rterm:5"}), &new("p~rterm:5")); assert!(!k.lost(1, "p", "rterm:5"));
        k.on("p", true); k.answered(1, "p", "machine.term.read", &json!({"thread":"rterm:5"}), &json!({"ok":false})); assert!(k.on("p", false).is_empty());
        k.answered(1, "q", "machine.term.stop", &json!({"thread":"rterm:6"}), &json!({"ok":true})); assert!(k.on("q", false).is_empty());
        k.open(5, "p", "rterm:1"); k.open(5, "p", "rterm:2"); k.open(5, "p", "rterm:3"); assert!(k.ask("p") && !k.ask("p") && k.ask("q")); // one asker for all of a link
        assert!(k.next("p").is_none() && k.ask("p")); k.on("p", true); k.open(5, "p", "rterm:3"); assert_eq!(k.next("p").unwrap().len(), 2); assert!(!k.ask("p")); k.client_gone(5);
        assert!(k.next("p").is_none() && k.ask("p"), "the next loss is asked for again");
        k.open(4, "p", "rterm:8"); k.on("p", true); k.answered(4, "p", "machine.term.stop", &json!({"thread":"rterm:8"}), &json!({"ok":false})); // (away)
        assert!(k.stop(4, "p", "rterm:8") && k.lost(4, "p", "rterm:8")); k.client_gone(4);
        k.open(3, "p", "rterm:7"); k.client_gone(3); assert!(k.on("p", false).is_empty());
    }
}
