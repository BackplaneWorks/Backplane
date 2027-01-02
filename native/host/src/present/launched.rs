//! Kicked-off thread links attached to the originating user message or interim assistant message of a turn.
//!
//! When an agent or bot calls `thread_launch`, the hub persists a structured list under
//! `SettingSet` key `launched.msg.<launcher_thread>/<target_msg_id>`. Both the desktop presenter
//! (`present/thread.rs`) and the phone/web protocol (`data/mod.rs`) enrich entries from that
//! setting so reloads, multi-device views, and live updates during a running turn all show the
//! exact same deduplicated clickable pills.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;

pub const PREFIX: &str = "launched.msg.";

/// Setting key storing launched thread records attached to `msg` on `thread`.
pub fn key(thread: &str, msg: &str) -> String {
    format!("{PREFIX}{thread}/{msg}")
}

/// Parse `launched.msg.<thread>/<msg>` back into `(thread, msg)`.
pub fn parse_key(k: &str) -> Option<(&str, &str)> {
    let rest = k.strip_prefix(PREFIX)?;
    let (thread, msg) = rest.split_once('/')?;
    if thread.is_empty() || msg.is_empty() {
        return None;
    }
    Some((thread, msg))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub thread_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reply_to: String,
    #[serde(default)]
    pub at: u64,
}

#[cfg(test)]
thread_local! { pub(crate) static DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// Parse a `launched.msg.*` setting value into records.
pub fn parse_records(raw: &str) -> Vec<Record> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    #[cfg(test)]
    DECODED.with(|n| n.set(n.get() + 1));
    serde_json::from_str::<Vec<Record>>(raw).unwrap_or_default()
}

/// Merge `rec` into an existing `launched.msg.*` JSON value, deduplicating by `thread_id`.
/// If `thread_id` is already present, its metadata is refreshed in place while preserving order.
pub fn merge_record(existing_raw: &str, rec: Record) -> String {
    let tid = rec.thread_id.trim();
    if tid.is_empty() {
        return existing_raw.to_string();
    }
    let mut list = parse_records(existing_raw);
    if let Some(slot) = list.iter_mut().find(|r| r.thread_id == tid) {
        if !rec.title.is_empty() {
            slot.title = rec.title;
        }
        if !rec.project_id.is_empty() {
            slot.project_id = rec.project_id;
        }
        if !rec.project_name.is_empty() {
            slot.project_name = rec.project_name;
        }
        if !rec.machine.is_empty() {
            slot.machine = rec.machine;
        }
        if !rec.reply_to.is_empty() && slot.reply_to.is_empty() {
            slot.reply_to = rec.reply_to;
        }
        if rec.at > 0 && slot.at == 0 {
            slot.at = rec.at;
        }
    } else {
        list.push(rec);
    }
    serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_string())
}

/// Pick the message on `thread` that should carry a newly launched thread's link.
///
/// Prefers the newest non-blank, non-push assistant message posted in the current turn
/// (i.e., after the originating user message, such as an interim `thread_reply` `say...`
/// message or streamed text block). Falls back to the originating user message itself so
/// the pill appears immediately even before the agent emits any reply.
///
/// Returns `(target_msg_id, originating_user_msg_id)`.
pub fn pick_target_msg(rows: &[crate::model::Row], thread: &str) -> Option<(String, String)> {
    let mut msgs: Vec<&crate::model::Row> = rows
        .iter()
        .filter(|r| r.thread == thread && r.kind == "msg" && !r.id.is_empty())
        .collect();
    if msgs.is_empty() {
        return None;
    }
    msgs.sort_by_key(|r| (r.seq, r.ord));

    let origin_user = msgs.iter().rev().copied().find(|r| {
        r.role == "user"
            && !r.text.starts_with(super::thread::CARRY)
            && !super::thread::agent_only(&r.role, &r.text)
    });

    let min_seq = origin_user.map_or(0, |u| u.seq);
    let interim_assistant = msgs.iter().rev().copied().find(|r| {
        r.role == "assistant"
            && r.seq > min_seq
            && !r.text.trim().is_empty()
            && !r.akind.starts_with("push")
            && !r.id.starts_with("o:")
    });

    match (interim_assistant, origin_user) {
        (Some(a), Some(u)) => Some((a.id.clone(), u.id.clone())),
        (Some(a), None) => Some((a.id.clone(), String::new())),
        (None, Some(u)) => Some((u.id.clone(), u.id.clone())),
        (None, None) => None,
    }
}

/// Format the compact pill label (`%Project · Thread Title`, plus ` · ~machine` when remote).
pub fn pill_label(project_name: &str, title: &str, thread_id: &str, machine: &str) -> String {
    let p = project_name.trim().trim_start_matches('%');
    let t = title.trim();
    let tid = thread_id.trim();
    let base = match (!p.is_empty(), !t.is_empty()) {
        (true, true) => format!("%{p} · {t}"),
        (false, true) => t.to_string(),
        (true, false) => format!("%{p} · {tid}"),
        (false, false) => tid.to_string(),
    };
    let m = machine.trim().trim_start_matches('~');
    if m.is_empty() {
        base
    } else {
        format!("{base} · ~{m}")
    }
}

fn is_thread_id_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'~')
}

/// True iff `text` already contains a `backplane://thread/<thread_id>` link with a clean ID boundary.
pub fn text_contains_thread_link(text: &str, thread_id: &str) -> bool {
    let tid = thread_id.trim();
    if tid.is_empty() || text.is_empty() {
        return false;
    }
    let needle = format!("backplane://thread/{tid}");
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(rel) = text[start..].find(&needle) {
        let end = start + rel + needle.len();
        if end >= bytes.len() || !is_thread_id_char(bytes[end]) {
            return true;
        }
        start = start + rel + 1;
    }
    false
}

/// Collect link URLs already rendered on a push card so `launched` never duplicates them.
pub fn push_urls(push: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(items) = push.and_then(|p| p.get("items")).and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        if let Some(u) = item.get("refUrl").and_then(Value::as_str) {
            if !u.is_empty() {
                out.push(u.to_string());
            }
        }
        if let Some(links) = item.get("links").and_then(Value::as_array) {
            for l in links {
                if let Some(u) = l.get("url").and_then(Value::as_str) {
                    if !u.is_empty() {
                        out.push(u.to_string());
                    }
                }
            }
        }
    }
    out
}

/// Keep the current project and its name together. A move can also take a thread
/// out of any project, so an empty current project is different from no answer.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Live {
    pub title: String,
    pub project: String,
    pub name: String,
}

pub fn live(st: &crate::state::State, id: &str) -> Option<Live> {
    let t = st.threads.get(id).filter(|t| !t.deleted)?;
    let name = st.projects.get(&t.project).map(|p| p.title.clone()).unwrap_or_default();
    Some(Live { title: t.title.clone(), project: t.project.clone(), name })
}

/// A cached link follows both renames and moves without copying names on cache hits.
pub fn unchanged(st: &crate::state::State, id: &str, old: Option<&Live>) -> bool {
    let Some(t) = st.threads.get(id).filter(|t| !t.deleted) else { return old.is_none() };
    old.is_some_and(|v| v.title == t.title && v.project == t.project
        && v.name == st.projects.get(&t.project).map(|p| p.title.as_str()).unwrap_or(""))
}

/// Build the deduplicated links for a message. Unknown and deleted children
/// retain the snapshot saved at launch.
pub fn for_entry<F>(
    raw: &str,
    entry_text: &str,
    existing_urls: &[String],
    mut live_lookup: F,
) -> Vec<Value>
where
    F: FnMut(&str) -> Option<Live>,
{
    let records = parse_records(raw);
    if records.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(records.len());
    for rec in records {
        let tid = rec.thread_id.trim();
        if tid.is_empty() || !seen.insert(tid.to_string()) {
            continue;
        }
        if text_contains_thread_link(entry_text, tid)
            || existing_urls.iter().any(|u| text_contains_thread_link(u, tid))
        {
            continue;
        }
        let live = live_lookup(tid);
        let title = live.as_ref().map(|v| v.title.trim()).filter(|s| !s.is_empty()).unwrap_or(rec.title.trim());
        let project_id = live.as_ref().map_or(rec.project_id.as_str(), |v| v.project.as_str());
        let project_name = match &live {
            Some(v) if v.project != rec.project_id || !v.name.trim().is_empty() => v.name.trim(),
            _ => rec.project_name.trim(),
        };
        // a bot's own thread stands in that bot's chat: its title is enough (docs/BOT-THREADS.md)
        let place = if crate::state::botplace::owned(project_id) { "" } else { project_name };
        let label = pill_label(place, title, tid, &rec.machine);
        let url = format!("backplane://thread/{tid}");
        let mut obj = json!({
            "threadId": tid,
            "title": title,
            "projectId": project_id,
            "projectName": project_name,
            "label": label,
            "url": url,
            "at": rec.at,
        });
        if !rec.machine.is_empty() {
            obj["machine"] = json!(rec.machine);
        }
        if !rec.reply_to.is_empty() {
            obj["replyTo"] = json!(rec.reply_to);
        }
        out.push(obj);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_bots_own_thread_is_named_by_its_title_alone() {
        let raw = json!([{"threadId":"t9","projectId":"bot:b1","projectName":"Bub","title":"Three stays in Lisbon","at":1}]).to_string();
        let items = for_entry(&raw, "", &[], |_| Some(Live { title: String::new(), project: "bot:b1".into(), name: String::new() }));
        assert_eq!((items.len(), items[0]["label"].as_str()), (1, Some("Three stays in Lisbon")), "{items:?}");
    }
    use crate::model::Row;

    fn msg(seq: u64, thread: &str, id: &str, role: &str, akind: &str, text: &str) -> Row {
        Row {
            seq,
            ord: seq,
            id: id.into(),
            thread: thread.into(),
            src: String::new(),
            kind: "msg",
            role: role.into(),
            akind: akind.into(),
            text: text.into(),
            at: 1700000000 + seq,
        }
    }

    #[test]
    fn key_round_trips_local_and_far() {
        let k = key("t1", "say1700-1");
        assert_eq!(k, "launched.msg.t1/say1700-1");
        assert_eq!(parse_key(&k), Some(("t1", "say1700-1")));

        let fk = key("p9~t1", "t:t2:lr-1");
        assert_eq!(parse_key(&fk), Some(("p9~t1", "t:t2:lr-1")));

        assert_eq!(parse_key("launched.t1"), None);
        assert_eq!(parse_key("launched.msg./m1"), None);
        assert_eq!(parse_key("launched.msg.t1/"), None);
    }

    #[test]
    fn merge_record_dedupes_and_preserves_order() {
        let r1 = Record {
            thread_id: "t10".into(),
            title: "First".into(),
            project_id: "p1".into(),
            project_name: "Alpha".into(),
            machine: String::new(),
            reply_to: "m1".into(),
            at: 100,
        };
        let r2 = Record {
            thread_id: "t20".into(),
            title: "Second".into(),
            project_id: "p2".into(),
            project_name: "Beta".into(),
            machine: "bench".into(),
            reply_to: "m1".into(),
            at: 101,
        };
        let s1 = merge_record("", r1);
        let s2 = merge_record(&s1, r2);
        let s3 = merge_record(
            &s2,
            Record {
                thread_id: "t10".into(),
                title: "First Renamed".into(),
                project_id: "p1".into(),
                project_name: "Alpha".into(),
                machine: String::new(),
                reply_to: "m1".into(),
                at: 102,
            },
        );
        let parsed = parse_records(&s3);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].thread_id, "t10");
        assert_eq!(parsed[0].title, "First Renamed");
        assert_eq!(parsed[1].thread_id, "t20");
        assert_eq!(parsed[1].machine, "bench");
    }

    #[test]
    fn pick_target_prefers_interim_assistant_in_current_turn_else_user() {
        // Case 1: user message, then interim say message -> picks interim say
        let rows = vec![
            msg(1, "chat", "m1", "user", "", "kick off a build"),
            msg(2, "chat", "say1", "assistant", "", "On it, starting now."),
        ];
        assert_eq!(
            pick_target_msg(&rows, "chat"),
            Some(("say1".into(), "m1".into()))
        );

        // Case 2: user message, no assistant reply yet -> picks originating user message
        let rows_no_say = vec![msg(1, "chat", "m1", "user", "", "kick off a build")];
        assert_eq!(
            pick_target_msg(&rows_no_say, "chat"),
            Some(("m1".into(), "m1".into()))
        );

        // Case 3: earlier turn had an assistant message, new user message m2 has none yet -> picks m2, NOT old a1
        let rows_new_turn = vec![
            msg(1, "chat", "m1", "user", "", "first"),
            msg(2, "chat", "a1", "assistant", "", "done first"),
            msg(3, "chat", "m2", "user", "", "second"),
        ];
        assert_eq!(
            pick_target_msg(&rows_new_turn, "chat"),
            Some(("m2".into(), "m2".into()))
        );

        // Case 4: push card in current turn is skipped in favor of originating user message
        let rows_push = vec![
            msg(1, "chat", "m1", "user", "", "go"),
            msg(2, "chat", "tell:1", "assistant", "push{\"kind\":\"done\"}", "Done"),
        ];
        assert_eq!(
            pick_target_msg(&rows_push, "chat"),
            Some(("m1".into(), "m1".into()))
        );
    }

    #[test]
    fn text_contains_thread_link_respects_id_boundaries() {
        assert!(text_contains_thread_link("See backplane://thread/t1.", "t1"));
        assert!(text_contains_thread_link("[Fix](backplane://thread/t1)", "t1"));
        assert!(text_contains_thread_link("backplane://thread/p1~t9", "p1~t9"));
        assert!(!text_contains_thread_link("See backplane://thread/t10.", "t1"));
        assert!(!text_contains_thread_link("See backplane://thread/t1-2", "t1"));
        assert!(!text_contains_thread_link("No link here", "t1"));
    }

    #[test]
    fn for_entry_formats_dedupes_refreshes_and_skips_already_linked() {
        let raw = serde_json::to_string(&vec![
            Record {
                thread_id: "t1".into(),
                title: "Old Title".into(),
                project_id: "p1".into(),
                project_name: "Alpha".into(),
                machine: String::new(),
                reply_to: "m1".into(),
                at: 10,
            },
            Record {
                thread_id: "t1".into(),
                title: "Duplicate".into(),
                project_id: "p1".into(),
                project_name: "Alpha".into(),
                machine: String::new(),
                reply_to: "m1".into(),
                at: 11,
            },
            Record {
                thread_id: "t2".into(),
                title: "Already Linked".into(),
                project_id: "p1".into(),
                project_name: "Alpha".into(),
                machine: String::new(),
                reply_to: "m1".into(),
                at: 12,
            },
            Record {
                thread_id: "p9~t3".into(),
                title: "Remote Build".into(),
                project_id: "p2".into(),
                project_name: "Board".into(),
                machine: "mac-mini".into(),
                reply_to: "m1".into(),
                at: 13,
            },
        ])
        .unwrap();

        let items = for_entry(
            &raw,
            "Launched [Already Linked](backplane://thread/t2) and more.",
            &[],
            |tid| (tid == "t1").then(|| Live { title: "Fresh Title".into(), project: "p1".into(), name: "Alpha".into() }),
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["threadId"], "t1");
        assert_eq!(items[0]["label"], "%Alpha · Fresh Title");
        assert_eq!(items[0]["url"], "backplane://thread/t1");
        assert_eq!(items[1]["threadId"], "p9~t3");
        assert_eq!(items[1]["label"], "%Board · Remote Build · ~mac-mini");
        assert_eq!(items[1]["url"], "backplane://thread/p9~t3");
        assert_eq!(items[1]["machine"], "mac-mini");

        let moved = for_entry(&raw, "", &[], |_| Some(Live {
            title: "No project".into(), project: String::new(), name: String::new(),
        }));
        assert_eq!(moved[0]["projectId"], "");
        assert_eq!(moved[0]["label"], "No project");
    }
}
