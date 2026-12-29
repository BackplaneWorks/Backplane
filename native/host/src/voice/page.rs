//! Settings, Voice (pure): the rows every client draws, the desktop through the presenter and the phones through `voice.page`, from the `voice.*` settings and what the
//! hub last found out (`info`: `voice.key`, `voice.local`, `voice.devices`, `voice.job`; JSON texts). A button is a `setting key=value`, a `voice-op` for the hub or a
//! `voice-term`; the OpenAI key is a vault field saved as the API key named `KEY_NAME`, so it leaves the client the way every API key does.
use super::vdict::{self, Learned};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The name a Save of the OpenAI key goes by (`bots.voice` `api-add`): it is kept as dictation's key, not among the agents' API keys.
pub const KEY_NAME: &str = "@voice";
pub type Prefs = BTreeMap<String, String>;

fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value { json!({"label": label, "note": note, "buttons": buttons}) }
fn set<'a>(p: &'a Prefs, k: &str, dflt: &'a str) -> &'a str { #[cfg(test)] crate::state::noted::note(k); p.get(k).map_or(dflt, String::as_str) }
fn parsed(info: &Value, k: &str) -> Value { info[k].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null) }
fn mb(b: u64) -> u64 { b / 1_000_000 }

fn ready(l: &Value, m: &Value) -> bool { m["installed"] == true && l["runtime"] == true && l["vad"] == true }
fn progress(j: &Value) -> String {
    let what = j["what"].as_str().unwrap_or(""); let (done, total) = (j["done"].as_u64().unwrap_or(0), j["total"].as_u64().unwrap_or(0));
    if j["busy"].as_str().unwrap_or("").starts_with("remove:") { return "Removing the local model…".into() }
    if what.is_empty() { return "Starting download… You can leave Settings while it runs.".into() }
    if j["phase"] == "unpack" { return format!("Verifying and unpacking {what}…") }
    if total == 0 { return format!("Downloading {what} · {} MB received", mb(done)) }
    format!("Downloading {what} · {} / {} MB ({}%)", mb(done), mb(total), (done * 100 / total.max(1)).min(100))
}
/// The resident recognizer (`voice.resident`, resident.rs), after "ready.".
fn resident_note(info: &Value) -> String {
    let r = parsed(info, "voice.resident");
    match r["state"].as_str().unwrap_or("") {
        "loaded" => format!(" Kept loaded ({} MB of memory).", r["rss_mb"].as_u64().unwrap_or(0)),
        "loading" => " Loading…".into(),
        "held" => " Not kept loaded while memory is short.".into(),
        _ => String::new(),
    }
}
fn model_rows(p: &Prefs, info: &Value) -> Value {
    let (l, j) = (parsed(info, "voice.local"), parsed(info, "voice.job"));
    let id = vdict::model_id(set(p, "voice.model", ""));
    let m = l["models"].as_array().and_then(|a| a.iter().find(|m| m["id"] == id)).cloned().unwrap_or(Value::Null);
    let busy = j["busy"].as_str().map_or(false, |b| !b.is_empty());
    let err = j["error"].as_str().filter(|e| !e.is_empty()).or(l["error"].as_str().filter(|e| !e.is_empty()));
    let (name, size) = (m["label"].as_str().unwrap_or(id), m["size"].as_u64().unwrap_or(0));
    let note = if busy { progress(&j) }
        else if let Some(e) = err { if e.contains("voice helper is not installed") { "Voice helper not installed.".into() } else { format!("Download failed: {e}") } }
        else if l["supported"] == false { format!("Local dictation unavailable on {}.", l["platform"].as_str().unwrap_or("this machine")) }
        else if m["size"].is_null() { "Checking local voice helper…".into() }
        else if ready(&l, &m) { format!("{name} is ready.{}", resident_note(info)) }
        else if m["installed"] == true { "Additional files required to finish setup.".into() }
        else { format!("Not downloaded (~{} MB) for offline dictation.", mb(size)) };
    if busy { return row("Local model", &note, vec![]) }
    let mut b = vec![btn("English", "setting", "voice.model=parakeet-v2", id == "parakeet-v2"), btn("25 languages", "setting", "voice.model=parakeet-v3", id == "parakeet-v3")];
    if m["size"].is_null() || l["supported"] == false { b.push(btn("Check availability", "voice-op", "status", false)) }
    else if ready(&l, &m) { b.push(btn("Remove", "voice-op", &format!("remove:{id}"), false)) }
    else { b.push(btn(&if err.is_some() { "Retry download".to_string() } else { format!("Download {name} ({} MB)", mb(size)) }, "voice-op", &format!("install:{id}"), false)) }
    row("Local model", &note, b)
}
fn key_row(info: &Value, err: &str) -> Value {
    let key = info["voice.key"].as_str().unwrap_or("");
    let note = if !err.is_empty() { err.to_string() } else if key.is_empty() { "OpenAI dictation; kept in the vault.".into() } else { format!("Saved: {key}. Paste a new one to replace it.") };
    let mut b = vec![btn("Save", "secret-save", &format!("@apikey\u{1f}{KEY_NAME}"), true)]; if !key.is_empty() { b.push(btn("Remove", "voice-op", "unkey", false)) }
    let mut r = json!({"label": "OpenAI API key", "note": note, "fields": [{"name": "kval", "hint": "sk-…", "secret": true, "vault": true, "value": ""}], "buttons": b});
    if !err.is_empty() { r["tone"] = json!("bad") }
    r
}
fn mic_row(p: &Prefs, info: &Value) -> Value {
    let d = parsed(info, "voice.devices"); let cur = set(p, "voice.device", ""); let def = d["default"].as_str().unwrap_or("");
    let list = d["devices"].as_array().cloned().unwrap_or_default();
    let label = |name: &str| list.iter().find(|x| x["name"] == name).and_then(|x| x["label"].as_str().filter(|l| !l.is_empty())).unwrap_or(name).to_string();
    let mut b = vec![btn("Default", "setting", "voice.device=", cur.is_empty())];
    let mut opts = vec![json!({"value": "voice.device=", "label": if def.is_empty() { "Default".to_string() } else { format!("Default ({})", label(def)) }})];
    for x in &list {
        let n = x["name"].as_str().unwrap_or("");
        let lbl = label(n);
        b.push(btn(&lbl, "setting", &format!("voice.device={n}"), n == cur));
        opts.push(json!({"value": format!("voice.device={n}"), "label": lbl}));
    }
    let mut r = row("Microphone", "", b);
    r["select"] = json!({
        "id": "vdevice",
        "action": "setting",
        "current": format!("voice.device={cur}"),
        "currentLabel": if cur.is_empty() {
            if def.is_empty() { "Default".to_string() } else { format!("Default ({})", label(def)) }
        } else {
            label(cur)
        },
        "placeholder": "Search microphones…",
        "options": opts,
    });
    r
}
/// What `voice.page` answers and a `page` frame carries: the rows, the rarely needed ones marked and last as on the desktop's Voice page
/// (`present::settings::mark_adv`).
pub fn phone_rows(p: &Prefs, info: &Value) -> Vec<Value> { crate::present::settings::mark_adv("voice", rows(p, info, "", "")) }
/// The Voice page's rows. `term`: the Add a term field as typed; `key_err`: why the last key was refused.
pub fn rows(p: &Prefs, info: &Value, term: &str, key_err: &str) -> Vec<Value> {
    let eng = set(p, "voice.engine", "auto");
    let entries: Vec<(&String, &String)> = p.iter().filter(|(k, v)| k.starts_with(vdict::E_PRE) && !v.is_empty()).collect();
    let learned: Vec<(&String, &String)> = p.iter().filter(|(k, v)| k.starts_with(vdict::L_PRE) && !v.is_empty()).collect();
    let mut dict: Vec<Value> = vec![btn("Add", "voice-term", "", true)];
    dict.extend(entries.iter().map(|(k, v)| btn(&format!("{v} ×"), "setting", &format!("{k}="), false)));
    let fixes: Vec<Value> = learned.iter().map(|(k, v)| { let x = Learned::parse(v); btn(&format!("{} → {} · {}× ×", &k[vdict::L_PRE.len()..], x.out, x.yes), "setting", &format!("{k}="), x.trusted()) }).collect();
    let local_ready = { let l = parsed(info, "voice.local"); let id = vdict::model_id(set(p, "voice.model", "")); let m = l["models"].as_array().and_then(|a| a.iter().find(|m| m["id"] == id)).cloned().unwrap_or(Value::Null); ready(&l, &m) };
    let eng_note = if eng == "local" && !local_ready { "Works once the local model below is downloaded." }
        else { "Auto uses the local model, else OpenAI." };
    vec![
        row("Speech to text", eng_note, vec![btn("Auto", "setting", "voice.engine=auto", eng == "auto"), btn("On this machine", "setting", "voice.engine=local", eng == "local"), btn("OpenAI", "setting", "voice.engine=cloud", eng == "cloud")]),
        model_rows(p, info), key_row(info, key_err), mic_row(p, info),
        json!({"label": "Dictionary", "note": "KiCad = key cad (sounds like) · jason -> JSON (replace) · !um (drop)",
            "fields": [{"name": "vterm", "hint": "Add a term", "secret": false, "value": term}], "buttons": dict}),
        row("Learned fixes", if learned.is_empty() { "None yet. Use Fix on a misheard word." } else { "Each applies by itself once made twice." }, fixes),
        auto_send_row(p),
    ].into_iter().chain(always_rows(p, info)).chain(eot_rows(p, info)).chain(command_rows(p)).collect()
}
fn auto_send_row(p: &Prefs) -> Value {
    let on = set(p, super::AUTO_SEND, "") != "off";
    row(
        "Auto-send dictation",
        if on { "Send automatically after a pause, send phrase, or hold-to-talk." } else { "Off. Dictated text stays in the composer until you press Send." },
        vec![btn("On", "setting", &format!("{}=", super::AUTO_SEND), on), btn("Off", "setting", &format!("{}=off", super::AUTO_SEND), !on)],
    )
}
/// The info key of what cannot be seen where always-on's microphone is: "lock", "call", both with a comma.
pub const BLIND: &str = "voice.always.blind";
/// Always on (always.rs): on/off, what starts a message, what pauses it, where messages go.
fn always_rows(p: &Prefs, info: &Value) -> Vec<Value> {
    use super::always::{Cfg, IGNORE, ON, PAUSE_AWAY, PAUSE_CALL, PAUSE_LOCK, SPEECH_MS, TARGET, WORDS};
    let c = Cfg::of(p);
    let t = |label: &str, k: &str, on: bool, dflt_on: bool| btn(label, "setting", &format!("{k}={}", match (on, dflt_on) { (true, true) => "off", (true, false) => "", (false, true) => "", (false, false) => "on" }), on);
    let mut v = vec![row("Always on", "Keeps this machine's microphone open.",
        vec![btn("On", "setting", &format!("{ON}=on"), c.on), btn("Off", "setting", &format!("{ON}="), !c.on)])];
    if !c.on { return v }
    let (w, ms) = (c.gate.min_words, c.gate.min_ms);
    v.push(row("Start a message at", "", vec![btn("1 word", "setting", &format!("{WORDS}="), w == 1 && ms == 0), btn("2 words", "setting", &format!("{WORDS}=2"), w == 2),
        btn("400 ms of speech", "setting", &format!("{SPEECH_MS}={}", if ms > 0 { "" } else { "400" }), ms > 0)]));
    v.push(json!({"label": "Pause while", "note": if c.ignore.is_empty() { "The microphone is closed meanwhile.".to_string() } else { format!("The microphone is closed meanwhile. Not paused by: {}.", c.ignore.join(", ")) },
        "fields": [{"name": "valwign", "hint": "Apps that may use the microphone (comma separated)", "secret": false, "value": ""}],
        "buttons": [t("The screen is locked", PAUSE_LOCK, c.pause_lock, true), t("Another app uses the microphone", PAUSE_CALL, c.pause_call, true), t("Backplane is in the background", PAUSE_AWAY, c.pause_away, false), btn("Save apps", "voice-always-ignore", "", false)]}));
    let b = info[BLIND].as_str().unwrap_or(""); let (lock, call) = (c.pause_lock && b.contains("lock"), c.pause_call && b.contains("call"));
    if lock || call {
        v.push(row("Not seen on this machine", match (lock, call) { (true, true) => "Whether the screen is locked, and whether another app uses the microphone. The microphone stays open then.",
            (true, _) => "Whether the screen is locked. The microphone stays open then.", _ => "Whether another app uses the microphone. The microphone stays open then." }, vec![]));
    }
    let n: u32 = info["voice.print"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
    let note = if n >= super::speaker::ENROLLED { format!("Only your voice starts a message. Learned on this machine from {n} stretches.") }
        else { format!("Learning your voice from dictation: {n} of {} stretches. Until then any voice starts a message.", super::speaker::ENROLLED) };
    let note = if c.speaker { note } else { "Only your voice starts a message. Downloads a 40 MB model and learns your voice on this machine.".to_string() };
    let mut sb = vec![t("On", super::always::SPEAKER, c.speaker, false)]; if c.speaker { sb.push(btn("Re-enrol", "voice-op", "speaker-reset", false)) }
    v.push(row("Speaker check", &note, sb));
    v.push(row("Messages go to", "Say a thread's name first to send there.", vec![btn("The open thread (else Bub)", "setting", &format!("{TARGET}="), c.target == "open"), btn("Bub", "setting", &format!("{TARGET}=bub"), c.target == "bub")]));
    let _ = IGNORE; v
}
/// End of turn (eot.rs): on/off and how eager, and Jev (TypeSafe) with its key in the vault, its model, a test and what it last decided.
fn eot_rows(p: &Prefs, info: &Value) -> Vec<Value> {
    use super::eot::{self, CHOICES, JEV, KEY, LEARNED, MODEL, MODEL_DEFAULT, ON, THRESHOLD, THRESHOLD_DEFAULT};
    let on = set(p, ON, "") != "off"; let jev = set(p, JEV, "") == "on";
    let base: f64 = set(p, THRESHOLD, "").parse().unwrap_or(THRESHOLD_DEFAULT); let l = eot::Learned::parse(set(p, LEARNED, ""));
    let mut sens = vec![];
    for (t, name) in CHOICES { let label = if name.is_empty() { format!("{t:.2}") } else { format!("{name} {t:.2}") }; sens.push(btn(&label, "setting", &format!("{THRESHOLD}={}", if t == THRESHOLD_DEFAULT { String::new() } else { format!("{t}") }), (base - t).abs() < 1e-9)) }
    let now = (base + l.nudge).clamp(0.3, 0.95);
    let eager = if l.undone > 0 || l.sends > 0 { format!("Now {now:.2}, {:+.2} learned from your undos ({} sent, {} undone).", l.nudge, l.sends, l.undone) }
        else { format!("Now {now:.2}.") };
    let mut b = vec![btn("On", "setting", &format!("{ON}="), on), btn("Off", "setting", &format!("{ON}=off"), !on)]; if on && (l.undone > 0 || l.sends > 0) { b.push(btn("Reset learning", "setting", &format!("{LEARNED}="), false)) }
    let key_set = info["voice.eot.key"] == "set"; let test = parsed(info, "voice.eot.test"); let last = parsed(info, "voice.eot.last");
    let check = if let Some(e) = test["error"].as_str() { format!("Test failed: {e}") }
        else if let (Some(a), Some(b)) = (test["results"].get(0), test["results"].get(1)) { format!("Test: {:.2} in {} ms for a finished sentence, {:.2} in {} ms for one ending in “um”.", a["p"].as_f64().unwrap_or(0.0), a["ms"].as_u64().unwrap_or(0), b["p"].as_f64().unwrap_or(0.0), b["ms"].as_u64().unwrap_or(0)) }
        else if let (Some("jev"), Some(ms)) = (last["by"].as_str(), last["ms"].as_u64()) { format!("Last pause: Jev answered in {ms} ms.") }
        else if let Some(e) = last["error"].as_str() { format!("Last pause: the on-device model decided ({e}).") } else { String::new() };
    let mut jb = vec![btn("Save", "secret-save", &format!("{KEY}\u{1f}TypeSafe Jev API key, for dictation's end of turn"), true), btn("Use Jev", "setting", &format!("{JEV}={}", if jev { "" } else { "on" }), jev)];
    if key_set { jb.push(btn("Test", "voice-op", "jev-test", false)) }
    jb.push(btn("Save model", "voice-jev-model", "", false));
    let model = set(p, MODEL, MODEL_DEFAULT);
    let mut v = vec![
        row("Send when I'm done", "3 s to undo.", b),
        row("How eager", &eager, sens),
        json!({"label": "End of turn: Jev (TypeSafe)", "note": if key_set { "Key saved. Each pause sends the current draft to TypeSafe." } else { "Needs a TypeSafe API key. Each pause then sends the current draft to TypeSafe." },
            "fields": [{"name": "tskey", "hint": "TypeSafe API key", "secret": true, "vault": true, "value": ""}, {"name": "vjevmodel", "hint": MODEL_DEFAULT, "secret": false, "value": if model == MODEL_DEFAULT { "" } else { model }}],
            "buttons": jb}),
    ];
    if !check.is_empty() { v.push(row("Jev check", &check, vec![])) }
    v
}
/// Voice commands (cmds.rs): the send phrases, the extras, auto-send.
fn command_rows(p: &Prefs) -> Vec<Value> {
    use super::cmds::{self, AUTO, AUTO_CHOICES, CANCEL, NEWLINE, SCRATCH, SEND};
    let own = set(p, SEND, "").trim(); let off = own == "-"; let now = cmds::send_text(p);
    let note = if off { "Off. Enter phrases or press Default.".to_string() }
        else { format!("Say “{}” to auto-send after 3 s.", now.split(',').next().unwrap_or("").trim()) };
    let b = vec![btn("Save", "voice-phrases", "", false), btn("Default", "setting", &format!("{SEND}="), own.is_empty()), btn("Off", "setting", &format!("{SEND}=-"), off)];
    let toggle = |label: &str, k: &str| { let on = set(p, k, "") == "on"; btn(label, "setting", &format!("{k}={}", if on { "" } else { "on" }), on) };
    let auto = set(p, AUTO, ""); let mut ab = vec![btn("Off", "setting", &format!("{AUTO}="), auto.is_empty())];
    for s in AUTO_CHOICES { ab.push(btn(&format!("{s} s"), "setting", &format!("{AUTO}={s}"), auto == s.to_string())) }
    vec![
        json!({"label": "Send by voice", "note": note, "fields": [{"name": "vphrase", "hint": "Phrases, separated by commas", "secret": false, "value": ""}], "buttons": b}),
        row("Voice commands", "", vec![toggle("Scratch that", SCRATCH), toggle("New line", NEWLINE), toggle("Cancel message", CANCEL)]),
        row("Send after silence", "", ab),
    ]
}
/// What Save on Send by voice does: the phrases typed, as the setting (blank: none typed, and Save leaves the setting as it is).
pub fn phrases_setting(text: &str) -> (String, String) { (super::cmds::SEND.to_string(), super::cmds::phrases(text).iter().map(|p| p.join(" ")).collect::<Vec<_>>().join(", ")) }
/// What Add does: a setting for each line typed (blank lines and comments are nothing).
pub fn term_settings(text: &str) -> Vec<(String, String)> { text.lines().filter(|l| vdict::line_ok(l)).map(super::dictation::entry_kv).collect() }
