//! What each checkpoint's fold is made of. `build.rs` hashes these files into `ckpt::stamps`, and a checkpoint is trusted only by a build whose fold hashes the same (docs/STARTUP.md).
//!
//! The stamp must cover everything the fold's output depends on: a missed file is a stale checkpoint trusted again, which loses state silently, while a file too many costs one refold
//! of seconds. So when in doubt a file goes in. The test below walks every input and fails on any reach to a module that is neither an input nor written down in `NOT_INPUT` with why.
//! Nobody has to remember this: add a helper to a fold and the test says so.
#![allow(dead_code)]

const STATE: &[&str] = &["state/mod.rs", "state/autosettle.rs", "state/botplace.rs", "state/ext.rs", "state/fam.rs", "state/host.rs", "state/json.rs", "state/liveness.rs", "state/pebble.rs", "state/policy.rs", "state/star.rs",
    "state/summary.rs", "state/todo.rs", "state/turnend.rs", "state/uber.rs", "state/visible.rs", "state/watchdog.rs", "shelf.rs", "signal.rs", "bots/cat.rs", "present/replyref.rs"];

/// Checkpoint name, then the files (from `src/`) its fold reads. `extra` lists are joined with `STATE` by `inputs`.
pub const FOLDS: &[(&str, &[&str], bool)] = &[
    ("MODEL", &["model.rs"], false),
    ("STATE", &[], true),
    ("COMMANDS", &["commands/fold.rs", "session/event_type.rs"], false),
    ("AGENTS", &["agents/world.rs", "agents/lines.rs", "agents/bg.rs", "session/event_type.rs", "state/botplace.rs"], false),
    ("BOTS", &["bots/world.rs", "bots/catrig.rs", "bots/cat.rs", "bots/focus.rs", "bots/projstate.rs", "bots/recall/kept.rs", "bots/recall/tree.rs", "bots/gate.rs", "bots/mail/mod.rs", "bots/mail/mailbox.rs", "session/event_type.rs"], true),
    ("WAKES", &["agents/wake.rs", "session/event_type.rs"], false),
    ("FEED", &["net/feed.rs", "net/far.rs", "present/replyref.rs"], false),
    ("PEERS", &["net/peers.rs", "net/machines.rs"], false),
    ("TERM_TASKS", &["term/tasks_fold.rs"], false),
    ("ASKS", &["data/asks.rs"], false),
    // no fold: texts read from the log, saved with the entry count and line (`Model::tip`) they are good for
    ("PREVIEWS", &["data/previews.rs", "data/previewtext.rs", "data/previewfile.rs", "model.rs", "bots/reply.rs", "voice/mark.rs"], false),
];
pub fn inputs(name: &str) -> Vec<&'static str> {
    let (_, files, state) = FOLDS.iter().find(|f| f.0 == name).expect("a fold");
    let mut v: Vec<&'static str> = files.to_vec(); if *state { v.extend(STATE.iter().copied()); } v.sort(); v.dedup(); v
}

/// Reaches that shape no fold's output, whichever input makes them: the checkpointing itself, the log's line reader, timing, the copy switch, handler traits.
pub const INFRA: &[(&str, &str)] = &[
    ("crate::ckpt", "the checkpoint file format; it has its own VERSION"),
    ("crate::store", "hands the fold whole log lines; it decides nothing about them"),
    ("crate::startup", "timing lines on stderr"),
    ("crate::copy", "a process-wide switch, not a fold rule"),
    ("crate::api", "handler traits and types; no fold logic"),
];
/// One input's reach that is not part of its fold: (input, reach, why). Each is a decision somebody made, so a new reach stops and asks.
pub const NOT_INPUT: &[(&str, &str, &str)] = &[
    ("bots/catrig.rs", "include", "the rigs a phone draws, answered when asked for; the fold's of_event() reads none of them"),
    ("model.rs", "file::voice/mark.rs", "shows a spoken message's words when a row is read (parse_row); the fold keeps line numbers, never a row"),
    ("model.rs", "crate::plat::fs", "FileExt::read_exact_at for disk-backed model.bin reads; no fold logic"),
    ("model.rs", "crate::state::is_mail_run_id", "maintains in-memory non_deleted_non_mail_project_count secondary index (rebuilt on Model::load); nothing from it is saved in the checkpoint"),
    ("commands/fold.rs", "crate::settings::fallback::hold_key", "the key prefix a query (holds_of) reads by, when asked; the fold stores each logged key as it came"),
    ("state/policy.rs", "crate::lockorder", "which locks this thread holds, judged in debug and test builds; it hands the guard on as it is"),
    ("state/policy.rs", "crate::settings::proposal", "which open settings proposals a batch makes out of date, judged before the batch is logged (stale_proposals); the fold reads the AskClosed lines as they were logged"),
    ("state/host.rs", "crate::guard", "guard::Folding marks a fold in progress for /healthz; it reads nothing and decides nothing"),
    ("agents/world.rs", "super::first::key", "the key prefix a query (tasks_owed) reads by, when the repair at start asks it of the finished fold; the fold stores each logged key as it came"),
    ("agents/wake.rs", "crate::guard::carry_wait", "how long a start waits before it tells an owed end (Wakes::start); Book::apply reads only the log line"),
    ("agents/wake.rs", "super::wait_key", "whether a thread is in line to carry on, as an owed end is told (Wakes::owed_now); Book::apply reads only the log line"),
    ("agents/wake.rs", "crate::guard::safe", "safe mode holds a wake back as it fires (Book::fire); Book::apply reads only the log line"),
    ("agents/wake.rs", "crate::settings::models::sanitize_model_now", "the model a plan's one turn goes back to, as the turn ends (plan_once_end); Book::apply reads only the log line"),
    ("agents/wake.rs", "crate::plat::fs::is_abs", "checks a wake tool's file target when it is asked for (error()); Book::apply reads only the log line"),
    ("agents/wake.rs", "super::launch", "the text of a wake as it fires; Book::apply reads only the log line"),
    ("agents/wake.rs", "super::lines", "the id of a new wake; Book::apply reads only the log line"),
    ("agents/wake.rs", "super::mcp", "the wake tools' definitions; Book::apply reads only the log line"),
    ("agents/wake.rs", "super::now_s", "the clock, at a tool call; Book::apply reads only the log line"),
    ("agents/lines.rs", "crate::hub", "the host, in filter_claude_stream_allowance(), as an agent's events are about to be written; the fold takes only `Cx` and `num` from this file"),
    ("agents/lines.rs", "crate::settings::fallback::hold_key", "the key of a hold read in filter_claude_stream_allowance(), as an agent's events are about to be written; the fold takes only `Cx` and `num` from this file"),
    ("agents/lines.rs", "crate::settings::provider_usage", "how long a reading of Claude's limits is kept before it is written again (KEEP_S), as an agent's line becomes events; the fold reads the events as they were logged"),
    ("agents/lines.rs", "super::providers::acp", "formats live Claude tool_use summaries in tool_summary(); nothing from it is folded or saved in the AGENTS checkpoint"),
    ("agents/world.rs", "crate::bots::relocate", "cwd(), at read time; nothing from it is folded or saved"),
    ("agents/world.rs", "crate::bots::rpc", "cwd(), at read time; nothing from it is folded or saved"),
    ("agents/world.rs", "super::lockrec", "maintains serde-skipped in-memory active_locks index (rebuilt on World::load); nothing from it is saved in the checkpoint"),
    ("bots/focus.rs", "super::clock", "civil date formatting at query time (day_key_for); FocusState::apply_event reads only the log line"),
    ("bots/focus.rs", "super::ledger", "task board item parsing at query/brief synthesis time; FocusState::apply_event reads only the log line"),
    ("bots/focus.rs", "super::ledger::date", "task board YYYY-MM-DD due date validation at query/brief synthesis time; FocusState::apply_event reads only the log line"),
    ("bots/mail/mod.rs", "mod", "declares the mailroom's parts; the fold reads this file's types and mailbox.rs, both inputs"),
    ("bots/world.rs", "super::ident", "holder_me() and lease_guard_for() read the folded lease register at query time; World::apply reads only the log line"),
    ("bots/world.rs", "super::lease", "holder_me() and lease_guard_for() check CLOCK_BOOTTIME fencing at query time; World::apply reads only the log line"),
    ("bots/world.rs", "super::lease::boot_time_ms", "reads CLOCK_BOOTTIME at query time in holder_me(); nothing from it is folded or saved"),
    ("data/previews.rs", "super::*", "the list that asks and the table; the words come from data/previewtext.rs and the entries from model.rs, both inputs"),
    ("data/previewfile.rs", "super::*", "the table that is saved; the words come from data/previewtext.rs, an input"),
    ("data/previewfile.rs", "crate::settings::mask", "which previews are left out of the file, asked of the secrets there at each save; it changes no text"),
    ("net/feed.rs", "crate::hub", "the host and the push after a fold; Index::fold takes the event and far.rs"),
    ("net/feed.rs", "super::farstore", "a request's epoch; Index::fold takes the event and far.rs"),
    ("net/feed.rs", "super::outbox", "the push queue's type; Index::fold takes the event and far.rs"),
    ("net/feed.rs", "super::sign", "signing a reply; Index::fold takes the event and far.rs"),
    ("net/peers.rs", "crate::hub", "the host; Peers::fold takes the event"),
    ("net/peers.rs", "super::bump_enrich_state", "in-memory cache invalidation counter for view.enrich; nothing from it is folded or saved"),
    ("state/host.rs", "crate::hub", "the host; the state folds log lines"),
    ("state/host.rs", "crate::agents::summarizer", "a ticker's job at run time; the state folds log lines"),
    ("state/host.rs", "crate::mirror::warm_project_roots_async", "background cache warm-up after boot; nothing from it is folded or saved"),
    ("state/host.rs", "crate::present::screen::trim_when_idle", "releases process caches after policy boot without reading or changing folded state"),
    ("state/host.rs", "crate::present::sections::warm_hardware_cache_async", "background cache warm-up after boot; nothing from it is folded or saved"),
];

/// The crates that read and write every fold's lines and values: their versions, and the features asked of them here (`arbitrary_precision` decides how a number folds), are in every
/// stamp. They change about once a year. Another crate an input starts to use is asked about by a test below.
pub const DEPS: &[&str] = &["serde", "serde_core", "serde_json"];
pub const NOT_DEPS: &[(&str, &str)] = &[
    ("anyhow", "errors; nothing folded holds one"),
    ("libc", "asks the machine; nothing folded holds an answer"),
    ("tokio", "runs the hub's tasks; a fold is one plain loop"),
];
pub fn deps(lock: &str, toml: &str) -> String {
    let mut out = String::new();
    for d in DEPS {
        let rest = lock.replace('\r', ""); let rest = rest.split_once(&format!("name = \"{d}\"\nversion = \"")).unwrap_or_else(|| panic!("{d} is not in Cargo.lock")).1;
        out.push_str(&format!("{d} {}\n", &rest[..rest.find('"').unwrap()]));
        for l in toml.lines().filter(|l| l.split('=').next().is_some_and(|k| k.trim() == *d)) { out.push_str(l.trim()); out.push('\n'); }
    }
    out
}

/// A file's code: all of it but its test modules, with blank lines and whole-line comments dropped and indentation ignored. Editing a test or a comment refolds nothing.
pub fn code(s: &str) -> String {
    let mut out = String::new(); let mut lines = s.lines().peekable();
    while let Some(l) = lines.next() {
        let t = l.trim();
        if t.starts_with("#[cfg(test)]") {
            let after = t["#[cfg(test)]".len()..].trim();
            let next = if after.is_empty() { lines.peek().map_or("", |n| n.trim()) } else { after };
            // only a test module is left out, up to its closing brace at the line's start: neither an early `#[cfg(test)] use` nor code below the tests may fall out of the stamp
            if next.starts_with("mod ") || next.starts_with("pub mod ") {
                if after.is_empty() { lines.next(); }
                if !next.ends_with(';') && !next.ends_with('}') { for l in lines.by_ref() { if l.starts_with('}') { break } } }
                continue
            }
        }
        if t.starts_with("#[cfg(all(test,") { for l in lines.by_ref() { if l.starts_with('}') { break } } continue } // an item for some test builds, to its closing brace
        if t.is_empty() || t.starts_with("//") { continue }
        out.push_str(t); out.push('\n');
    }
    out
}
pub fn stamp<'a>(texts: impl Iterator<Item = &'a str>) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for t in texts { for b in code(t).bytes().chain([0xff]) { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); } }
    h | 1 // never 0, which is what a checkpoint from before stamps reads as
}

/// The paths a file's code reaches: `crate::a::b`, `super::a`, `use super::{a, b::c}`, `mod a;` (`file::<path>` when `#[path]` says where it is), and `include` for a file compiled in.
pub fn reaches(src: &str) -> Vec<String> {
    let c = code(src); let mut out = vec![];
    let word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    for root in ["crate::", "super::"] {
        let mut at = 0;
        while let Some(i) = c[at..].find(root) {
            let s = at + i; at = s + root.len();
            if s > 0 && (word(c.as_bytes()[s - 1]) || c.as_bytes()[s - 1] == b':') { continue } // `x::super::`, `mycrate::`
            let rest = &c[s + root.len()..];
            if let Some(g) = rest.strip_prefix('{') { // a group: every member, nested groups as their head
                let (mut depth, mut item, mut items) = (0, String::new(), vec![]);
                for ch in g.chars() { match ch { '{' => { depth += 1; item.push(ch) } '}' if depth == 0 => break, '}' => { depth -= 1; item.push(ch) } ',' if depth == 0 => items.push(std::mem::take(&mut item)), _ => item.push(ch) } }
                items.push(item);
                for it in items { let p = path_of(it.trim()); if !p.is_empty() { out.push(format!("{root}{p}")) } }
            } else { let p = path_of(rest); if !p.is_empty() { out.push(format!("{root}{p}")) } else if rest.starts_with('*') { out.push(format!("{root}*")) } }
        }
    }
    let mut at: Option<&str> = None;
    for l in c.lines() {
        let mut t = l; while let Some((a, rest)) = t.strip_prefix("#[").and_then(|r| r.split_once(']')) { if let Some(p) = a.strip_prefix("path = \"") { at = Some(p.trim_end_matches('"')); } t = rest.trim_start(); }
        if t.is_empty() { continue } // an attribute on its own line belongs to the next one
        let t = t.strip_prefix("pub(crate) ").or(t.strip_prefix("pub ")).unwrap_or(t); let path = at.take();
        if let Some(n) = t.strip_prefix("mod ").and_then(|n| n.split_once(';')) { out.push(path.map_or_else(|| format!("mod::{}", n.0), |p| format!("file::{p}"))) }
    }
    if ["include", "include_str", "include_bytes"].iter().any(|m| c.contains(&format!("{m}!("))) { out.push("include".into()) }
    out.sort(); out.dedup(); out
}
/// The module part of a path: lower-case segments, up to the first type or anything else.
fn path_of(s: &str) -> String {
    let mut p: Vec<&str> = vec![];
    for seg in s.split("::") {
        let end = seg.find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')).unwrap_or(seg.len());
        if end == 0 { break } p.push(&seg[..end]); if end != seg.len() { break }
    }
    p.join("::")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    fn src() -> PathBuf { PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("run by cargo")).join("src") }
    /// The source file a reach lands in, longest match first.
    fn resolve(root: &Path, from: &str, reach: &str) -> Option<String> {
        let dir = Path::new(from).parent().unwrap_or(Path::new(""));
        if let Some(p) = reach.strip_prefix("file::") { // as `#[path]` finds it: from the file's own folder
            let mut v: Vec<&str> = dir.to_str()?.split('/').filter(|s| !s.is_empty()).collect(); for s in p.split('/') { if s == ".." { v.pop(); } else { v.push(s) } }
            let f = v.join("/"); return root.join(&f).is_file().then_some(f)
        }
        let in_mod = from.ends_with("/mod.rs");
        let (base, rest): (PathBuf, &str) = if let Some(r) = reach.strip_prefix("crate::") { (PathBuf::new(), r) }
            else if let Some(r) = reach.strip_prefix("super::") { (if in_mod { dir.parent().unwrap_or(Path::new("")).to_path_buf() } else { dir.to_path_buf() }, r) }
            else if let Some(r) = reach.strip_prefix("mod::") { (if in_mod { dir.to_path_buf() } else { dir.join(Path::new(from).file_stem().unwrap()) }, r) } else { return None };
        let segs: Vec<&str> = rest.split("::").collect();
        if reach == "crate::statehost" || reach.starts_with("crate::statehost::") { return Some("state/host.rs".into()) } // `#[path]` in main.rs
        for n in (1..=segs.len()).rev() {
            let p = base.join(segs[..n].join("/"));
            for c in [p.with_extension("rs"), p.join("mod.rs")] { if root.join(&c).is_file() { return Some(c.to_string_lossy().replace('\\', "/")) } }
        }
        if reach.starts_with("mod::") { return None } // a module is a file: not found is a hole here, not an item
        // no file by that name: an item of the module itself (`super::head` in bots/mail/mailbox.rs is bots/mail/mod.rs)
        for c in [base.join("mod.rs"), base.with_extension("rs"), PathBuf::from("main.rs")] { if root.join(&c).is_file() && c != Path::new(".rs") { return Some(c.to_string_lossy().replace('\\', "/")) } }
        None
    }
    #[test] fn every_fold_reach_is_an_input_or_written_down() {
        let root = src(); let mut bad = vec![];
        for (name, _, _) in FOLDS {
            let files = inputs(name);
            for f in &files {
                let text = std::fs::read_to_string(root.join(f)).unwrap_or_else(|_| panic!("{name}: {f} does not exist"));
                for r in reaches(&text) {
                    if INFRA.iter().any(|(p, _)| r == *p || r.starts_with(&format!("{p}::"))) { continue }
                    if NOT_INPUT.iter().any(|(i, p, _)| i == f && (r == *p || r.starts_with(&format!("{p}::")))) { continue }
                    match resolve(&root, f, &r) { Some(t) if files.contains(&t.as_str()) => {} Some(t) => bad.push(format!("{name}: {f} reaches {r} ({t})")), None if r.ends_with('*') => {} None => bad.push(format!("{name}: {f} reaches {r} (no such file)")) }
                }
            }
        }
        bad.sort(); bad.dedup();
        assert!(bad.is_empty(), "a fold's stamp must cover what it reads: add each to the fold's inputs, or to NOT_INPUT with why:\n{}", bad.join("\n"));
    }
    #[test] fn every_written_exception_still_exists() {
        let root = src();
        for (f, p, why) in NOT_INPUT {
            assert!(!why.is_empty(), "{f} {p}");
            let r = reaches(&std::fs::read_to_string(root.join(f)).unwrap());
            assert!(r.iter().any(|x| x == p || x.starts_with(&format!("{p}::"))), "{f} no longer reaches {p}: remove it from NOT_INPUT");
        }
    }
    #[test] fn every_crate_a_fold_uses_is_in_the_stamps_or_written_down() {
        let toml = std::fs::read_to_string(src().join("../Cargo.toml")).unwrap(); let toml = toml.replace('\r', "");
        let deps = toml.split("\n[").find_map(|s| s.strip_prefix("dependencies]")).unwrap();
        let mut bad = vec![];
        for d in deps.lines().filter_map(|l| l.split_once('=')).map(|(k, _)| k.trim()).filter(|k| !k.starts_with('#')) {
            if DEPS.contains(&d) || NOT_DEPS.iter().any(|(n, _)| *n == d) { continue }
            let used = format!("{}::", d.replace('-', "_"));
            for (name, _, _) in FOLDS { for f in inputs(name) {
                let c = code(&std::fs::read_to_string(src().join(f)).unwrap());
                if c.match_indices(&used).any(|(i, _)| i == 0 || !(c.as_bytes()[i - 1].is_ascii_alphanumeric() || matches!(c.as_bytes()[i - 1], b'_' | b':'))) { bad.push(format!("{f} uses {d}")) }
            } }
        }
        bad.sort(); bad.dedup();
        assert!(bad.is_empty(), "a crate that shapes what is folded belongs in DEPS, another in NOT_DEPS with why:\n{}", bad.join("\n"));
    }
    #[test] fn a_reach_by_path_a_compiled_in_file_and_code_below_the_tests_are_seen() {
        let r = reaches("#[path = \"voice/mark.rs\"]\npub mod a;\n#[path = \"../x.rs\"] mod b;\nmod c;\nstatic T: &str = include_str!(\"t.json\");\n");
        assert_eq!(r, ["file::../x.rs", "file::voice/mark.rs", "include", "mod::c"]);
        let s = |t: &str| stamp([t].into_iter());
        let t = |tail: &str| format!("fn f() {{}}\n#[cfg(test)]\nmod tests {{\n    fn t() {{\n    }}\n}}\n{tail}");
        assert_ne!(s(&t("fn g() { 1 }\n")), s(&t("fn g() { 2 }\n")), "code below the tests");
        let lock = |v: &str| DEPS.iter().map(|d| format!("[[package]]\nname = \"{d}\"\nversion = \"{v}\"\n")).collect::<String>();
        let toml = "serde = \"1\"\nserde_json = { version = \"1\", features = [\"a\"] }\ntokio = \"1\"\n";
        assert_ne!(deps(&lock("1.0.1"), toml), deps(&lock("1.0.2"), toml)); assert_ne!(deps(&lock("1.0.1"), toml), deps(&lock("1.0.1"), &toml.replace("\"a\"", "\"b\"")));
        assert_eq!(deps(&lock("1.0.1"), toml), deps(&lock("1.0.1"), &toml.replace("tokio = \"1\"", "tokio = \"2\"")), "another crate refolds nothing");
    }
    #[test] fn a_new_file_in_the_state_folder_must_be_listed() {
        let mut on_disk: Vec<String> = std::fs::read_dir(src().join("state")).unwrap().map(|e| format!("state/{}", e.unwrap().file_name().to_string_lossy())).filter(|n| n.ends_with(".rs")).collect();
        on_disk.sort(); for f in on_disk { assert!(STATE.contains(&f.as_str()), "{f} is not in STATE"); }
    }
    #[test] fn a_change_to_code_moves_the_stamp_and_a_comment_or_test_does_not() {
        let s = |t: &str| stamp([t].into_iter());
        let base = "fn f() { 1 }\n#[cfg(test)]\nmod tests { fn t() {} }\n";
        assert_ne!(s(base), s("fn f() { 2 }\n#[cfg(test)]\nmod tests { fn t() {} }\n"), "the fold changed");
        assert_eq!(s(base), s("// a note\n\n   fn f() { 1 }\n#[cfg(test)]\nmod tests { fn t() { assert!(true) } }\n"), "only a comment, spacing and a test");
        assert_eq!(s(base), s("fn f() { 1 }\n#[cfg(test)] mod tests { }\n"), "the attribute on the same line");
    }
}
