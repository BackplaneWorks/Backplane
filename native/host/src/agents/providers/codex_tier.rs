//! The speed a resumed Codex conversation runs at (#3930). `codex exec resume` takes the service tier saved in the conversation and ignores the one this turn
//! asks for, in its profile and as `-c`, and refuses `--service-tier` (codex-cli 0.167 to 0.180, all six changes between Normal, Fast and UltraFast; asked
//! upstream: openai/codex#71970). `codex exec fork` takes it: a new conversation id with the whole history, which later resumes hold at the new tier. So a turn
//! whose speed is not the saved one forks, and every other turn resumes: a fork has a prompt cache key of its own, so it is not made without need.
//!
//! The saved tier is read where Codex reads it: the last `thread_settings_applied` of this conversation in its rollout file. Without one Codex itself
//! takes the turn's configuration on resume, so nothing is forked.
use std::{collections::HashMap, io::{BufRead, Read as _, Seek, SeekFrom}, path::{Path, PathBuf}, sync::Mutex};
use serde_json::Value;

/// How this turn passes its tier: arguments for the command line (a trusted project's `.codex/config.toml` outranks the turn's profile file, not these),
/// the tier as Codex saves it, and whether the conversation has to be forked to run at it.
/// `totals`: the running token totals the conversation has now, as agents/codex.rs keeps them ("in/cached/written/out/reasoning"; "" not known).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Plan { pub args: Vec<String>, pub tier: String, pub fork: bool, pub totals: String }

const KEY: &str = "service_tier=";
/// A tier by the name Codex saves it under; "default" is Normal.
fn saved_name(tier: &str) -> &str { match tier { "fast" => "priority", "" => "default", t => t } }

/// The plan for a turn on `session` ("" a fresh one) whose speed dial gives `speed_args` (agents/speed.rs `how`; none: the model has no dial).
pub fn plan(session: &str, speed_args: &[String], codex_home: &Path) -> Plan {
    let own = std::fs::read_to_string(codex_home.join("config.toml")).ok().and_then(|t| crate::mcpx::toml::parse(&t).ok())
        .and_then(|v| v["service_tier"].as_str().map(|t| saved_name(t).to_string()));
    let asked = speed_args.iter().find_map(|a| a.strip_prefix(KEY)).map(saved_name);
    // Normal on the dial is not Fast, whatever Codex's own `/fast` left in the person's config; a tier the dial does not know (flex) stays theirs
    let other = own.as_deref().filter(|t| !["default", "priority", "ultrafast"].contains(t));
    // (bare, as `service_tier=fast`: no quotes to carry through a Windows launcher; a name TOML would read as something else keeps them)
    let say = |t: &str| vec!["-c".to_string(), if t.bytes().all(|b| b.is_ascii_lowercase()) && !["true", "false", "inf", "nan"].contains(&t) { format!("{KEY}{t}") } else { format!("{KEY}{}", Value::from(t)) }];
    let (tier, mut args) = match (asked, other) {
        (Some("default"), Some(t)) => (t.to_string(), say(t)),
        (Some(t), _) => (t.to_string(), speed_args.to_vec()),
        (None, t) => (t.unwrap_or("default").to_string(), vec![]),
    };
    let had = if session.is_empty() { None } else { saved(codex_home, session) }.unwrap_or_default();
    // a fork made for this tier that came out at another, and has that one still: something above the command line (a company's managed config) holds it,
    // and a fork at each turn would change nothing. One whose tier was changed since (Codex's `/fast`, in its own window) is forked as any other, and so is
    // one whose file no longer says how the fork came out: it cannot be read, or the conversation went back there and goes on in another file.
    let held = made_for(session, &tier) && had.whole && had.first == had.tier;
    // without a dial the person chose nothing: a fast tier left from another model ends, unless their own config has that one; none is entered, and nothing
    // else is changed (the config in force may be a project's)
    let leave = |t: &str| asked.is_some() || ["priority", "ultrafast", UNREAD].contains(&t) && own.as_deref() != Some(t);
    let fork = had.tier.as_ref().is_some_and(|t| *t != tier && leave(t)) && !held;
    if fork && args.is_empty() { args = say(&tier) }
    Plan { args, tier, fork, totals: had.totals }
}

/// The conversations this hub forked, and the tier each was made for.
static MADE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
pub fn made(session: &str, tier: &str) { keep(&MADE, session.into(), tier.into()) }
fn made_for(session: &str, tier: &str) -> bool { MADE.lock().unwrap().as_ref().is_some_and(|m| m.get(session).is_some_and(|t| t == tier)) }
/// Both maps only save work: one that is full starts again.
fn keep<K: Eq + std::hash::Hash, T>(m: &Mutex<Option<HashMap<K, T>>>, k: K, v: T) { let mut g = m.lock().unwrap(); let m = g.get_or_insert_with(HashMap::new); if m.len() >= 1024 { m.clear() } m.insert(k, v); }

/// What a rollout says of its conversation: the tier it was made with and the one a resume runs at (None: none saved), and its token totals.
#[derive(Clone, Default, Debug, PartialEq)]
struct Saved { first: Option<String>, tier: Option<String>, totals: String, /** the file the conversation was made in, and it was read */ whole: bool }
/// The tier of a rollout that cannot be read: it may be any, so it is none a turn asks for.
const UNREAD: &str = "?";
/// How far a rollout has been read, and the bytes just before: one can be a gigabyte, and each turn only adds to its end.
#[derive(Clone, Default)]
struct Read { to: u64, mark: Vec<u8>, saved: Saved }
static READ: Mutex<Option<HashMap<PathBuf, Read>>> = Mutex::new(None);

/// None: no rollout here, which a resume will say itself.
fn saved(codex_home: &Path, session: &str) -> Option<Saved> {
    let file = rollout(&codex_home.join("sessions"), session)?;
    let had = READ.lock().unwrap().as_ref().and_then(|m| m.get(&file).cloned()).unwrap_or_default();
    Some(match read_on(had, &file, session) {
        Ok((r, s)) => { let whole = !file.file_name().is_some_and(|n| n.to_string_lossy().contains(&format!("-{session}_"))); keep(&READ, file, r); Saved { whole, ..s } }
        Err(_) => Saved { tier: Some(UNREAD.into()), ..Default::default() },
    })
}
/// The conversation's rollout as Codex finds it by name: `sessions/<year>/<month>/<day>/rollout-<time>-<session>.jsonl`, the newest of several (one it went
/// back in goes on in a file of its own, `..-<session>_<rollout>.jsonl`), and `.zst` after it once Codex has compressed an old one.
fn rollout(sessions: &Path, session: &str) -> Option<PathBuf> {
    let ls = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let days = ls(sessions).into_iter().flat_map(|y| ls(&y)).flat_map(|m| ls(&m));
    days.flat_map(|d| ls(&d)).filter_map(|p| {
        let n = p.file_name()?.to_str()?; let plain = n.strip_suffix(".zst").unwrap_or(n); let at = plain.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
        let whose = at.split_once('_').map_or(at, |(a, _)| a).strip_suffix(session)?; if !whose.ends_with('-') { return None }
        Some(((at.to_string(), plain.len() == n.len()), p))
    }).max_by(|a, b| a.0.cmp(&b.0)).map(|(_, p)| p)
}
fn read_on(mut r: Read, file: &Path, session: &str) -> std::io::Result<(Read, Saved)> {
    const MARK: usize = 64;
    let mut f = std::fs::File::open(file)?;
    if file.extension().is_some_and(|e| e == "zst") {
        let d = ruzstd::decoding::StreamingDecoder::new(std::io::BufReader::new(f)).map_err(std::io::Error::other)?;
        let mut r = Read::default(); let s = lines(&mut r, std::io::BufReader::new(d), session)?; return Ok((r, s))
    }
    // the same file, longer: else from its start
    let mut mark = vec![0; r.mark.len()];
    if r.to > 0 && (f.seek(SeekFrom::Start(r.to - mark.len() as u64)).is_err() || f.read_exact(&mut mark).is_err() || mark != r.mark) { r = Read::default(); }
    f.seek(SeekFrom::Start(r.to))?;
    let s = lines(&mut r, std::io::BufReader::with_capacity(1 << 20, &mut f), session)?;
    r.mark = vec![0; MARK.min(r.to as usize)]; f.seek(SeekFrom::Start(r.to - r.mark.len() as u64))?; f.read_exact(&mut r.mark)?;
    Ok((r, s))
}
/// Reads `r` on to the end of its whole lines; what the file says with its last line too, which Codex takes without its newline once it is whole.
fn lines(r: &mut Read, mut f: impl BufRead, session: &str) -> std::io::Result<Saved> {
    let (set, used) = (memchr::memmem::Finder::new(b"\"thread_settings_applied\""), memchr::memmem::Finder::new(b"\"token_count\"")); let mut line = vec![];
    loop {
        line.clear();
        let n = f.read_until(b'\n', &mut line)?; let ours = set.find(&line).is_some() || used.find(&line).is_some();
        if n == 0 || line.last() != Some(&b'\n') { let mut s = r.saved.clone(); if ours { says(&mut s, &line, session) } return Ok(s) }
        r.to += n as u64;
        if ours { says(&mut r.saved, &line, session) }
    }
}
fn says(s: &mut Saved, line: &[u8], session: &str) {
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return }; let p = &v["payload"];
    if v["type"] != "event_msg" { return }
    if p["type"] == "token_count" { if let Some(u) = p["info"]["total_token_usage"].as_object() {
        s.totals = ["input_tokens", "cached_input_tokens", "cache_write_input_tokens", "output_tokens", "reasoning_output_tokens"].map(|k| u.get(k).and_then(Value::as_u64).unwrap_or(0).to_string()).join("/");
    } }
    // (a fork of an older Codex holds its source's lines too, which name the source)
    if p["type"] != "thread_settings_applied" || p["thread_id"].as_str().is_some_and(|t| t != session) { return }
    let tier = Some(saved_name(p["thread_settings"]["service_tier"].as_str().unwrap_or("")).to_string());
    if s.first.is_none() { s.first = tier.clone(); } s.tier = tier;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn applied(session: &str, tier: &str) -> String { format!("{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"thread_settings_applied\",\"thread_id\":\"{session}\",\"thread_settings\":{{\"model\":\"m\"{tier}}}}}}}\n") }
    fn home(name: &str) -> (crate::plat::tmp::TempDir, PathBuf) { let d = crate::plat::tmp::dir(name); let day = d.join("sessions/2027/01/01"); std::fs::create_dir_all(&day).unwrap(); (d, day) }
    fn dial(mode: &str) -> Vec<String> { vec!["-c".into(), format!("service_tier={mode}")] }
    #[test] fn the_saved_tier_is_the_last_one_of_this_conversation() {
        let (d, day) = home("ct-saved"); let f = day.join("rollout-2027-01-01T00-00-00-s1.jsonl");
        let tier = |d: &Path| saved(d, "s1").and_then(|s| s.tier); assert_eq!(saved(&d, "s1"), None, "no file");
        std::fs::write(&f, "{\"type\":\"session_meta\",\"payload\":{}}\n").unwrap(); assert_eq!(saved(&d, "s1"), Some(Saved { whole: true, ..Default::default() }), "a Codex that saves none");
        let add = |t: &str| std::fs::OpenOptions::new().append(true).open(&f).unwrap().write_all(t.as_bytes()).unwrap();
        add(&applied("s1", ",\"service_tier\":\"priority\"")); assert_eq!(tier(&d).as_deref(), Some("priority"));
        add(&applied("s0", ",\"service_tier\":\"ultrafast\"")); assert_eq!(tier(&d).as_deref(), Some("priority"), "another conversation's");
        add("{\"type\":\"response_item\",\"payload\":{\"text\":\"\\\"thread_settings_applied\\\"\"}}\n"); assert_eq!(tier(&d).as_deref(), Some("priority"), "only words");
        let next = applied("s1", ""); let (a, b) = next.split_at(40);
        add(a); assert_eq!(tier(&d).as_deref(), Some("priority"), "half a line"); add(b); assert_eq!(tier(&d).as_deref(), Some("default"), "no tier is Normal");
        add(applied("s1", ",\"service_tier\":\"ultrafast\"").trim_end()); assert_eq!(tier(&d).as_deref(), Some("ultrafast"), "a whole last line without its end, as Codex reads it");
        add("\n"); assert_eq!(tier(&d).as_deref(), Some("ultrafast"));
        std::fs::write(&f, applied("s1", ",\"service_tier\":\"flex\"")).unwrap(); assert_eq!(tier(&d).as_deref(), Some("flex"), "written anew");
        let longer = applied("s1", ",\"service_tier\":\"ultrafast\"").repeat(9); std::fs::write(&f, &longer).unwrap(); assert_eq!(tier(&d).as_deref(), Some("ultrafast"), "another file in its place, longer");
        // the running totals, and a line that only quotes one
        add("{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"total_token_usage\":{\"input_tokens\":300,\"cached_input_tokens\":120,\"output_tokens\":15}}}}\n{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":null}}\n");
        assert_eq!(saved(&d, "s1").unwrap().totals, "300/120/0/15/0");
        // Codex compresses an old one and takes the plain file away
        std::fs::write(day.join("rollout-2027-01-01T00-00-00-s1.jsonl.zst"), ruzstd::encoding::compress_to_vec(applied("s1", ",\"service_tier\":\"priority\"").as_bytes(), ruzstd::encoding::CompressionLevel::Fastest)).unwrap();
        assert_eq!(tier(&d).as_deref(), Some("ultrafast"), "the plain one is ahead"); std::fs::remove_file(&f).unwrap(); assert_eq!(tier(&d).as_deref(), Some("priority"), "compressed");
        // one that went back in its history goes on in a newer file, here under an earlier day; another conversation's whose id only ends alike is not it
        std::fs::write(day.join("rollout-2027-01-02T00-00-00-s1_r2.jsonl"), applied("s1", "")).unwrap(); std::fs::write(day.join("rollout-2027-01-03T00-00-00-xs1.jsonl"), "").unwrap();
        assert_eq!(tier(&d).as_deref(), Some("default"), "went back");
        std::fs::write(day.join("rollout-2027-01-04T00-00-00-s1_r3.jsonl.zst"), "not zstd").unwrap(); assert!(plan("s1", &dial("default"), &d).fork, "one that cannot be read may be at any speed");
        made("s1", "default"); assert!(plan("s1", &dial("default"), &d).fork, "also one forked for this speed");
    }
    #[test] fn a_fork_only_where_the_saved_tier_is_another() {
        let (d, day) = home("ct-plan");
        for (s, t) in [("n", ""), ("d", ",\"service_tier\":\"default\""), ("f", ",\"service_tier\":\"priority\""), ("u", ",\"service_tier\":\"ultrafast\"")] { std::fs::write(day.join(format!("rollout-x-{s}.jsonl")), applied(s, t)).unwrap() }
        for (s, mode, fork) in [("n", "default", false), ("n", "fast", true), ("n", "ultrafast", true), ("d", "default", false), ("f", "fast", false), ("f", "default", true), ("f", "ultrafast", true),
            ("u", "ultrafast", false), ("u", "default", true), ("u", "fast", true), ("", "fast", false), ("gone", "fast", false)] {
            let p = plan(s, &dial(mode), &d); assert_eq!((p.fork, &p.args), (fork, &dial(mode)), "{s:?} at {mode}");
        }
        // a model without a dial, in a conversation that ran at Fast on another model
        assert_eq!(plan("f", &[], &d), Plan { args: dial("default"), tier: "default".into(), fork: true, ..Default::default() }); assert_eq!(plan("n", &[], &d), Plan { tier: "default".into(), ..Default::default() });
        // the fork came out at another tier all the same: it is not forked again for this one
        made("f", "ultrafast"); assert!(!plan("f", &dial("ultrafast"), &d).fork); assert!(plan("f", &dial("default"), &d).fork);
        // a fork that took its tier, and was put at Fast in Codex's own window since
        std::fs::write(day.join("rollout-x-w.jsonl"), applied("w", ",\"service_tier\":\"default\"") + &applied("w", ",\"service_tier\":\"priority\"")).unwrap();
        made("w", "default"); assert!(plan("w", &dial("default"), &d).fork);
        // ... and went back in its history after: its new file starts at Fast
        std::fs::write(day.join("rollout-y-w_r2.jsonl"), applied("w", ",\"service_tier\":\"priority\"")).unwrap(); assert!(plan("w", &dial("default"), &d).fork);
        // no dial: a conversation at Normal by a project's config is not put at the Fast of the person's own
        std::fs::write(d.join("config.toml"), "service_tier = \"fast\"\n").unwrap(); assert!(!plan("d", &[], &d).fork && !plan("f", &[], &d).fork && plan("u", &[], &d).fork && plan("u", &[], &d).args == dial("default"));
    }
    #[test] fn normal_is_not_the_configs_fast_and_leaves_a_tier_the_dial_does_not_know() {
        let (d, _day) = home("ct-own"); let own = |t: &str| std::fs::write(d.join("config.toml"), format!("service_tier = \"{t}\"\n")).unwrap();
        own("fast"); assert_eq!(plan("", &dial("default"), &d).args, dial("default")); assert_eq!(plan("", &[], &d), Plan { tier: "default".into(), ..Default::default() }, "no dial: nothing said, the config stands");
        own("42"); assert_eq!(plan("", &dial("default"), &d).args, ["-c", "service_tier=\"42\""], "a string for Codex too");
        own("flex"); assert_eq!(plan("", &dial("default"), &d), Plan { args: dial("flex"), tier: "flex".into(), ..Default::default() }); assert_eq!(plan("", &dial("fast"), &d).args, dial("fast"));
    }
}
