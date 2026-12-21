//! `history.steps {thread, kind, file}`: the design history of the file on show, as 0.14's history bar had it (core/hist.bend's Hist.track and
//! client.bend's Hs.bar). A step is a thread's Act of tone "step" (agents/hist.rs logs one each time the agent's edits change a KiCad file), its
//! record naming the commit, the one before, the git dir, the top and the files changed. The track is the steps that changed the file (a board
//! or a schematic), oldest first; each comes with its words ("Step 3 of 26", "Saved Nov 6 14:08 · After Bash · ...", what it followed in the
//! thread) and the version paths a client watches to show it (old: the step before, new: the step), so a client only draws. The bar's own words
//! (the live title "Live · 21 of 27 changes", the note under it) come along. `git`/`top`/`pcb`/`sch` are the project's, as before.
use crate::{files::git as fgit, hub::Hub, model::{Ent, OwnEntsSnap}, store::Store};
use serde_json::{json, Value};
use std::{borrow::Cow, collections::HashMap, sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use tokio::sync::watch;

/// A thread entry as the history reads it: a message (role user/assistant) or an act (role = its tone, kind = the tool).
#[derive(Clone, Debug, Default)]
pub struct Src { pub id: String, pub msg: bool, pub role: String, pub kind: String, pub text: String, pub at: u64 }

/// A step's record read back (Step.read).
#[derive(Clone, Debug, PartialEq)]
pub struct Step { pub id: String, pub entry: String, pub c: String, pub p: String, pub g: String, pub top: String, pub files: Vec<(String, String)>, pub at: u64, pub base: bool, start: bool, /** the step before is in `g` */ pub po: bool }

/// Normalize an MSYS/Git Bash drive path (`/c/foo` or `/c`) to Windows `C:/foo` when `windows` is true.
pub fn msys_to_win(p: &str) -> String { msys_to_win_on(cfg!(windows), p) }
pub fn msys_to_win_on(windows: bool, p: &str) -> String {
    if !windows { return p.to_string() }
    let b = p.as_bytes();
    if b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/') {
        let drive = (b[1] as char).to_ascii_uppercase();
        let rest = if b.len() == 2 { "/" } else { &p[2..] };
        format!("{drive}:{rest}")
    } else {
        p.to_string()
    }
}

fn norm_win_sep(windows: bool, p: &str) -> String {
    let s = msys_to_win_on(windows, p);
    if !windows { return s }
    let s = s.replace('\\', "/");
    let (prefix, rest) = if let Some(r) = s.strip_prefix("//") { ("//", r) } else { ("", s.as_str()) };
    let mut out = String::with_capacity(s.len());
    out.push_str(prefix);
    let mut prev_slash = !prefix.is_empty();
    for ch in rest.chars() {
        if ch == '/' {
            if !prev_slash { out.push('/'); }
            prev_slash = true;
        } else {
            prev_slash = false;
            out.push(ch);
        }
    }
    out
}

fn join_top(top: &str, rel: &str) -> String { format!("{}/{rel}", top.trim_end_matches(['/', '\\'])) }

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let mut si = s.char_indices();
    for pc in prefix.chars() {
        let (_, sc) = si.next()?;
        if !sc.to_lowercase().eq(pc.to_lowercase()) { return None }
    }
    Some(match si.next() { Some((idx, _)) => &s[idx..], None => "" })
}

/// Compare two file paths, normalizing separators and case on Windows.
pub fn paths_match(a: &str, b: &str) -> bool { paths_match_on(cfg!(windows), a, b) }
pub fn paths_match_on(windows: bool, a: &str, b: &str) -> bool {
    if !windows { return a == b }
    let (na, nb) = (norm_win_sep(true, a), norm_win_sep(true, b));
    let mut ai = na.chars();
    let mut bi = nb.chars();
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x.to_lowercase().eq(y.to_lowercase()) => continue,
            _ => return false,
        }
    }
}

fn de_opt_str<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Cow<'de, str>, D::Error> {
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = Cow<'de, str>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("any json value") }
        fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> { Ok(Cow::Borrowed(v)) }
        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> { Ok(Cow::Owned(v.to_owned())) }
        fn visit_string<E>(self, v: String) -> Result<Self::Value, E> { Ok(Cow::Owned(v)) }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> { Ok(Cow::Borrowed("")) }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> { Ok(Cow::Borrowed("")) }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> { Ok(Cow::Borrowed("")) }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(Cow::Borrowed("")) }
        fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(Cow::Borrowed("")) }
        fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Cow::Borrowed("")) }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(Cow::Borrowed(""))
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
            Ok(Cow::Borrowed(""))
        }
    }
    d.deserialize_any(V)
}

fn de_opt_u64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = u64;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("any json value") }
        fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> { Ok(v) }
        fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> { Ok(if v >= 0 { v as u64 } else { 0 }) }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> { Ok(0) }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(0) }
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> { Ok(0) }
        fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(0) }
        fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(0) }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(0)
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
            Ok(0)
        }
    }
    d.deserialize_any(V)
}

fn de_opt_files<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<(String, String)>, D::Error> {
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = Vec<(String, String)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("any json value") }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(item) = seq.next_element::<OptStr>()? {
                if let Some((st, rel)) = item.0.split_once('\t') {
                    if !st.is_empty() && !rel.is_empty() {
                        out.push((st.to_string(), rel.to_string()));
                    }
                }
            }
            Ok(out)
        }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> { Ok(Vec::new()) }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> { Ok(Vec::new()) }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> { Ok(Vec::new()) }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(Vec::new()) }
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> { Ok(Vec::new()) }
        fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(Vec::new()) }
        fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Vec::new()) }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
            Ok(Vec::new())
        }
    }
    struct OptStr<'a>(Cow<'a, str>);
    impl<'de> serde::Deserialize<'de> for OptStr<'de> {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> { Ok(OptStr(de_opt_str(d)?)) }
    }
    d.deserialize_any(V)
}

/// Deserializes `w` distinguishing absent (`None`), `"start"` (`Some(true)`), and any other present value (`Some(false)`).
fn de_step_w<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = Option<bool>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("any json value") }
        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> { Ok(Some(v == "start")) }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> { Ok(Some(false)) }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> { Ok(Some(false)) }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> { Ok(Some(false)) }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok(Some(false)) }
        fn visit_none<E>(self) -> Result<Self::Value, E> { Ok(Some(false)) }
        fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok(Some(false)) }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(Some(false))
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
            Ok(Some(false))
        }
    }
    d.deserialize_any(V)
}

#[derive(serde::Deserialize)]
struct RawStep<'a> {
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    e: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    c: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    p: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    g: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    t: Cow<'a, str>,
    #[serde(default, deserialize_with = "de_opt_files")]
    f: Vec<(String, String)>,
    #[serde(default, deserialize_with = "de_step_w")]
    w: Option<bool>,
}

fn step_of_str(windows: bool, id: &str, at: u64, text: &str) -> Option<Step> {
    let v: RawStep<'_> = serde_json::from_str(text).ok()?;
    if v.c.is_empty() { return None }
    // Step.base: a thread's first step taken at a turn's start (or an old record that says only that it is first) is the design as it was before, no change
    let base = v.p.is_empty() && v.w != Some(false);
    let po = !v.p.is_empty();
    Some(Step {
        id: id.to_string(),
        entry: v.e.into_owned(),
        c: v.c.into_owned(),
        po,
        p: v.p.into_owned(),
        g: norm_win_sep(windows, &v.g),
        top: norm_win_sep(windows, &v.t),
        files: v.f,
        at,
        base,
        start: v.w == Some(true),
    })
}

fn step_of_on(windows: bool, e: &Src) -> Option<Step> {
    if e.msg || e.role != "step" { return None }
    step_of_str(windows, &e.id, e.at, &e.text)
}

fn ends_with_ascii_ci(s: &str, suffix: &[u8]) -> bool {
    let b = s.as_bytes();
    b.len() >= suffix.len() && b[b.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Hist.ext: 0 a board, 1 a schematic, 2 neither.
fn ext(path: &str) -> u8 { if ends_with_ascii_ci(path, b".kicad_pcb") { 0 } else if ends_with_ascii_ci(path, b".kicad_sch") { 1 } else { 2 } }
fn kind_no(kind: &str) -> u8 { if kind == "schematic" { 1 } else { 0 } }

/// Hist.track.file: the steps that changed the file `want` (its live path), or with no file known every step that changed a file of the kind
/// (a deletion shows nothing).
pub fn track<'a>(steps: &'a [Step], kind: u8, want: &str) -> Vec<&'a Step> { track_on(cfg!(windows), steps, kind, want) }
pub fn track_on<'a>(windows: bool, steps: &'a [Step], kind: u8, want: &str) -> Vec<&'a Step> {
    steps.iter().filter(|s| s.files.iter().any(|(st, rel)| st != "D" && ext(rel) == kind && (want.is_empty() || paths_match_on(windows, &join_top(&s.top, rel), want)))).collect()
}

/// core/hist's version path of `file` (a live path under `top`) in `commit`: "git\t<gitdir>\t<commit>\t<len top>\t<top>/<rel>" ("" when there is none).
pub fn version(git: &str, top: &str, commit: &str, file: &str) -> String { version_on(cfg!(windows), git, top, commit, file) }
pub fn version_on(windows: bool, git: &str, top: &str, commit: &str, file: &str) -> String {
    if commit.is_empty() || git.is_empty() { return String::new() }
    let (git, top_norm, file_norm) = (norm_win_sep(windows, git), norm_win_sep(windows, top), norm_win_sep(windows, file));
    let top = top_norm.trim_end_matches('/');
    let prefix = format!("{top}/");
    let rel = if windows { strip_prefix_ci(&file_norm, &prefix) } else { file_norm.strip_prefix(&prefix) };
    match rel { Some(rel) if !rel.is_empty() => format!("git\t{git}\t{commit}\t{}\t{top}/{rel}", top.chars().count()), _ => String::new() }
}

/// Hist.line: a text's first line, trimmed and kept short.
fn line(s: &str) -> String { let l = s.trim().lines().next().unwrap_or("").trim(); if l.chars().count() > 160 { format!("{}…", l.chars().take(160).collect::<String>()) } else { l.to_string() } }

/// A shell line without its leading `cd <folder> &&`: agents start nearly every command with it, so three steps in a row read
/// "After Bash · cd /home/…/worktrees/…" and the bar is too short to reach what was run.
fn past_cd(l: &str) -> &str {
    let l = l.trim();
    let Some(r) = l.strip_prefix("cd ") else { return l };
    let r = r.trim_start();
    let end = match r.chars().next() { Some(q @ ('"' | '\'')) => r[1..].find(q).map(|i| i + 2), _ => r.find(|c: char| c.is_whitespace() || c == ';' || c == '&') };
    let Some(end) = end else { return l };
    let (gap, rest) = (&r[end..r.len() - r[end..].trim_start().len()], r[end..].trim_start());
    let next = rest.strip_prefix("&&").or_else(|| rest.strip_prefix(';')).or(if gap.contains('\n') { Some(rest) } else { None });
    match next { Some(x) if !x.trim().is_empty() => x.trim_start(), _ => l }
}
fn source_from_parts(msg: bool, role: &str, kind: &str, text: &str) -> String {
    if msg && role == "user" { join("Turn started", &line(text)) }
    else if msg { join("After reply", &line(text)) }
    else { let k = crate::present::thread::shown_name(kind); let t = if text == kind { String::new() } else { line(past_cd(text)) }; join(&format!("After {k}"), &t) }
}
/// Hs.source: what the step followed in the thread.
fn source(es: &HashMap<&str, &Src>, entry: &str) -> String {
    if entry.is_empty() { return "Turn ended".into() }
    match es.get(entry) {
        Some(e) => source_from_parts(e.msg, &e.role, &e.kind, &e.text),
        None => "Source unavailable".into(),
    }
}
fn join(a: &str, b: &str) -> String { if b.is_empty() { a.to_string() } else { format!("{a} · {b}") } }

/// SFile.names: "heater.kicad_pcb (new), power.kicad_sch (removed)"
fn names(fs: &[(String, String)]) -> String {
    fs.iter().map(|(st, rel)| format!("{}{}", rel.rsplit('/').next().unwrap_or(rel), match st.as_str() { "D" => " (removed)", "A" => " (new)", _ => "" })).collect::<Vec<_>>().join(", ")
}

/// Hs.live.words: the live bar's title, its track's changes and the thread's all when those are more.
pub fn live_words(c: usize, all: usize) -> String {
    if c == 0 { "Live".into() } else if c < all { format!("Live · {c} of {all} changes") } else { format!("Live · {c} {}", if c == 1 { "change" } else { "changes" }) }
}

/// What the live title's numbers are (its tooltip): the ticks are every snapshot of the file, the changes leave out the design as it was before a turn.
pub fn live_tip(n: usize, c: usize, total: usize) -> String {
    if n == 0 { return String::new() }
    let snaps = format!("{n} {} of this file", if n == 1 { "snapshot" } else { "snapshots" });
    let changes = if c < total { format!("{c} of the thread's {total} design changes") } else { format!("{c} design {}", if c == 1 { "change" } else { "changes" }) };
    let before = n - c;
    if before == 0 { format!("{snaps}: {changes}") } else { format!("{snaps}: {changes}, and the design as it was before {before} {}", if before == 1 { "turn" } else { "turns" }) }
}
/// The bar for `file` (kind 0 a board, 1 a schematic) from the thread's entries, oldest first. `when` names a time as the person reads it.
pub fn bar(es: &[Src], kind: u8, file: &str, when: &dyn Fn(u64) -> String) -> Value { bar_on(cfg!(windows), es, kind, file, when) }
pub fn bar_on(windows: bool, es: &[Src], kind: u8, file: &str, when: &dyn Fn(u64) -> String) -> Value {
    bar_of_on(windows, es.iter().filter_map(|e| step_of_on(windows, e)).collect(), es, kind, file, when)
}
fn build_bar(
    windows: bool,
    all: &[Step],
    kind: u8,
    file: &str,
    when: &dyn Fn(u64) -> String,
    source_for: &dyn Fn(&Step) -> String,
    row_for: &dyn Fn(&Step) -> String,
) -> Value {
    let tr = track_on(windows, all, kind, file);
    let n = tr.len();
    let rows: Vec<Value> = tr.iter().enumerate().map(|(i, s)| {
        // the file as this step left it: the one on show when the step changed it (preserving Git tree casing), else the first of the kind it changed (Step.file)
        let f = if !file.is_empty() {
            s.files.iter().find(|(st, rel)| st != "D" && ext(rel) == kind && paths_match_on(windows, &join_top(&s.top, rel), file))
                .map(|(_, rel)| join_top(&s.top, rel)).unwrap_or_else(|| file.to_string())
        } else {
            s.files.iter().find(|(st, rel)| st != "D" && ext(rel) == kind).map(|(_, rel)| join_top(&s.top, rel)).unwrap_or_default()
        };
        let at = if s.at == 0 { "Time unavailable".to_string() } else { when(s.at) };
        let title = if s.p.is_empty() { format!("Step {} of {n} · before the agent's edits", i + 1) } else { format!("Step {} of {n}", i + 1) };
        json!({"c": s.c, "p": s.p, "t": s.at, "id": s.id, "entry": s.entry, "base": s.base,
            "old": if s.po { version_on(windows, &s.g, &s.top, &s.p, &f) } else { String::new() }, "new": version_on(windows, &s.g, &s.top, &s.c, &f),
            "label": format!("Step {}", i + 1), "tip": format!("Step {} · {at}", i + 1), "title": title,
            "detail": format!("Saved {at} · {}", source_for(s)), "files": names(&s.files), "row": row_for(s)})
    }).collect();
    let (c, total) = (tr.iter().filter(|s| !s.base).count(), all.iter().filter(|s| !s.base).count());
    json!({"steps": rows, "live": live_words(c, total), "liveTip": live_tip(n, c, total),
        "note": if n == 0 { "The live file. Compare it with any commit, branch or tag." } else { "The live file. Each tick is a saved snapshot; pick one or play the history." }})
}

/// The same from steps already read (and placed: `locate`).
pub fn bar_of(all: Vec<Step>, es: &[Src], kind: u8, file: &str, when: &dyn Fn(u64) -> String) -> Value { bar_of_on(cfg!(windows), all, es, kind, file, when) }
pub fn bar_of_on(windows: bool, all: Vec<Step>, es: &[Src], kind: u8, file: &str, when: &dyn Fn(u64) -> String) -> Value {
    let by: HashMap<&str, &Src> = es.iter().map(|e| (e.id.as_str(), e)).collect();
    // the thread's row a step points at: a message is its own row; a tool call or a step sits in a run the thread folds, "fold:<its first>"
    let mut fold: HashMap<&str, String> = HashMap::new(); let mut first: Option<&str> = None;
    for e in es {
        let base = step_of_on(windows, e).is_some_and(|s| s.base);
        if !e.msg && (e.role == "tool" || e.role == "step" || (e.role == "info" && e.kind == "steer")) && !base { let f = *first.get_or_insert(e.id.as_str()); fold.insert(e.id.as_str(), format!("fold:{f}")); }
        else if !base { first = None }
    }
    let row = |s: &Step| -> String { match by.get(s.entry.as_str()) { Some(e) if e.msg => e.id.clone(), _ => fold.get(s.entry.as_str()).or_else(|| fold.get(s.id.as_str())).cloned().unwrap_or_default() } };
    build_bar(windows, &all, kind, file, when, &|s| source(&by, &s.entry), &row)
}

/// Where each step's commit is. A step names the history.git it was taken in; when a hub did not know that folder (its trust registry
/// had no line for it, or named it on another device number) the capture moved it aside as `history.git.untrusted-<time>` and began a
/// new one, so older steps are found there. `have(dir, commits)` answers which of the commits a git dir has. A step found nowhere is
/// dropped (there is nothing to show); a step whose step before is not beside it shows as the file it left, with no edits marked.
pub fn place(steps: Vec<Step>, have: &mut dyn FnMut(&str, &[String]) -> std::collections::HashSet<String>, siblings: &dyn Fn(&str) -> Vec<String>) -> Vec<Step> {
    use std::collections::{BTreeMap, HashSet};
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for s in &steps { let v = by.entry(s.g.clone()).or_default(); v.push(s.c.clone()); if !s.p.is_empty() { v.push(s.p.clone()) } }
    let mut at: HashMap<(String, String), String> = HashMap::new(); // (recorded dir, commit) -> the dir that has it
    for (g, mut want) in by { want.sort(); want.dedup();
        let mut dirs = vec![g.clone()]; dirs.extend(siblings(&g));
        for d in dirs { if want.is_empty() { break }
            let got: HashSet<String> = have(&d, &want);
            want.retain(|c| { let hit = got.contains(c); if hit { at.insert((g.clone(), c.clone()), d.clone()); } !hit });
        }
    }
    steps.into_iter().filter_map(|mut s| {
        let d = at.get(&(s.g.clone(), s.c.clone()))?.clone();
        s.po = !s.p.is_empty() && at.get(&(s.g.clone(), s.p.clone())) == Some(&d);
        s.g = d; Some(s)
    }).collect()
}
/// The folders a capture moved `g` aside to (`<g>.untrusted-<time>`), newest first.
fn moved_aside(g: &str) -> Vec<String> {
    let p = std::path::Path::new(g); let (Some(dir), Some(name)) = (p.parent(), p.file_name().and_then(|n| n.to_str())) else { return vec![] };
    let pre = format!("{name}.untrusted-");
    let mut v: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| { let n = e.file_name().to_string_lossy().into_owned();
        (n.strip_prefix(&pre).is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())) && e.path().is_dir()).then(|| norm_win_sep(cfg!(windows), &e.path().to_string_lossy())) }).collect();
    v.sort(); v.reverse(); v
}
/// One git read of a history (#1110): past this it is killed and its folder counts as having none of the commits.
const GIT_LIMIT: Duration = Duration::from_secs(10);
/// All of one `history.steps`' git: past this it answers with the steps found so far (a folder not yet read shows none).
const STEPS_LIMIT: Duration = Duration::from_secs(30);
/// Which of `commits` the git dir `g` has (a read: rev-list of the commits themselves, missing ones ignored), None when it was not read by
/// `until` (or within GIT_LIMIT). Killed with its future: a request given up or replaced leaves no git running.
async fn have(g: &str, commits: &[String], until: Instant) -> Option<std::collections::HashSet<String>> {
    // #2310: the commits a folder was found to have, kept (a step's commit stays: its steps ref holds it); a panel opened again, or
    // asking again after a new step, starts no git when every commit asked for is known there
    // kept for the folder as it is: one moved aside and made again (step.sh's untrusted history.git) is another folder
    type Seen = (Instant, Option<std::time::SystemTime>, std::collections::HashSet<String>);
    static FOUND: Mutex<Option<HashMap<String, Seen>>> = Mutex::new(None);
    const KEPT: Duration = Duration::from_secs(600);
    let made = std::fs::metadata(norm_win_sep(cfg!(windows), g)).and_then(|m| m.created()).ok();
    if made.is_some() {
        let f = FOUND.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, born, h)) = f.as_ref().and_then(|m| m.get(g)) { if at.elapsed() < KEPT && *born == made && commits.iter().all(|c| h.contains(c)) { return Some(commits.iter().cloned().collect()) } }
    }
    let got = have_git(g, commits, until).await?;
    if made.is_none() { return Some(got) }
    let mut f = FOUND.lock().unwrap_or_else(|e| e.into_inner()); let m = f.get_or_insert_with(Default::default);
    if m.len() > 64 { m.clear() }
    let e = m.entry(g.to_string()).or_insert_with(|| (Instant::now(), made, Default::default()));
    if e.0.elapsed() >= KEPT || e.1 != made { *e = (Instant::now(), made, Default::default()) }
    e.2.extend(got.iter().cloned());
    Some(got)
}
async fn have_git(g: &str, commits: &[String], until: Instant) -> Option<std::collections::HashSet<String>> {
    let left = until.saturating_duration_since(Instant::now()).min(GIT_LIMIT);
    if left.is_zero() { return None }
    let g = norm_win_sep(cfg!(windows), g);
    let mut args: Vec<&str> = vec!["--git-dir", &g, "rev-list", "--no-walk", "--ignore-missing"]; args.extend(commits.iter().map(String::as_str));
    let r = fgit::read_within(left, "git", &args, "/", &[]).await;
    if r.code == 124 { return None }
    if r.code != 0 { return Some(Default::default()) }
    Some(r.out.lines().map(|l| l.trim().to_string()).filter(|l| l.len() >= 7).collect())
}

/// `have` for files/git_bench.rs (#2310), with history.steps' own time limit.
#[cfg(test)] pub(crate) async fn have_for_bench(g: &str, commits: &[String]) -> Option<std::collections::HashSet<String>> { have(g, commits, Instant::now() + STEPS_LIMIT).await }

/// The run now going for each request key, and where its answer comes.
struct Run { n: u64, stop: tokio::task::AbortHandle, answer: watch::Receiver<Option<Value>> }
fn runs() -> &'static Mutex<HashMap<String, Run>> { static R: OnceLock<Mutex<HashMap<String, Run>>> = OnceLock::new(); R.get_or_init(Default::default) }
/// `work` for `key`, replacing a run still going for the same key (#1110: a viewer asking again and again piled up git processes): the older
/// run is stopped (its future dropped, so its git is killed) and its caller gets the newer run's answer. None only when no run answered.
pub async fn latest<F>(key: String, work: F) -> Option<Value> where F: std::future::Future<Output = Value> + Send + 'static {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = watch::channel(None);
    let task = tokio::spawn(async move { let v = work.await; let _ = tx.send(Some(v)); });
    if let Some(old) = runs().lock().unwrap().insert(key.clone(), Run { n, stop: task.abort_handle(), answer: rx.clone() }) { old.stop.abort() }
    let mut mine = n;
    let out = loop {
        if let Ok(v) = rx.wait_for(Option::is_some).await { break v.clone() }
        // stopped by a newer request for the same key: wait for its answer instead (never past what it is bounded by)
        let next = { let g = runs().lock().unwrap(); g.get(&key).filter(|r| r.n != mine).map(|r| (r.n, r.answer.clone())) };
        match next { Some((n2, r2)) => { mine = n2; rx = r2 } None => break None }
    };
    { let mut g = runs().lock().unwrap(); if g.get(&key).is_some_and(|r| r.n == n) { g.remove(&key); } }
    out
}

/// Bounded chunk size for `store.get_many`: keeps peak RAM modest while still decoding each zstd frame at most once.
const ENTRY_CHUNK: usize = 4096;
/// Max cached threads in the incremental scan cache.
const CACHE_CAP: usize = 64;

#[derive(serde::Deserialize)]
struct RawEntry<'a> {
    #[serde(rename = "$", default, borrow, deserialize_with = "de_opt_str")]
    tag: Cow<'a, str>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    at: u64,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    msg: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    role: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    text: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    act: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    tone: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    kind: Cow<'a, str>,
    #[serde(default, borrow, deserialize_with = "de_opt_str")]
    summary: Cow<'a, str>,
}

struct ParsedItem {
    id: Box<str>,
    msg: bool,
    in_fold: bool,
    is_base: bool,
    source: Box<str>,
    step: Option<Step>,
}

fn parse_line(windows: bool, line: &str) -> Option<ParsedItem> {
    let e: RawEntry<'_> = serde_json::from_str(line).ok()?;
    match e.tag.as_ref() {
        "MessagePosted" => {
            let source = source_from_parts(true, &e.role, "", &e.text).into_boxed_str();
            Some(ParsedItem {
                id: e.msg.into_owned().into_boxed_str(),
                msg: true,
                in_fold: false,
                is_base: false,
                source,
                step: None,
            })
        }
        "ActivityLogged" => {
            let step = if e.tone == "step" { step_of_str(windows, &e.act, e.at, &e.summary) } else { None };
            let is_base = step.as_ref().is_some_and(|s| s.base);
            let in_fold = (e.tone == "tool" || e.tone == "step" || (e.tone == "info" && e.kind == "steer")) && !is_base;
            let source = source_from_parts(false, &e.tone, &e.kind, &e.summary).into_boxed_str();
            Some(ParsedItem {
                id: e.act.into_owned().into_boxed_str(),
                msg: false,
                in_fold,
                is_base,
                source,
                step,
            })
        }
        _ => None,
    }
}

struct EntryMeta {
    msg: bool,
    source: Box<str>,
    fold: Option<Arc<str>>,
}

struct CachedScan {
    cached_len: usize,
    last_seq: u32,
    steps: Vec<Step>,
    fold_first: Option<Arc<str>>,
    meta: HashMap<Box<str>, EntryMeta>,
    last_used: u64,
}

impl CachedScan {
    fn new(last_used: u64) -> Self {
        Self { cached_len: 0, last_seq: 0, steps: Vec::new(), fold_first: None, meta: HashMap::new(), last_used }
    }
    fn apply(&mut self, items: Vec<ParsedItem>, new_len: usize, new_last_seq: u32) {
        for item in items {
            let fold_val = if item.in_fold {
                let f = self.fold_first.get_or_insert_with(|| Arc::from(format!("fold:{}", item.id)));
                Some(Arc::clone(f))
            } else {
                if !item.is_base {
                    self.fold_first = None;
                }
                None
            };
            if let Some(step) = item.step {
                self.steps.push(step);
            }
            self.meta
                .entry(item.id)
                .and_modify(|m| {
                    m.msg = item.msg;
                    m.source = item.source.clone();
                    if let Some(ref fv) = fold_val {
                        m.fold = Some(Arc::clone(fv));
                    }
                })
                .or_insert(EntryMeta { msg: item.msg, source: item.source, fold: fold_val });
        }
        self.cached_len = new_len;
        self.last_seq = new_last_seq;
    }
    fn resolve(&self) -> ResolvedSteps {
        let mut sources = HashMap::with_capacity(self.steps.len());
        let mut rows = HashMap::with_capacity(self.steps.len());
        for s in &self.steps {
            if !s.entry.is_empty() && !sources.contains_key(&s.entry) {
                let src = match self.meta.get(s.entry.as_str()) {
                    Some(m) => m.source.to_string(),
                    None => "Source unavailable".to_string(),
                };
                sources.insert(s.entry.clone(), src);
            }
            let rkey = (s.entry.clone(), s.id.clone());
            if !rows.contains_key(&rkey) {
                let row = match self.meta.get(s.entry.as_str()) {
                    Some(m) if m.msg => s.entry.clone(),
                    _ => self.meta.get(s.entry.as_str()).and_then(|m| m.fold.as_deref())
                        .or_else(|| self.meta.get(s.id.as_str()).and_then(|m| m.fold.as_deref()))
                        .unwrap_or("")
                        .to_string(),
                };
                rows.insert(rkey, row);
            }
        }
        ResolvedSteps { steps: self.steps.clone(), sources, rows }
    }
}

struct ResolvedSteps {
    steps: Vec<Step>,
    sources: HashMap<String, String>,
    rows: HashMap<(String, String), String>,
}

impl ResolvedSteps {
    fn source_for(&self, s: &Step) -> String {
        if s.entry.is_empty() { return "Turn ended".into() }
        self.sources.get(&s.entry).cloned().unwrap_or_else(|| "Source unavailable".into())
    }
    fn row_for(&self, s: &Step) -> String {
        self.rows.get(&(s.entry.clone(), s.id.clone())).cloned().unwrap_or_default()
    }
}

#[derive(Default)]
struct ScanCache {
    clock: u64,
    entries: HashMap<(u64, String), CachedScan>,
}

impl ScanCache {
    fn tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }
    fn evict_if_needed(&mut self) {
        while self.entries.len() > CACHE_CAP {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, v)| v.last_used).map(|(k, _)| k.clone()) else { break };
            self.entries.remove(&oldest);
        }
    }
}

fn scan_cache() -> &'static Mutex<ScanCache> {
    static C: OnceLock<Mutex<ScanCache>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn read_and_parse_ents(store: &Store, ents: &[Ent], windows: bool) -> Vec<ParsedItem> {
    let mut items = Vec::new();
    let mut seqs: Vec<usize> = Vec::with_capacity(ents.len().min(ENTRY_CHUNK));
    for chunk in ents.chunks(ENTRY_CHUNK) {
        seqs.clear();
        for e in chunk {
            if let Some(i) = (e.seq as usize).checked_sub(1) {
                seqs.push(i);
            }
        }
        if seqs.is_empty() { continue }
        match store.get_many(&seqs) {
            Ok(lines) => {
                for l in &lines {
                    if let Some(item) = parse_line(windows, l) {
                        items.push(item);
                    }
                }
            }
            Err(_) => {
                for &i in &seqs {
                    if let Ok(l) = store.get(i) {
                        if let Some(item) = parse_line(windows, &l) {
                            items.push(item);
                        }
                    }
                }
            }
        }
    }
    items
}

/// Load a thread's parsed steps and step metadata using batched `store.get_many` and an incremental per-`(store, thread)` cache.
fn load_thread_steps(store: &Store, thread: &str, snap: OwnEntsSnap, windows: bool) -> ResolvedSteps {
    let key = (store.instance_id(), thread.to_string());
    let (total_len, total_last) = snap.tip();

    // Fast path: check cache under a brief lock; if already up-to-date, return immediately with zero disk I/O.
    let base = {
        let mut cache = scan_cache().lock().unwrap_or_else(|e| e.into_inner());
        let now = cache.tick();
        if let Some(entry) = cache.entries.get_mut(&key) {
            if entry.cached_len == total_len && (total_len == 0 || entry.last_seq == total_last) {
                entry.last_used = now;
                return entry.resolve();
            }
            Some((entry.cached_len, entry.last_seq))
        } else {
            None
        }
    };

    // Perform DiskModel reads, batched store.get_many, and JSON parsing completely outside the cache lock.
    let (incremental_from, items) = match base {
        Some((base_len, base_last)) => {
            if let Some(delta) = snap.ram_delta(base_len, base_last) {
                (Some((base_len, base_last)), read_and_parse_ents(store, delta, windows))
            } else {
                let ents = snap.clone().read();
                if base_len > 0 && ents.len() >= base_len && ents[base_len - 1].seq == base_last {
                    (Some((base_len, base_last)), read_and_parse_ents(store, &ents[base_len..], windows))
                } else {
                    (None, read_and_parse_ents(store, &ents, windows))
                }
            }
        }
        None => {
            let ents = snap.clone().read();
            (None, read_and_parse_ents(store, &ents, windows))
        }
    };

    // Merge into the cache under a brief lock.
    let mut cache = scan_cache().lock().unwrap_or_else(|e| e.into_inner());
    let now = cache.tick();
    match incremental_from {
        Some((base_len, base_last)) => {
            if let Some(entry) = cache.entries.get_mut(&key) {
                if entry.cached_len == base_len && entry.last_seq == base_last {
                    entry.apply(items, total_len, total_last);
                    entry.last_used = now;
                    return entry.resolve();
                }
                if entry.cached_len >= total_len && (total_len == 0 || entry.last_seq >= total_last) {
                    entry.last_used = now;
                    return entry.resolve();
                }
            }
            // Rare race: cache entry was evicted or mutated concurrently while we scanned only the delta; fall back to full scan.
            drop(cache);
            let ents = snap.read();
            let full_items = read_and_parse_ents(store, &ents, windows);
            let mut cache = scan_cache().lock().unwrap_or_else(|e| e.into_inner());
            let now = cache.tick();
            let mut scan = CachedScan::new(now);
            scan.apply(full_items, total_len, total_last);
            let resolved = scan.resolve();
            cache.entries.insert(key, scan);
            cache.evict_if_needed();
            resolved
        }
        None => {
            let mut scan = CachedScan::new(now);
            scan.apply(items, total_len, total_last);
            let resolved = scan.resolve();
            cache.entries.insert(key, scan);
            cache.evict_if_needed();
            resolved
        }
    }
}

/// The newest saved change that uniquely identifies one board offered by this project's picker.
/// Matches either the board's `.kicad_pcb` or its companion `.kicad_sch` (same stem), ignoring
/// deletions, baseline snapshots (`base`), and turn-start snapshots (`start`).
fn active_board_of_on(windows: bool, steps: &[Step], root: &str, boards: &[String]) -> String {
    steps.iter().rev().filter(|s| !s.base && !s.start && !s.top.is_empty()).find_map(|s| {
        let mut matches = boards.iter().filter(|board| {
            let pcb_path = join_top(root, board);
            let sch_path = board.strip_suffix(".kicad_pcb").map(|stem| join_top(root, &format!("{stem}.kicad_sch")));
            s.files.iter().any(|(status, rel)| {
                if status == "D" { return false }
                let full = join_top(&s.top, rel);
                match ext(rel) {
                    0 => paths_match_on(windows, &full, &pcb_path),
                    1 => sch_path.as_deref().is_some_and(|sp| paths_match_on(windows, &full, sp)),
                    _ => false,
                }
            })
        });
        let board = matches.next()?;
        matches.next().is_none().then(|| board.clone())
    }).unwrap_or_default()
}

fn active_board_of(steps: &[Step], root: &str, boards: &[String]) -> String {
    active_board_of_on(cfg!(windows), steps, root, boards)
}

pub(crate) async fn active_board(hub: &Hub, thread: &str, root: &str, boards: &[String]) -> String {
    if boards.len() < 2 || root.is_empty() { return String::new() }
    let snap = hub.model().await.own_ents_snap(thread);
    let (store, thread, root, boards) = (hub.store.clone(), thread.to_owned(), root.to_owned(), boards.to_vec());
    tokio::task::spawn_blocking(move || {
        let resolved = load_thread_steps(&store, &thread, snap, cfg!(windows));
        active_board_of(&resolved.steps, &root, &boards)
    }).await.unwrap_or_default()
}

/// `history.steps`: one run per thread and file at a time (a repeat replaces the one still going), its git bounded in time.
pub async fn steps(hub: &Arc<Hub>, thread: &str, kind: &str, file: &str) -> Value {
    let (h, t, k, f) = (hub.clone(), thread.to_string(), kind.to_string(), file.to_string());
    latest(format!("{thread}\n{kind}\n{file}"), async move { steps_now(&h, &t, &k, &f, Instant::now() + STEPS_LIMIT).await }).await
        .unwrap_or_else(|| json!({"thread": thread, "steps": [], "live": "Live", "note": ""}))
}
async fn steps_now(hub: &Arc<Hub>, thread: &str, kind: &str, file: &str, until: Instant) -> Value {
    let Some(cwd) = crate::files::root_of(hub, thread).await else { return json!({"thread": thread, "steps": [], "live": "Live", "note": ""}) };
    // Worktree threads keep design files in the main checkout (canonical::design_root); read repo dirs and project board/sch there.
    let cwd = super::canonical::design_root(&cwd.to_string_lossy());
    let out = tokio::time::timeout(GIT_LIMIT, fgit::repo_dirs(&cwd)).await.unwrap_or_default(); let mut ls = out.split('\n');
    let (gd, top) = (norm_win_sep(cfg!(windows), ls.next().unwrap_or("").trim()), norm_win_sep(cfg!(windows), ls.next().unwrap_or("").trim()));
    let k = kind_no(kind);
    let snap = { hub.model().await.own_ents_snap(thread) };
    let (store, thread_owned, cwd_owned) = (hub.store.clone(), thread.to_string(), cwd.clone());
    let Ok((f, resolved, aside)) = tokio::task::spawn_blocking(move || {
        let f = super::project::read(&cwd_owned);
        let resolved = load_thread_steps(&store, &thread_owned, snap, cfg!(windows));
        let mut aside: HashMap<String, Vec<String>> = HashMap::new();
        for s in &resolved.steps {
            if !aside.contains_key(&s.g) {
                aside.insert(s.g.clone(), moved_aside(&s.g));
            }
        }
        (f, resolved, aside)
    }).await else {
        return json!({"thread": thread, "steps": [], "live": "Live", "note": ""});
    };
    let file = if !file.is_empty() && !file.contains('\t') && !file.contains('\n') { file.to_string() } else if k == 1 { f.sch.clone() } else { f.pcb.clone() };
    let zone = hub.setting("tz.machine").await.unwrap_or_default(); let now = crate::agents::now_s();
    // where each step's commit is now (git, off the async workers' hot path: one rev-list a folder)
    let mut dirs: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for s in &resolved.steps {
        let sibs = aside.get(&s.g).map(Vec::as_slice).unwrap_or(&[]);
        for d in std::iter::once(s.g.as_str()).chain(sibs.iter().map(String::as_str)) {
            let v = dirs.entry(d.to_string()).or_default();
            v.push(s.c.clone());
            if !s.p.is_empty() { v.push(s.p.clone()) }
        }
    }
    let mut known: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
    for (d, mut cs) in dirs { cs.sort(); cs.dedup(); if let Some(h) = have(&d, &cs, until).await { known.insert(d, h); } }
    let steps = place(resolved.steps.clone(), &mut |d, want| known.get(d).map(|h| want.iter().filter(|c| h.contains(*c)).cloned().collect()).unwrap_or_default(), &|g| aside.get(g).cloned().unwrap_or_default());
    let mut v = build_bar(cfg!(windows), &steps, k, &file, &|t| crate::agents::rules::when(&zone, t, now), &|s| resolved.source_for(s), &|s| resolved.row_for(s));
    for (key, val) in [("thread", thread.to_string()), ("git", gd), ("top", top), ("pcb", f.pcb), ("sch", f.sch), ("kind", if k == 1 { "schematic".into() } else { "board".into() }), ("file", file)] { v[key] = json!(val); }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    fn msg(id: &str, role: &str, text: &str, at: u64) -> Src { Src { id: id.into(), msg: true, role: role.into(), kind: String::new(), text: text.into(), at } }
    fn act(id: &str, tone: &str, kind: &str, text: &str, at: u64) -> Src { Src { id: id.into(), msg: false, role: tone.into(), kind: kind.into(), text: text.into(), at } }
    fn step(c: &str, p: &str, e: &str, w: &str, files: &[&str], at: u64) -> Src {
        act(&format!("step:{c}"), "step", "kicad", &json!({"e": e, "c": c, "p": p, "g": "/p/.git", "t": "/p", "f": files, "w": w}).to_string(), at)
    }
    fn log() -> Vec<Src> { vec![
        msg("m1", "user", "add an LDO\nand route it", 100),
        step("c0", "", "m1", "start", &["A\tb.kicad_pcb", "A\ts.kicad_sch"], 101),
        act("tu1", "tool", "Edit", "b.kicad_pcb: widen +5V", 110),
        step("c1", "c0", "tu1", "", &["M\tb.kicad_pcb"], 111),
        act("tu2", "tool", "mcp__backplane__kicad_sch_edit", "mcp__backplane__kicad_sch_edit", 120),
        step("c2", "c1", "tu2", "", &["M\ts.kicad_sch"], 121),
        msg("a1", "assistant", "Done: the LDO is in.", 130),
        step("c3", "c2", "", "", &["M\tb.kicad_pcb", "D\tother.kicad_pcb"], 131),
    ] }
    /// e2e n1110: Compare listed "Step 4 … After Bash · cd /home/kostas/.cache/bp-tmp/n1110-2…" three times: the steps could not be told apart.
    #[test] fn a_shell_step_is_named_by_what_ran_not_by_the_folder_it_ran_in() {
        assert_eq!(past_cd("cd /w/lamp/.backplane/worktrees/backplane-a1f790d1 && python3 tie_holes.py"), "python3 tie_holes.py");
        assert_eq!(past_cd("cd '/w/my lamp' && kicad-cli pcb drc b.kicad_pcb"), "kicad-cli pcb drc b.kicad_pcb");
        assert_eq!(past_cd("cd \"/w/my lamp\"; ls"), "ls");
        assert_eq!(past_cd("cd /w/lamp/.backplane/worktrees/backplane-a1f790d1; python3 -I - <<'E'\nimport re"), "python3 -I - <<'E'\nimport re", "the form the agents of n1110 used");
        assert_eq!(past_cd("cd /w/lamp&&ls"), "ls"); assert_eq!(past_cd("cd /w/lamp\nkicad-cli pcb drc b.kicad_pcb"), "kicad-cli pcb drc b.kicad_pcb");
        for kept in ["cd /w/lamp", "cd /w/lamp &&", "cd /w/lamp;", "cd /w/lamp ls", "cd /w/lamp & ls", "cdparanoia -B", "ls && cd /w", "cd 'unclosed && ls", ""] { assert_eq!(past_cd(kept), kept, "{kept:?} stays as it is") }
        let mut l = log(); l[2] = act("tu1", "tool", "Bash", "cd /p && python3 widen.py\nsecond line", 110);
        let v = bar_on(false, &l, 0, "/p/b.kicad_pcb", &|t| format!("T{t}"));
        assert_eq!(v["steps"][1]["detail"], "Saved T111 · After Bash · python3 widen.py");
    }
    #[test] fn the_bar_names_each_step_of_the_file_by_what_it_followed() {
        let v = bar_on(false, &log(), 0, "/p/b.kicad_pcb", &|t| format!("T{t}"));
        let s = v["steps"].as_array().unwrap();
        assert_eq!(s.iter().map(|x| x["c"].as_str().unwrap()).collect::<Vec<_>>(), ["c0", "c1", "c3"], "only the board's steps");
        assert_eq!(s[0]["title"], "Step 1 of 3 · before the agent's edits"); assert_eq!(s[1]["title"], "Step 2 of 3"); assert_eq!(s[1]["label"], "Step 2"); assert_eq!(s[1]["tip"], "Step 2 · T111");
        assert_eq!(s[0]["detail"], "Saved T101 · Turn started · add an LDO");
        assert_eq!(s[1]["detail"], "Saved T111 · After Edit · b.kicad_pcb: widen +5V");
        assert_eq!(s[2]["detail"], "Saved T131 · Turn ended"); assert_eq!(s[2]["files"], "b.kicad_pcb, other.kicad_pcb (removed)");
        assert_eq!(s[1]["old"], "git\t/p/.git\tc0\t2\t/p/b.kicad_pcb"); assert_eq!(s[1]["new"], "git\t/p/.git\tc1\t2\t/p/b.kicad_pcb");
        assert_eq!(s[0]["old"], "", "the first step has no version before it");
        assert_eq!(s[1]["entry"], "tu1"); assert_eq!(s[0]["base"], true);
        assert_eq!((s[0]["row"].as_str(), s[1]["row"].as_str(), s[2]["row"].as_str()), (Some("m1"), Some("fold:tu1"), Some("fold:step:c3")), "a message is its row; a tool call or a turn's end is in its folded run");
        assert_eq!(v["live"], "Live · 2 of 3 changes", "the design as it was before is no change; the schematic's change counts for the thread");
        assert_eq!(v["liveTip"], "3 snapshots of this file: 2 of the thread's 3 design changes, and the design as it was before 1 turn");
        assert_eq!(live_tip(26, 21, 27), "26 snapshots of this file: 21 of the thread's 27 design changes, and the design as it was before 5 turns"); assert_eq!(live_tip(2, 2, 2), "2 snapshots of this file: 2 design changes"); assert_eq!(live_tip(0, 0, 4), "");
        let sch = bar_on(false, &log(), 1, "", &|t| format!("T{t}"));
        let s = sch["steps"].as_array().unwrap();
        assert_eq!(s.len(), 2); assert_eq!(s[1]["detail"], "Saved T121 · After kicad_sch_edit", "a tool call whose summary is its name says only the name");
        assert_eq!(s[1]["new"], "git\t/p/.git\tc2\t2\t/p/s.kicad_sch", "with no file known, the file of the kind the step changed");
        let none = bar_on(false, &log(), 0, "/p/elsewhere.kicad_pcb", &|t| format!("{t}"));
        assert!(none["steps"].as_array().unwrap().is_empty()); assert_eq!(none["live"], "Live"); assert_eq!(none["note"], "The live file. Compare it with any commit, branch or tag.");
    }
    #[test] fn a_steer_before_a_step_shares_its_fold_row() {
        let mut l = log();
        l.insert(2, act("s1", "info", "steer", "Steered: widen +5V", 105));
        let v = bar_on(false, &l, 0, "/p/b.kicad_pcb", &|t| format!("T{t}"));
        let s = v["steps"].as_array().unwrap();
        assert_eq!(s[1]["row"].as_str(), Some("fold:s1"), "step after a steer points to the steer-headed fold");
    }
    #[test] fn a_step_is_shown_from_where_its_commit_is_now() {
        let mk = |c: &str, p: &str| Step { id: format!("step:{c}"), entry: String::new(), c: c.into(), p: p.into(), g: "/p/.backplane/history.git".into(), top: "/p".into(), files: vec![("M".into(), "b.kicad_pcb".into())], at: 1, base: false, start: false, po: !p.is_empty() };
        let steps = vec![mk("a1", ""), mk("a2", "a1"), mk("b1", ""), mk("b2", "b1"), mk("gone", "b2")];
        let held: HashMap<&str, Vec<&str>> = [("/p/.backplane/history.git", vec!["b2"]), ("/p/.backplane/history.git.untrusted-9", vec!["a1", "a2", "b1"])].into_iter().collect();
        let mut asked = vec![];
        let out = place(steps, &mut |d, want| { asked.push(d.to_string()); want.iter().filter(|c| held.get(d).is_some_and(|h| h.contains(&c.as_str()))).cloned().collect() }, &|g| vec![format!("{g}.untrusted-9")]);
        assert_eq!(out.iter().map(|s| (s.c.as_str(), s.g.rsplit('/').next().unwrap(), s.po)).collect::<Vec<_>>(),
            [("a1", "history.git.untrusted-9", false), ("a2", "history.git.untrusted-9", true), ("b1", "history.git.untrusted-9", false), ("b2", "history.git", false)],
            "a moved-aside history still shows; a step whose step before was moved away shows without marks; a commit found nowhere is no step");
        let v = bar_of_on(false, out, &[], 0, "/p/b.kicad_pcb", &|t| format!("T{t}"));
        assert_eq!(v["steps"][1]["old"], "git\t/p/.backplane/history.git.untrusted-9\ta1\t2\t/p/b.kicad_pcb"); assert_eq!(v["steps"][3]["old"], ""); assert_eq!(v["steps"][3]["title"], "Step 4 of 4");
    }
    #[test] fn active_board_picks_latest_unambiguous_saved_change() {
        let mk = |c: &str, p: &str, top: &str, w: &str, files: &[(&str, &str)]| Step {
            id: format!("step:{c}"), entry: String::new(), c: c.into(), p: p.into(), g: "/r/.git".into(), top: top.into(),
            files: files.iter().map(|(st, rel)| (st.to_string(), rel.to_string())).collect(),
            at: 1, base: p.is_empty() && w != "", start: w == "start", po: !p.is_empty(),
        };
        let boards = vec!["main.kicad_pcb".to_string(), "boards/alt/alt.kicad_pcb".to_string()];
        // baseline and turn-start steps are ignored
        let s0 = vec![mk("c0", "", "/r", "start", &[("A", "p/main.kicad_pcb"), ("A", "p/boards/alt/alt.kicad_pcb")])];
        assert_eq!(active_board_of_on(false, &s0, "/r/p", &boards), "");
        // single-board edit wins over subsequent start step and multi-board ambiguous step
        let s1 = vec![
            mk("c0", "", "/r", "start", &[("A", "p/main.kicad_pcb")]),
            mk("c1", "c0", "/r", "", &[("M", "p/boards/alt/alt.kicad_pcb")]),
            mk("c2", "c1", "/r", "start", &[("M", "p/main.kicad_pcb")]),
            mk("c3", "c2", "/r", "", &[("M", "p/main.kicad_pcb"), ("M", "p/boards/alt/alt.kicad_pcb")]),
            mk("c4", "c3", "/r", "", &[("M", "p/other/unlisted.kicad_pcb")]),
        ];
        assert_eq!(active_board_of_on(false, &s1, "/r/p", &boards), "boards/alt/alt.kicad_pcb");
        // deleted board file is ignored; companion schematic-only edit resolves its owning board
        let s2 = vec![
            mk("c1", "c0", "/r", "", &[("M", "p/main.kicad_pcb")]),
            mk("c2", "c1", "/r", "", &[("D", "p/main.kicad_pcb"), ("M", "p/boards/alt/alt.kicad_sch")]),
        ];
        assert_eq!(active_board_of_on(false, &s2, "/r/p", &boards), "boards/alt/alt.kicad_pcb");
        // Windows MSYS top and case-insensitive path matching
        let sw = vec![mk("c1", "c0", "/c/Repo", "", &[("M", "Proj/Boards/Alt/ALT.KICAD_PCB")])];
        assert_eq!(active_board_of_on(true, &sw, r"C:\Repo\Proj", &boards), "boards/alt/alt.kicad_pcb");
    }
    #[test] fn an_after_reply_step_and_an_unknown_source_say_so() {
        let es = vec![msg("a1", "assistant", "  Moved U3.\nmore", 5), step("c1", "c0", "a1", "", &["M\tb.kicad_pcb"], 6), step("c2", "c1", "gone", "", &["M\tb.kicad_pcb"], 0)];
        let v = bar(&es, 0, "", &|t| format!("T{t}"));
        assert_eq!(v["steps"][0]["detail"], "Saved T6 · After reply · Moved U3."); assert_eq!(v["steps"][1]["detail"], "Saved Time unavailable · Source unavailable");
        assert_eq!(v["live"], "Live · 2 changes"); assert_eq!(live_words(1, 1), "Live · 1 change");
    }
    /// #1110: a repeated history.steps for the same thread and file replaces the one still going: the older is stopped (its future, and so its git,
    /// dropped) and its caller gets the newer answer; another key is left alone.
    #[tokio::test(flavor = "multi_thread")] async fn a_repeated_request_replaces_the_one_still_going() {
        struct Dropped(Arc<std::sync::atomic::AtomicBool>); impl Drop for Dropped { fn drop(&mut self) { self.0.store(true, Ordering::SeqCst) } }
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false)); let g2 = gone.clone();
        let key = format!("t-{}\nboard\n", std::process::id());
        let first = tokio::spawn(latest(key.clone(), async move { let _d = Dropped(g2); std::future::pending::<()>().await; json!("never") }));
        let other = tokio::spawn(latest(format!("{key}other"), async { tokio::time::sleep(Duration::from_millis(300)).await; json!("other") }));
        tokio::time::sleep(Duration::from_millis(100)).await; assert!(!first.is_finished());
        let second = latest(key.clone(), async { tokio::time::sleep(Duration::from_millis(50)).await; json!("fresh") }).await;
        assert_eq!(second, Some(json!("fresh")));
        assert!(gone.load(Ordering::SeqCst), "the older run was stopped");
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), first).await.unwrap().unwrap(), Some(json!("fresh")), "its caller has the newer answer");
        assert_eq!(other.await.unwrap(), Some(json!("other")), "another file's request is not touched");
        assert!(!runs().lock().unwrap().contains_key(&key), "nothing is left behind");
    }
    /// #1110: a history read past its deadline is no read (its folder shows none of the steps), not a wait.
    #[tokio::test] async fn a_history_read_past_its_deadline_is_skipped() {
        let t0 = Instant::now();
        assert_eq!(have("/nonexistent/history.git", &["abc1234".into()], Instant::now()).await, None);
        assert!(t0.elapsed() < Duration::from_secs(1));
    }
    #[test] fn msys_git_dir_and_top_paths_normalize_on_windows_only() {
        assert_eq!(msys_to_win_on(true, "/c/EDA/Demo/.git"), "C:/EDA/Demo/.git");
        assert_eq!(msys_to_win_on(true, "/C/EDA/Demo/.backplane/history.git"), "C:/EDA/Demo/.backplane/history.git");
        assert_eq!(msys_to_win_on(true, "/d"), "D:/");
        assert_eq!(msys_to_win_on(true, "/d/"), "D:/");
        assert_eq!(msys_to_win_on(true, "C:/EDA/Demo/.git"), "C:/EDA/Demo/.git");
        assert_eq!(msys_to_win_on(true, "/tmp/repo/.git"), "/tmp/repo/.git");
        assert_eq!(msys_to_win_on(true, "//server/share/.git"), "//server/share/.git");
        assert_eq!(msys_to_win_on(true, ""), "");
        assert_eq!(msys_to_win_on(false, "/c/EDA/Demo/.git"), "/c/EDA/Demo/.git");
        assert_eq!(msys_to_win_on(false, "/p/.git"), "/p/.git");

        let e = act("step:c1", "step", "kicad", &json!({"e": "m1", "c": "c1", "p": "c0", "g": "/c/EDA/Demo/.git", "t": "/c/EDA/Demo", "f": ["M\tdemo.kicad_pcb"], "w": ""}).to_string(), 100);
        let s = step_of_on(true, &e).unwrap();
        assert_eq!(s.g, "C:/EDA/Demo/.git");
        assert_eq!(s.top, "C:/EDA/Demo");
        let kept = place(vec![s], &mut |d, want| { assert_eq!(d, "C:/EDA/Demo/.git"); want.iter().cloned().collect() }, &|_| vec![]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].g, "C:/EDA/Demo/.git");
    }
    #[test] fn windows_mixed_slash_and_case_insensitive_paths_match_and_build_versions() {
        let win_step = |c: &str, p: &str, e: &str, w: &str, g: &str, t: &str, files: &[&str], at: u64| {
            act(&format!("step:{c}"), "step", "kicad", &json!({"e": e, "c": c, "p": p, "g": g, "t": t, "f": files, "w": w}).to_string(), at)
        };
        let es = vec![
            msg("m1", "user", "widen trace", 100),
            win_step("c0", "", "m1", "start", "/c/EDA/Demo/.git", "C:/EDA/Demo", &["A\tdemo.kicad_pcb", "A\tSub/Sheet.kicad_sch"], 101),
            act("tu1", "tool", "kicad_edit", "widen +5V", 110),
            win_step("c1", "c0", "tu1", "", "/c/EDA/Demo/.git", "C:/EDA/Demo", &["M\tdemo.kicad_pcb"], 111),
            act("tu2", "tool", "kicad_sch_edit", "add R1", 120),
            win_step("c2", "c1", "tu2", "", "/c/EDA/Demo/.git", "C:/EDA/Demo", &["M\tSub/Sheet.kicad_sch"], 121),
        ];

        for query in [r"C:\EDA\Demo\demo.kicad_pcb", "c:/EDA/demo/demo.kicad_pcb"] {
            let v = bar_on(true, &es, 0, query, &|t| format!("T{t}"));
            let steps = v["steps"].as_array().unwrap();
            assert_eq!(steps.len(), 2, "query {query}");
            assert_eq!(steps[0]["c"], "c0");
            assert_eq!(steps[1]["c"], "c1");
            assert_eq!(steps[1]["old"], "git\tC:/EDA/Demo/.git\tc0\t11\tC:/EDA/Demo/demo.kicad_pcb");
            assert_eq!(steps[1]["new"], "git\tC:/EDA/Demo/.git\tc1\t11\tC:/EDA/Demo/demo.kicad_pcb");
            assert_eq!(v["live"], "Live · 1 of 2 changes");
            assert_eq!(v["note"], "The live file. Each tick is a saved snapshot; pick one or play the history.");
        }

        let sch = bar_on(true, &es, 1, r"c:\eda\demo\sub\sheet.kicad_sch", &|t| format!("T{t}"));
        let s = sch["steps"].as_array().unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[1]["old"], "git\tC:/EDA/Demo/.git\tc1\t11\tC:/EDA/Demo/Sub/Sheet.kicad_sch", "preserves Git tree casing");
        assert_eq!(s[1]["new"], "git\tC:/EDA/Demo/.git\tc2\t11\tC:/EDA/Demo/Sub/Sheet.kicad_sch");

        // Non-git shadow repo step with MSYS top
        let shadow = vec![
            win_step("s0", "", "m1", "start", "/c/EDA/Demo/.backplane/history.git", "/c/EDA/Demo", &["A\tboards/demo.kicad_pcb"], 200),
            win_step("s1", "s0", "tu1", "", "/c/EDA/Demo/.backplane/history.git", "/c/EDA/Demo", &["M\tboards/demo.kicad_pcb"], 201),
        ];
        let sv = bar_on(true, &shadow, 0, r"C:\EDA\Demo\boards\demo.kicad_pcb", &|t| format!("T{t}"));
        assert_eq!(sv["steps"].as_array().unwrap().len(), 2);
        assert_eq!(sv["steps"][1]["new"], "git\tC:/EDA/Demo/.backplane/history.git\ts1\t11\tC:/EDA/Demo/boards/demo.kicad_pcb");

        // Non-matching paths return empty steps
        for miss in [r"C:\EDA\Demo\other.kicad_pcb", r"C:\EDA\Demo2\demo.kicad_pcb"] {
            let mv = bar_on(true, &es, 0, miss, &|t| format!("T{t}"));
            assert!(mv["steps"].as_array().unwrap().is_empty(), "should not match {miss}");
        }

        assert_eq!(version_on(true, "/c/EDA/Demo/.git", r"C:\EDA\Demo\", "abc1234", r"c:\eda\demo\Sub\Sheet.kicad_sch"),
            "git\tC:/EDA/Demo/.git\tabc1234\t11\tC:/EDA/Demo/Sub/Sheet.kicad_sch");
        assert_eq!(version_on(false, "/p/.git", "/p", "abc1234", r"/p\b.kicad_pcb"), "");
        assert_eq!(version_on(false, "/p/.git", "/P", "abc1234", "/p/b.kicad_pcb"), "");
    }

    fn legacy_entries(store: &Store, ents: &[Ent]) -> Vec<Src> {
        let mut out = Vec::with_capacity(ents.len());
        for e in ents {
            let Ok(l) = store.get(e.seq as usize - 1) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
            let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
            let at = v["at"].as_u64().unwrap_or(0);
            out.push(match v["$"].as_str().unwrap_or("") {
                "MessagePosted" => Src { id: s("msg"), msg: true, role: s("role"), kind: String::new(), text: s("text"), at },
                "ActivityLogged" => Src { id: s("act"), msg: false, role: s("tone"), kind: s("kind"), text: s("summary"), at },
                _ => continue,
            });
        }
        out
    }

    fn legacy_bar(store: &Store, model: &crate::model::Model, thread: &str, kind: u8, file: &str) -> Value {
        let ents = model.own_ents(thread);
        let es = legacy_entries(store, &ents);
        let steps: Vec<Step> = es.iter().filter_map(|e| step_of_on(false, e)).collect();
        bar_of_on(false, steps, &es, kind, file, &|t| format!("T{t}"))
    }

    fn optimized_bar(store: &Store, model: &crate::model::Model, thread: &str, kind: u8, file: &str) -> Value {
        let snap = model.own_ents_snap(thread);
        let resolved = load_thread_steps(store, thread, snap, false);
        build_bar(false, &resolved.steps, kind, file, &|t| format!("T{t}"), &|s| resolved.source_for(s), &|s| resolved.row_for(s))
    }

    fn push_event(store: &Store, model: &mut crate::model::Model, ev: &Value) {
        let line = ev.to_string();
        let seq = (store.append_many(&[line.as_str()]).unwrap() + 1) as u32;
        model.apply_line(seq, &line);
    }

    fn push_events_batch(store: &Store, model: &mut crate::model::Model, evs: &[String]) {
        let refs: Vec<&str> = evs.iter().map(String::as_str).collect();
        let first_0 = store.len();
        store.append_many(&refs).unwrap();
        for (i, line) in evs.iter().enumerate() {
            model.apply_line((first_0 + i + 1) as u32, line);
        }
    }

    #[test]
    fn batched_cache_matches_legacy_on_cold_warm_append_delete_and_new_store() {
        let dir = crate::plat::tmp::dir("histsteps-parity");
        let log_path = dir.join("events.jsonl");
        let store = Store::open(&log_path).unwrap();
        let mut model = crate::model::Model::default();
        let th = "th-parity";

        let long_msg = format!("{} extra", "a".repeat(180));
        push_event(&store, &mut model, &json!({"$":"MessagePosted","thread":th,"msg":"m1","role":"user","text":long_msg,"at":100,"extra":{"nested":[1,2,3]}}));
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"step:c0","tone":"step","kind":"kicad","summary":json!({"e":"m1","c":"c0","p":"","g":"/p/.git","t":"/p","f":["A\tb.kicad_pcb","A\ts.kicad_sch"],"w":"start"}).to_string(),"at":101}));
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"s1","tone":"info","kind":"steer","summary":"Steered: widen +5V","at":105}));
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"tu1","tone":"tool","kind":"Bash","summary":"cd /p && python3 widen.py\nline2","at":110}));
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"step:c1","tone":"step","kind":"kicad","summary":json!({"e":"tu1","c":"c1","p":"c0","g":"/p/.git","t":"/p","f":["M\tb.kicad_pcb"],"w":""}).to_string(),"at":111}));
        // Non-string/null edge fields and noise lines to ensure archive compaction + skip parity
        for i in 0..120 {
            push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":format!("n{i}"),"tone":"tool","kind":"Read","summary":format!("reading file {i} with padding {}", "x".repeat(80)),"at":120 + i}));
        }
        push_event(&store, &mut model, &json!({"$":"MessagePosted","thread":th,"msg":"m_null","role":null,"text":12345,"at":"not_a_number"}));
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"tu2","tone":"tool","kind":"mcp__backplane__kicad_sch_edit","summary":"mcp__backplane__kicad_sch_edit","at":300}));
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"step:c2","tone":"step","kind":"kicad","summary":json!({"e":"tu2","c":"c2","p":"c1","g":"/p/.git","t":"/p","f":["M\ts.kicad_sch"],"w":""}).to_string(),"at":301}));

        // Compact into zstd archive + hot tail so both paths are exercised.
        let cfg = crate::store::CompactConfig {
            trigger_bytes: 4 * 1024,
            hot_target_bytes: 2 * 1024,
            segment_bytes: 4 * 1024,
            frame_bytes: 2 * 1024,
            min_archive_bytes: 2 * 1024,
        };
        let rep = store.compact(&cfg).unwrap();
        assert!(rep.compacted, "expected archive compaction for parity test");

        // 1. Cold scan: exact parity, 0 store.get calls, 1 store.get_many call.
        store.reset_get_calls();
        store.reset_get_many_calls();
        let opt_cold = optimized_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        assert_eq!(store.get_calls(), 0, "cold scan must not call store.get");
        assert_eq!(store.get_many_calls(), 1, "cold scan must batch via store.get_many");
        let leg_cold = legacy_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        assert_eq!(opt_cold, leg_cold, "cold scan output must match legacy");

        // 2. Warm scan (0 new entries): exact parity, 0 store.get & 0 store.get_many calls.
        store.reset_get_calls();
        store.reset_get_many_calls();
        let opt_warm = optimized_bar(&store, &model, th, 1, "/p/s.kicad_sch");
        assert_eq!(store.get_calls(), 0, "warm scan must not call store.get");
        assert_eq!(store.get_many_calls(), 0, "warm scan must not call store.get_many");
        let leg_warm = legacy_bar(&store, &model, th, 1, "/p/s.kicad_sch");
        assert_eq!(opt_warm, leg_warm, "warm scan output must match legacy");

        // 3. Incremental append (+3 entries including a new step): 1 get_many for only the delta.
        push_event(&store, &mut model, &json!({"$":"MessagePosted","thread":th,"msg":"a1","role":"assistant","text":"Done: routed.","at":400}));
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"step:c3","tone":"step","kind":"kicad","summary":json!({"e":"a1","c":"c3","p":"c2","g":"/p/.git","t":"/p","f":["M\tb.kicad_pcb","D\told.kicad_pcb"],"w":""}).to_string(),"at":401}));
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"step:c4","tone":"step","kind":"kicad","summary":json!({"e":"","c":"c4","p":"c3","g":"/p/.git","t":"/p","f":["M\tb.kicad_pcb"],"w":""}).to_string(),"at":402}));
        store.reset_get_calls();
        store.reset_get_many_calls();
        let opt_inc = optimized_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        assert_eq!(store.get_calls(), 0, "incremental scan (>1 line) must not call store.get");
        assert_eq!(store.get_many_calls(), 1, "incremental scan must batch only the delta");
        let leg_inc = legacy_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        assert_eq!(opt_inc, leg_inc, "incremental append output must match legacy");

        // 4. Deletion (MessageDeleted removes m1 from own_ents): cache detects prefix change and rescans cleanly.
        push_event(&store, &mut model, &json!({"$":"MessageDeleted","thread":th,"msg":"m1","role":"user","at":450}));
        model.settle(&store);
        store.reset_get_calls();
        store.reset_get_many_calls();
        let opt_del = optimized_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        assert_eq!(store.get_calls(), 0, "rescan after delete must not call store.get");
        assert_eq!(store.get_many_calls(), 1, "rescan after delete must batch via store.get_many");
        let leg_del = legacy_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        assert_eq!(opt_del, leg_del, "post-delete rescan output must match legacy");

        // 5. Reopening the store gets a fresh instance_id and rescans cleanly.
        let store2 = Store::open(&log_path).unwrap();
        store2.reset_get_calls();
        store2.reset_get_many_calls();
        let opt_reopen = optimized_bar(&store2, &model, th, 0, "/p/b.kicad_pcb");
        assert_eq!(store2.get_calls(), 0);
        assert_eq!(store2.get_many_calls(), 1);
        assert_eq!(opt_reopen, leg_del, "new store instance must match legacy");
    }

    /// Release benchmark simulating the live 45k-entry thread stall (`snap[1010]` / `snap[1045]`).
    /// Run with: `scripts/cargo-q test --offline --release histsteps::tests::bench_histsteps_45k -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_histsteps_45k_archived_and_hot() {
        let dir = crate::plat::tmp::dir("histsteps-bench-45k");
        let log_path = dir.join("events.jsonl");
        let store = Store::open(&log_path).unwrap();
        let mut model = crate::model::Model::default();
        let th = "th-bench-45k";

        let total_entries = 45_000usize;
        let pad = "p".repeat(180);
        let mut step_n = 0usize;
        let mut prev_c = String::new();
        let mut batch = Vec::with_capacity(total_entries + 64);
        for i in 0..total_entries {
            let at = 1_700_000_000u64 + i as u64;
            if i % 1500 == 0 {
                let mid = format!("m{i}");
                batch.push(json!({"$":"MessagePosted","thread":th,"msg":mid,"role":"user","text":format!("turn {i}: route power rail\n{pad}"),"at":at,"meta":{"k":"v","n":i}}).to_string());
                let c = format!("c{step_n}");
                let w = if step_n == 0 { "start" } else { "" };
                batch.push(json!({"$":"ActivityLogged","thread":th,"act":format!("step:{c}"),"tone":"step","kind":"kicad","summary":json!({"e":mid,"c":c,"p":prev_c,"g":"/p/.git","t":"/p","f":["M\tb.kicad_pcb"],"w":w}).to_string(),"at":at + 1}).to_string());
                prev_c = c;
                step_n += 1;
            } else if i % 10 == 0 {
                batch.push(json!({"$":"MessagePosted","thread":th,"msg":format!("a{i}"),"role":"assistant","text":format!("step reply {i} {pad}"),"at":at}).to_string());
            } else {
                batch.push(json!({"$":"ActivityLogged","thread":th,"act":format!("t{i}"),"tone":"tool","kind":"Bash","summary":format!("cd /p && echo {i} {pad}"),"at":at}).to_string());
            }
        }
        push_events_batch(&store, &mut model, &batch);

        // Compact most of the log into seekable zstd archive frames (64 KB frames, 512 KB segments, 256 KB hot tail).
        let cfg = crate::store::CompactConfig {
            trigger_bytes: 512 * 1024,
            hot_target_bytes: 256 * 1024,
            segment_bytes: 512 * 1024,
            frame_bytes: 64 * 1024,
            min_archive_bytes: 256 * 1024,
        };
        let rep = store.compact(&cfg).unwrap();
        assert!(rep.compacted);

        // Legacy (before): per-entry store.get + serde_json::Value + full bar_of_on.
        store.reset_get_calls();
        store.reset_get_many_calls();
        let t0 = Instant::now();
        let leg = legacy_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        let legacy_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let legacy_gets = store.get_calls();

        // Optimized cold (after): chunked store.get_many + lightweight typed serde + cache populate.
        store.reset_get_calls();
        store.reset_get_many_calls();
        let t1 = Instant::now();
        let opt_cold = optimized_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        let cold_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let cold_gets = store.get_calls();
        let cold_get_manys = store.get_many_calls();
        assert_eq!(opt_cold, leg, "cold optimized output must match legacy");

        // Optimized warm (0 new entries).
        store.reset_get_calls();
        store.reset_get_many_calls();
        let t2 = Instant::now();
        let opt_warm = optimized_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        let warm_ms = t2.elapsed().as_secs_f64() * 1000.0;
        let warm_gets = store.get_calls();
        let warm_get_manys = store.get_many_calls();
        assert_eq!(opt_warm, leg, "warm optimized output must match legacy");

        // Optimized incremental (+5 new entries including 1 new step).
        for j in 0..4 {
            push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":format!("tail{j}"),"tone":"tool","kind":"Edit","summary":format!("edit {j}"),"at":1_800_000_000 + j}));
        }
        push_event(&store, &mut model, &json!({"$":"ActivityLogged","thread":th,"act":"step:c_tail","tone":"step","kind":"kicad","summary":json!({"e":"tail3","c":"c_tail","p":prev_c,"g":"/p/.git","t":"/p","f":["M\tb.kicad_pcb"],"w":""}).to_string(),"at":1_800_000_010}));
        store.reset_get_calls();
        store.reset_get_many_calls();
        let t3 = Instant::now();
        let opt_inc = optimized_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        let inc_ms = t3.elapsed().as_secs_f64() * 1000.0;
        let inc_gets = store.get_calls();
        let inc_get_manys = store.get_many_calls();
        let leg_inc = legacy_bar(&store, &model, th, 0, "/p/b.kicad_pcb");
        assert_eq!(opt_inc, leg_inc, "incremental optimized output must match legacy");

        eprintln!(
            "BENCH 45k entries (archived_segments={}, steps={}):\n  legacy:      {legacy_ms:.2} ms (store.get={legacy_gets})\n  opt cold:    {cold_ms:.2} ms (store.get={cold_gets}, get_many={cold_get_manys}, speedup={:.1}x)\n  opt warm:    {warm_ms:.4} ms (store.get={warm_gets}, get_many={warm_get_manys}, speedup={:.0}x)\n  opt +5 inc:  {inc_ms:.4} ms (store.get={inc_gets}, get_many={inc_get_manys}, speedup={:.0}x)",
            rep.segments_written,
            step_n,
            legacy_ms / cold_ms,
            legacy_ms / warm_ms.max(0.0001),
            legacy_ms / inc_ms.max(0.0001),
        );
        assert_eq!(cold_gets, 0);
        assert_eq!(warm_gets, 0);
        assert_eq!(warm_get_manys, 0);
        assert_eq!(inc_gets, 0);
        assert_eq!(inc_get_manys, 1);
    }
}
