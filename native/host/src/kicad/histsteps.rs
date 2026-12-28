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
    use crate::files::reach;
    // a folder that does not answer has no steps to show, and the bar says why
    let silent = |s: reach::Silent| json!({"thread": thread, "steps": [], "live": "Live", "note": s.to_string(), "code": reach::CODE});
    let cwd = match reach::design_root(&cwd.to_string_lossy()).await { Ok(c) => c, Err(s) => return silent(s) };
    let out = match tokio::time::timeout(GIT_LIMIT, fgit::repo_dirs(&cwd)).await { Ok(Err(s)) => return silent(s), Ok(Ok(o)) => o, Err(_) => String::new() }; let mut ls = out.split('\n');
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

}
