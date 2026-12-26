//! Always-on dictation (pure; docs/voice.md "Always on"): the microphone stays open and a message starts by itself at the first real words, goes into
//! a fresh draft of the open thread (or the one named first: "Bub, …", "KiCad thread, …"), and end of turn (eot.rs) sends it; then it listens again.
//! What is heard before a message starts is not written and goes nowhere: fillers ("um", "uh"), coughs, keys and fans never start one.
use super::page::Prefs;
use super::vdict::VW;
use super::words::{alnum, lower};

pub const ON: &str = "voice.always";
pub const WORDS: &str = "voice.always.words";
pub const SPEECH_MS: &str = "voice.always.ms";
pub const SPEAKER: &str = "voice.always.speaker";
pub const PAUSE_CALL: &str = "voice.always.pause.call";
pub const PAUSE_LOCK: &str = "voice.always.pause.lock";
pub const PAUSE_AWAY: &str = "voice.always.pause.away";
pub const TARGET: &str = "voice.always.target";
/// Apps whose use of the microphone does not pause always-on (comma separated, matched in their names).
pub const IGNORE: &str = "voice.always.ignore";
/// A word as sure as this (the engine's percent) counts toward starting a message.
pub const MIN_P: u32 = 60;
const FILLERS: [&str; 14] = ["um", "uh", "uhm", "umm", "er", "erm", "ah", "ahh", "hmm", "hm", "mm", "mhm", "oh", "eh"];

#[derive(Clone, Debug, PartialEq)]
pub struct Cfg { pub ignore: Vec<String>, pub on: bool, pub gate: Gate, pub speaker: bool, pub pause_call: bool, pub pause_lock: bool, pub pause_away: bool, /** "open" (the open thread, else Bub) or "bub" */ pub target: String }
impl Cfg {
    pub fn of(p: &Prefs) -> Cfg {
        let get = |k: &str| p.get(k).map_or("", String::as_str);
        Cfg { ignore: get(IGNORE).split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(), on: get(ON) == "on", gate: Gate { min_words: get(WORDS).parse().unwrap_or(1).clamp(1, 5), min_ms: get(SPEECH_MS).parse().unwrap_or(0).min(3000), min_p: MIN_P },
            speaker: get(SPEAKER) == "on", pause_call: get(PAUSE_CALL) != "off", pause_lock: get(PAUSE_LOCK) != "off", pause_away: get(PAUSE_AWAY) == "on",
            target: if get(TARGET) == "bub" { "bub".into() } else { "open".into() } }
    }
}

/// What starts a message: this many real words (not fillers, sure enough), spanning this much speech.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gate { pub min_words: usize, pub min_ms: u32, pub min_p: u32 }
fn word(w: &str) -> String { lower(w).chars().filter(|c| alnum(*c) || *c == '\'').collect() }
pub fn filler(w: &str) -> bool { let k = word(w); k.is_empty() || FILLERS.contains(&k.as_str()) }
impl Gate {
    /// The words of an utterance so far start a message.
    pub fn passes(&self, ws: &[VW]) -> bool {
        let real: Vec<&VW> = ws.iter().filter(|w| !filler(&w.w) && w.p >= self.min_p).collect();
        if real.len() < self.min_words { return false }
        // timed words (the local engine): the speech they span, in centiseconds; the cloud's carry no times
        let timed = ws.iter().any(|w| w.e > 0);
        !timed || self.min_ms == 0 || (real.last().map_or(0, |l| l.e).saturating_sub(real.first().map_or(0, |f| f.s)) * 10) >= self.min_ms
    }
}

/// A name said first, before a comma ("Bub, …", "KiCad thread, …"): how many words it takes and the name (lower case, without "thread").
pub fn route(ws: &[VW]) -> Option<(usize, String)> {
    // one or two words, or three when the third is "thread" ("KiCad board thread,")
    let at = ws.iter().take(3).position(|w| w.w.ends_with(','))?;
    if at == 2 && word(&ws[2].w) != "thread" { return None }
    if at + 1 >= ws.len() { return None } // the message itself must follow
    let name: Vec<String> = ws[..=at].iter().map(|w| word(&w.w)).filter(|w| !w.is_empty() && w != "thread" && w != "hey" && w != "ok" && w != "okay").collect();
    (!name.is_empty()).then(|| (at + 1, name.join(" ")))
}
/// The thread (or bot chat) a spoken name means, from (id, title) pairs: a whole-word match of the title's start, else of any of its words; none
/// when two match as well.
pub fn resolve<'a>(name: &str, targets: &'a [(String, String)]) -> Option<&'a str> {
    let n = name.trim(); if n.is_empty() { return None }
    let norm = |t: &str| t.split_whitespace().map(word).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let starts: Vec<&(String, String)> = targets.iter().filter(|(_, t)| { let t = norm(t); t == n || t.starts_with(&format!("{n} ")) }).collect();
    if starts.len() == 1 { return Some(&starts[0].0) }
    let has: Vec<&(String, String)> = targets.iter().filter(|(_, t)| format!(" {} ", norm(t)).contains(&format!(" {n} "))).collect();
    (starts.is_empty() && has.len() == 1).then(|| has[0].0.as_str())
}

// ---- auto-pause: what pauses always-on, read from the system (Linux; elsewhere nothing pauses it but the person)

/// Other apps capturing a microphone now: a call, a meeting, a voice chat, a recording. From `pactl -f json list source-outputs` (`properties`)
/// or `pw-dump` (capture streams: `info.props` with media.class Stream/Input/Audio). Ours (pw-record, parecord, arecord, backplane) and the
/// person's `ignore` list are not counted; monitors of outputs are not microphones. (Discord keeps its stream while in a voice channel, and it
/// cannot be told from a call by its state: both run uncorked; 2026-11-11.)
pub fn capturing(json: &str, ignore: &[String]) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return vec![] };
    let mut out: Vec<String> = vec![];
    for o in v.as_array().into_iter().flatten() {
        // pw-dump lists everything PipeWire has (each with a `type`), also what has no `info.props`: only a capture stream counts there. pactl lists nothing but capture streams
        let (node, pipewire) = (&o["info"]["props"], o["type"].as_str().is_some_and(|t| t.starts_with("PipeWire:")));
        let p = if pipewire || node.is_object() { if !node["media.class"].as_str().is_some_and(|c| c.starts_with("Stream/Input/Audio")) { continue } node } else { &o["properties"] };
        let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
        let (app, bin) = (s("application.name"), s("application.process.binary"));
        let ours = ["pw-record", "parecord", "arecord", "backplane-voice", "backplane"].iter().any(|x| bin == *x || app.eq_ignore_ascii_case(x)) || app.to_lowercase().contains("backplane");
        let monitor = s("target.object").ends_with(".monitor") || o["source"].as_str().map_or(false, |x| x.ends_with(".monitor"));
        let ignored = ignore.iter().any(|i| !i.trim().is_empty() && (app.to_lowercase().contains(&i.trim().to_lowercase()) || bin.to_lowercase().contains(&i.trim().to_lowercase())));
        if ours || monitor || ignored { continue }
        let name = if !app.is_empty() { app } else if !bin.is_empty() { bin } else { "another app".into() };
        if !out.contains(&name) { out.push(name) }
    }
    out
}
/// A graphical session of this user is locked (`loginctl show-session <id> -p LockedHint -p Type` for each of `loginctl list-sessions`).
pub fn locked(show_session_outputs: &[String]) -> bool {
    show_session_outputs.iter().any(|o| { let g = |k: &str| o.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").trim().to_string(); g("LockedHint=") == "yes" && matches!(g("Type=").as_str(), "x11" | "wayland" | "mir" | "") })
}
/// Why always-on is paused now ("" when it listens), from what the system says and the settings.
pub fn pause_reason(c: &Cfg, apps: &[String], locked: bool, focused: bool) -> String {
    if c.pause_lock && locked { return "the screen is locked".into() }
    if c.pause_call && !apps.is_empty() { return format!("{} is using the microphone", apps.join(", ")) }
    if c.pause_away && !focused { return "Backplane is in the background".into() }
    String::new()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    /// What every PipeWire desktop lists with nobody recording: the last three have no `info.props`, and each was taken for "another app", so always-on stayed paused.
    const QUIET: &str = r#"{"id":0,"type":"PipeWire:Interface:Core","info":{"props":{"core.name":"pipewire-0"}}},
        {"id":40,"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Audio/Source","node.name":"made-up-microphone"}}},
        {"id":41,"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Stream/Output/Audio","application.name":"Made-up Player"}}},
        {"id":2,"type":"PipeWire:Interface:SecurityContext","version":3,"permissions":["r","w","x","m"],"props":{"object.serial":2}},
        {"id":3,"type":"PipeWire:Interface:Profiler","version":3,"permissions":["r","w","x","m"],"props":{"object.serial":3}},
        {"id":35,"type":"PipeWire:Interface:Metadata","version":3,"permissions":["r","w","x","m"],"props":{"metadata.name":"default"},"metadata":[]}"#;
    fn apps(more: &str) -> Vec<String> { super::capturing(&format!("[{QUIET}{more}]"), &[]) }
    fn stream(props: &str) -> String { format!(r#",{{"id":90,"type":"PipeWire:Interface:Node","info":{{"props":{{"media.class":"Stream/Input/Audio"{props}}}}}}}"#) }
    #[test] fn pw_dump_only_a_capture_stream_is_another_app() {
        assert!(apps("").is_empty(), "nobody records: {:?}", apps(""));
        // one that says no name records all the same
        assert_eq!(apps(&(stream(r#","application.name":"Made-up Call""#) + &stream(""))), ["Made-up Call", "another app"]);
        let ours = stream(r#","application.name":"pw-record""#) + &stream(r#","application.process.binary":"backplane-voice""#);
        assert!(apps(&(ours + &stream(r#","application.name":"Made-up Meter","target.object":"made-up-speakers.monitor""#))).is_empty(), "ours, and what a speaker plays");
    }
    #[test] fn pactl_lists_capture_streams_only() {
        let of = |j: &str| super::capturing(j, &["Music".into()]);
        assert_eq!(of(r#"[{"index":7,"source":"51","properties":{"application.name":"Made-up Call"}},{"index":8,"source":"51","properties":{}}]"#), ["Made-up Call", "another app"]);
        assert!(of(r#"[{"index":9,"source":"made-up-speakers.monitor","properties":{"application.name":"Made-up Meter"}},{"index":10,"source":"51","properties":{"application.name":"parecord"}},{"index":11,"source":"51","properties":{"application.name":"Made-up Music"}}]"#).is_empty());
        assert!(of("[]").is_empty());
    }
}
