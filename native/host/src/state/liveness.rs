//! Agent liveness: a progress gap is an episode, one nudge, then one escalation, ending only on real
//! progress. Notices only: nothing here kills, interrupts, cancels or restarts a process. Pure; the hub's minute tick reads the
//! record `liveness.<thread>` (a setting), asks `tick`, writes the record back and delivers the notices.
use super::json::*;
use serde_json::json;

#[derive(Clone, Debug, PartialEq)]
pub struct Live { pub last: u64, pub nudged: u64, pub stalled: bool, pub reported: bool, pub reason: String }
#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
pub struct Decision { pub live: Live, pub nudge: bool, pub notify: bool }

pub fn key(thread: &str) -> String { format!("liveness.{thread}") }

/// Liveness.number: leading decimal digits only; any other character gives the fallback, "" gives the fallback
fn number(text: &str, fallback: u64) -> u64 {
    if text.is_empty() { return fallback }
    let mut acc = 0u64;
    for c in text.chars() { match c.to_digit(10) { Some(d) => acc = acc.saturating_mul(10).saturating_add(d as u64), None => return fallback } }
    acc
}
fn raw(o: &serde_json::Value, k: &str, d: &str) -> String {
    match o.get(k) { Some(serde_json::Value::Number(n)) => n.to_string(), Some(serde_json::Value::String(s)) => s.clone(), _ => d.into() }
}
pub fn read(line: &str) -> Live {
    let o = parse_or_null(line);
    Live { last: number(&raw(&o, "last", "0"), 0), nudged: number(&raw(&o, "nudged", "0"), 0), stalled: gbool(&o, "stalled", false), reported: gbool(&o, "reported", false),
           reason: gstr(&o, "reason", "turn or owned work").into() }
}
pub fn write(l: &Live) -> String {
    show(&json!({"last": l.last, "nudged": l.nudged, "stalled": l.stalled, "reported": l.reported, "reason": l.reason}))
}
/// real progress: the clock never goes back, the episode ends
pub fn progress(l: &Live, now: u64, reason: &str) -> Live { Live { last: now.max(l.last), nudged: 0, stalled: false, reported: false, reason: reason.into() } }
#[cfg(test)]
pub fn escalate(waited: bool, l: &Live) -> Decision {
    if !waited { return Decision { live: l.clone(), nudge: false, notify: false } }
    Decision { live: Live { stalled: true, reported: true, ..l.clone() }, nudge: false, notify: !l.reported }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn l(last: u64, nudged: u64, stalled: bool, reported: bool) -> Live { Live { last, nudged, stalled, reported, reason: "r".into() } }
    #[test] fn liveness_launcher_notified_once() { assert!(!escalate(true, &l(1, 2, false, true)).notify); assert!(escalate(true, &l(1, 2, false, false)).notify);
        assert!(!escalate(false, &l(1, 2, false, true)).notify); assert!(!escalate(false, &l(1, 2, false, false)).notify); }
}
