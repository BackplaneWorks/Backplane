//! What `/give` hands over, as pure functions: the references a thread's work touched (its files and boards, the messages that asked and answered, the thread itself),
//! the summary that stands in when the writing model cannot be run, the text the receiving agent reads and the card every client draws. 0.14 handed over the
//! conversation alone; the summary and the references are what this adds (docs/PHONE-DATA.md, "Handoffs").
use super::plan::Line;
use serde_json::{json, Value};

/// The first words of the message a handoff is to the agent. The window and the phones leave that message out (`present::thread::agent_only`): they draw the card.
pub use crate::present::thread::{HANDOFF_HEAD as HEAD, HANDOFF_TONE as TONE};
#[cfg(test)] pub use crate::present::thread::handoff_card as card_of;
/// The tone and kind of the activity that carries the card; its summary is the card's JSON (never cut to a row's length: model.rs).
/// At most this many files and boards ride on a card.
const FILES: usize = 8;

fn clip(s: &str, n: usize) -> String { let one = s.split_whitespace().collect::<Vec<_>>().join(" "); if one.chars().count() > n { format!("{}...", one.chars().take(n.saturating_sub(3)).collect::<String>()) } else { one } }

/// Whether a tool writes the file it names (the text of its row is that file's path): the agents' own edit tools, and Backplane's file and viewer tools.
fn writes(kind: &str) -> bool {
    let k = kind.rsplit("__").next().unwrap_or(kind).to_ascii_lowercase();
    matches!(k.as_str(), "edit" | "write" | "multiedit" | "notebookedit" | "apply_patch" | "str_replace_editor" | "files_write" | "viewer_show")
}
/// Whether a row's text is a path: one line, no spaces, a folder or an extension in it.
fn path_like(t: &str) -> bool { let t = t.trim(); !t.is_empty() && t.len() <= 400 && !t.contains(['\n', ' ', '\t']) && (t.contains('/') || t.rsplit_once('.').map_or(false, |(a, e)| !a.is_empty() && !e.is_empty() && e.len() <= 12)) }
/// "board" for a KiCad design file, "file" for the rest.
fn kind_of_path(p: &str) -> &'static str { let l = p.to_ascii_lowercase(); if [".kicad_pcb", ".kicad_sch", ".kicad_pro"].iter().any(|e| l.ends_with(e)) { "board" } else { "file" } }

/// The references of a thread's work, in the order a person wants them: the thread, the message that asked and the one that answered, the boards, the files.
/// `es` newest first; `root` the thread's folder (a path under it is given relative to it, as a link to a file in the project wants it).
pub fn references(es: &[Line], src: &str, title: &str, root: &str) -> Vec<Value> {
    let mut out = vec![json!({"kind":"thread","label":title,"url":format!("backplane://thread/{src}"),"thread":src})];
    let real = |l: &&Line| l.msg && !l.id.is_empty() && !l.text.trim().is_empty() && !l.text.starts_with(HEAD);
    for (role, name) in [("user", "Asked"), ("assistant", "Answered")] {
        if let Some(l) = es.iter().filter(real).find(|l| l.role == role) {
            out.push(json!({"kind":"message","role":role,"label":format!("{name}: {}", clip(&l.text, 80)),"msg":l.id,"url":format!("backplane://thread/{src}#{}", l.id),"thread":src}));
        }
    }
    let mut seen: Vec<String> = vec![]; let (mut boards, mut files) = (vec![], vec![]);
    for l in es.iter().filter(|l| !l.msg && l.role != "error" && writes(&l.kind) && path_like(&l.text)) {
        let p = l.text.trim().to_string(); if seen.contains(&p) { continue } seen.push(p.clone());
        let rel = if root.is_empty() { p.clone() } else { p.strip_prefix(&format!("{}/", root.trim_end_matches('/'))).unwrap_or(&p).to_string() };
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let kind = kind_of_path(&p);
        let r = json!({"kind":kind,"label":name,"path":rel,"url":rel,"thread":src});
        if kind == "board" { boards.push(r) } else { files.push(r) }
    }
    out.extend(boards.into_iter().chain(files).take(FILES));
    out
}

/// What the summary is when the writing model gave none (it cannot be run, or answered nothing): where the thread was, in its own words.
pub fn fallback_summary(title: &str, es: &[Line]) -> String {
    let real = |l: &&Line| l.msg && !l.text.trim().is_empty() && !l.text.starts_with(HEAD);
    let last = |role: &str| es.iter().filter(real).find(|l| l.role == role).map(|l| clip(&l.text, 220));
    let mut s = format!("The thread \"{title}\".");
    if let Some(a) = last("user") { s.push_str(&format!(" It was last asked: {a}")); if !a.ends_with(['.', '?', '!']) { s.push('.') } }
    if let Some(a) = last("assistant") { s.push_str(&format!(" Its last reply: {a}")); if !a.ends_with(['.', '?', '!']) { s.push('.') } }
    s
}

/// The note the person typed after the targets: the text without `/give` and without the words that named a target (`is_target` says which those are).
pub fn note_of(text: &str, is_target: impl Fn(&str) -> bool) -> String {
    let t = text.trim(); let t = t.get(5..).unwrap_or("");
    t.split_whitespace().filter(|w| !(w.starts_with(['>', '%', '@']) && is_target(w))).collect::<Vec<_>>().join(" ")
}

/// Optional cross-machine metadata attached to a handoff card when moving a thread between machines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachineMeta {
    pub from_machine: String,
    pub to_machine: String,
    pub git_branch: String,
    pub git_status: String,
    pub patch_path: String,
}

/// The card every client draws in the receiving thread: where it came from, the person's note, the summary, the references.
pub fn card(src: &str, title: &str, note: &str, summary: &str, refs: &[Value]) -> Value {
    card_with_meta(src, title, note, summary, refs, None)
}

/// Like `card`, attaching optional cross-machine origin and git patch state when moving between paired machines.
pub fn card_with_meta(src: &str, title: &str, note: &str, summary: &str, refs: &[Value], meta: Option<&MachineMeta>) -> Value {
    let mut c = json!({"from":src,"title":title,"note":note,"summary":summary,"refs":refs});
    if let Some(m) = meta {
        if !m.from_machine.is_empty() { c["from_machine"] = json!(m.from_machine); }
        if !m.to_machine.is_empty() { c["to_machine"] = json!(m.to_machine); }
        if !m.git_branch.is_empty() { c["git_branch"] = json!(m.git_branch); }
        if !m.git_status.is_empty() { c["git_status"] = json!(m.git_status); }
        if !m.patch_path.is_empty() { c["patch_path"] = json!(m.patch_path); }
    }
    c
}
/// The activity that carries a card into a thread's log.
pub fn card_event(thread: &str, act: &str, at: u64, card: &Value) -> Value {
    json!({"$":"ActivityLogged","thread":thread,"act":act,"tone":TONE,"kind":TONE,"summary":card.to_string(),"at":at})
}

/// The message the receiving agent reads.
pub fn agent_text(card: &Value) -> String {
    let s = |k: &str| card[k].as_str().unwrap_or("").to_string();
    let (src, title) = (s("from"), s("title"));
    let from_m = s("from_machine");
    let mut t = if from_m.is_empty() {
        format!("{HEAD}\"{title}\" ({src}).")
    } else {
        format!("{HEAD}\"{title}\" ({src}), moved from {from_m}.")
    };
    if !s("git_branch").is_empty() || !s("git_status").is_empty() {
        let mut parts = vec![];
        if !s("git_branch").is_empty() { parts.push(format!("branch `{}`", s("git_branch"))); }
        if !s("git_status").is_empty() { parts.push(format!("status `{}`", s("git_status"))); }
        if !s("patch_path").is_empty() { parts.push(format!("patch `{}`", s("patch_path"))); }
        t.push_str(&format!("\n\nGit state: {}", parts.join(", ")));
    }
    if !s("summary").is_empty() { t.push_str(&format!("\n\nSummary: {}", s("summary"))) }
    if !s("note").is_empty() { t.push_str(&format!("\n\nThe user's note with it: {}", s("note"))) }
    let lines: Vec<String> = card["refs"].as_array().into_iter().flatten().filter(|r| r["kind"] != "thread").map(|r| match r["kind"].as_str().unwrap_or("") {
        "message" => format!("- message {} ({}): {}", r["msg"].as_str().unwrap_or(""), r["role"].as_str().unwrap_or(""), r["label"].as_str().unwrap_or("")),
        k => format!("- {k}: {}", r["path"].as_str().unwrap_or("")),
    }).collect();
    if !lines.is_empty() { t.push_str(&format!("\n\nWhat the work touched:\n{}", lines.join("\n"))) }
    t.push_str(&format!("\n\nRead the whole conversation with thread_read, threadId {src}, when you need more than this."));
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_card_survives_the_log() {
        let c = card("t1", "T", "n", "s", &[json!({"kind":"thread","label":"T","url":"backplane://thread/t1","thread":"t1"})]);
        let e = card_event("t2", "k1", 5, &c); assert_eq!((e["tone"].as_str(), e["kind"].as_str(), e["thread"].as_str()), (Some("handoff"), Some("handoff"), Some("t2")));
        assert_eq!(card_of(e["summary"].as_str().unwrap()), Some(c)); assert_eq!(card_of("Given to \"Two\""), None); assert_eq!(card_of("{}"), None);
    }
}
