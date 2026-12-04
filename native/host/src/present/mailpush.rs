//! Mailroom push notification cards (`entry.push`): turns structured mailroom tells (from `gate::tell_flush`
//! on `MessagePosted.push` -> `Row.akind = "push{...}"`) and legacy/unstructured `tell:` messages into a uniform,
//! scannable push-notification payload for GPUI, Web, iOS and Android.
//!
//! Pure: no IO, no globals. Clients render `entry.push` as a crisp push card (or burst stack when `items.len() > 1`)
//! while keeping regular conversational replies plain.
use serde_json::{json, Value};

/// Setting key for acknowledging a single push notification message (`SettingSet` = `"1"`).
pub fn ack_key(msg_id: &str) -> String { format!("mail.push.ack.{msg_id}") }

/// Setting key for marking all push notifications in a thread read up to a unix timestamp (seconds).
pub fn ack_all_key(thread: &str) -> String { format!("mail.push.ack_all.{thread}") }

/// Whether a push notification at `at` (seconds) is acknowledged by either its own key or `ack_all`.
pub fn is_acked(at: u64, ack_all_at: u64, has_ack: bool) -> bool {
    has_ack || (ack_all_at > 0 && at <= ack_all_at)
}

/// Apply hub-persisted ack state onto a slice of presented timeline entries and compute the
/// unread push summary `{unread, needsYou, latestId}` (or `None` when 0 unread).
pub fn apply_acks_and_summary(
    entries: &mut [Value],
    ack_all_at: u64,
    is_id_acked: impl Fn(&str) -> bool,
) -> Option<Value> {
    let mut unread: u64 = 0;
    let mut needs_you: u64 = 0;
    let mut latest_id = String::new();
    for entry in entries.iter_mut() {
        let id = entry["id"].as_str().unwrap_or("").to_string();
        let Some(push) = entry.get_mut("push").and_then(Value::as_object_mut) else { continue };
        let at = push
            .get("items")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|i| i["at"].as_u64())
            .unwrap_or(0);
        let acked = is_acked(at, ack_all_at, is_id_acked(&id));
        push.insert("acked".into(), json!(acked));
        if !acked {
            let n = push.get("items").and_then(Value::as_array).map(|a| a.len() as u64).unwrap_or(1);
            unread += n;
            let urg = push
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter(|i| i["kind"] == "needs_you").count() as u64)
                .unwrap_or(0);
            needs_you += urg;
            latest_id = id;
        }
    }
    if unread == 0 {
        None
    } else {
        Some(json!({
            "unread": unread,
            "needsYou": needs_you,
            "latestId": latest_id,
        }))
    }
}

/// Metadata for one badge/tone pair from a mailroom kind.
pub fn kind_meta(kind: &str) -> (&'static str, &'static str, &'static str) {
    match kind.trim().to_ascii_lowercase().as_str() {
        "needs_you" | "ask" | "secret" => ("needs_you", "NEEDS YOU", "warn"),
        "landed" | "merged" => ("landed", "LANDED", "ok"),
        "release" | "released" => ("release", "RELEASE", "accent"),
        "completed" | "done" => ("completed", "DONE", "accent"),
        "delivery" => ("delivery", "DELIVERY", "warn"),
        _ => ("notice", "UPDATE", "dim"),
    }
}

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max { return s.to_string(); }
    let head: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", head.trim_end())
}

/// Split a notification text into a crisp 1-line title and an optional concise body.
pub fn split_title_body(raw: &str) -> (String, String) {
    let clean = raw.replace("\r\n", "\n");
    let mut lines = clean.lines().map(|l| l.trim()).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or("");
    let first_clean = first
        .trim_start_matches(['#', '*', '-', '•', '>', ' '])
        .trim()
        .trim_matches('*')
        .trim();
    let rest: Vec<&str> = lines.collect();
    if rest.is_empty() {
        // If a single long paragraph has a clear first sentence or colon-break, split cleanly so the headline stays punchy.
        if first_clean.chars().count() > 110 {
            if let Some(i) = first_clean.find(". ").filter(|&i| i >= 18 && i <= 110) {
                return (first_clean[..=i].trim().to_string(), first_clean[i + 2..].trim().to_string());
            }
        }
        return (clip(first_clean, 140), String::new());
    }
    let body = rest.join("\n");
    (clip(first_clean, 140), body)
}

/// Derive `(refLabel, refUrl, source)` from a verified gate ref string (`pr:owner/repo#N`, `commit:owner/repo@sha`,
/// `release:owner/repo@tag`, `thread:<id>`, `ask:<id>`), falling back to links inside `text`.
pub fn ref_info(rkey: &str, text: &str, thread_title: &str) -> (String, String, String) {
    let r = rkey.trim();
    if let Some(rest) = r.strip_prefix("pr:") {
        if let Some((repo, num)) = rest.split_once('#') {
            return (
                format!("PR #{num}"),
                format!("https://github.com/{repo}/pull/{num}"),
                repo.rsplit('/').next().unwrap_or(repo).to_string(),
            );
        }
    }
    if let Some(rest) = r.strip_prefix("commit:") {
        if let Some((repo, sha)) = rest.split_once('@') {
            let short: String = sha.chars().take(7).collect();
            return (
                short.clone(),
                format!("https://github.com/{repo}/commit/{sha}"),
                repo.rsplit('/').next().unwrap_or(repo).to_string(),
            );
        }
    }
    if let Some(rest) = r.strip_prefix("release:") {
        if let Some((repo, tag)) = rest.split_once('@') {
            return (
                tag.to_string(),
                format!("https://github.com/{repo}/releases/tag/{tag}"),
                repo.rsplit('/').next().unwrap_or(repo).to_string(),
            );
        }
    }
    if let Some(id) = r.strip_prefix("thread:") {
        let src = if !thread_title.trim().is_empty() {
            thread_title.trim().to_string()
        } else {
            id.to_string()
        };
        return (
            "Open thread".to_string(),
            format!("backplane://thread/{id}"),
            src,
        );
    }
    if let Some(id) = r.strip_prefix("ask:") {
        // Prefer any backplane://thread/... link in text so clicking jumps directly to the asking thread.
        let url = find_url(text, "backplane://thread/").unwrap_or_default();
        return (
            "Answer ask".to_string(),
            url,
            if !thread_title.trim().is_empty() { thread_title.trim().to_string() } else { format!("ask:{id}") },
        );
    }
    // Fallback: extract a primary link from text (PR/release/commit/backplane thread).
    if let Some(u) = find_url(text, "https://github.com/") {
        if let Some((repo_part, tail)) = u.strip_prefix("https://github.com/").and_then(|s| s.split_once("/pull/")) {
            let num: String = tail.chars().take_while(char::is_ascii_digit).collect();
            if !num.is_empty() {
                return (format!("PR #{num}"), u.clone(), repo_part.rsplit('/').next().unwrap_or(repo_part).to_string());
            }
        }
        if let Some((repo_part, tail)) = u.strip_prefix("https://github.com/").and_then(|s| s.split_once("/releases/tag/")) {
            let tag: String = tail.chars().take_while(|c| !c.is_whitespace() && !matches!(c, ')' | ']' | '>' | ',')).collect();
            if !tag.is_empty() {
                return (tag, u.clone(), repo_part.rsplit('/').next().unwrap_or(repo_part).to_string());
            }
        }
    }
    if let Some(u) = find_url(text, "backplane://thread/") {
        return ("Open thread".to_string(), u, thread_title.trim().to_string());
    }
    (String::new(), String::new(), thread_title.trim().to_string())
}

fn find_url(text: &str, prefix: &str) -> Option<String> {
    let idx = text.find(prefix)?;
    let tail = &text[idx..];
    let url: String = tail
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, ')' | ']' | '>' | '"' | '\'' | '`'))
        .collect();
    let trimmed = url.trim_end_matches(['.', ',', ';', ':']);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn extract_checks(text: &str) -> &'static str {
    let low = text.to_ascii_lowercase();
    if ["checks failed", "tests failed", "test failed", "build failed", "gate failed", "drc failed", "erc failed"]
        .iter()
        .any(|w| low.contains(w))
    {
        return "failed";
    }
    if ["checks passed", "tests passed", "test passed", "all tests pass", "gate passed", "drc passed", "erc passed", "build passed"]
        .iter()
        .any(|w| low.contains(w))
    {
        return "passed";
    }
    ""
}

fn extract_next(text: &str) -> String {
    for line in text.lines() {
        let t = line.trim().trim_start_matches(['-', '*', '•', '>', ' ']).trim();
        let low = t.to_ascii_lowercase();
        if let Some(rest) = low.strip_prefix("next:") {
            let cut = t.len().saturating_sub(rest.len());
            let out = t[cut..].trim();
            if !out.is_empty() {
                return clip(out, 140);
            }
        }
    }
    String::new()
}

/// Build the structured `"push"` payload persisted on `MessagePosted` when `gate::tell_flush` flushes a batch.
pub fn from_batch(
    xs: &[Value],
    thread_title: impl Fn(&str) -> String,
    now: u64,
) -> Value {
    let mut items = Vec::with_capacity(xs.len());
    let mut urgent = false;
    for raw in xs {
        let kind_in = raw["kind"].as_str().unwrap_or("notice");
        let (kind, badge, tone) = kind_meta(kind_in);
        if kind == "needs_you" { urgent = true; }
        let text = raw["text"].as_str().unwrap_or("").trim();
        let rkey = raw["ref"].as_str().unwrap_or("");
        let th_id = rkey.strip_prefix("thread:").or_else(|| raw["thread"].as_str()).unwrap_or("");
        let th_title = if th_id.is_empty() { String::new() } else { thread_title(th_id) };
        let (title, body) = split_title_body(text);
        let (ref_label, ref_url, source) = ref_info(rkey, text, &th_title);
        let checks = extract_checks(text);
        let next = extract_next(text);
        let at = raw["at"].as_u64().unwrap_or(now);
        let mut item = json!({
            "kind": kind,
            "badge": badge,
            "tone": tone,
            "title": title,
            "body": body,
            "at": at,
        });
        if !source.is_empty() { item["source"] = json!(source); }
        if !rkey.is_empty() { item["ref"] = json!(rkey); }
        if !ref_label.is_empty() { item["refLabel"] = json!(ref_label); }
        if !ref_url.is_empty() { item["refUrl"] = json!(ref_url); }
        if !checks.is_empty() { item["checks"] = json!(checks); }
        if !next.is_empty() { item["next"] = json!(next); }
        items.push(item);
    }
    let summary = items.first().and_then(|i| i["title"].as_str()).unwrap_or("").to_string();
    json!({
        "v": 1,
        "urgent": urgent,
        "summary": summary,
        "items": items,
    })
}

/// Infer a kind for a legacy/unstructured `tell:` message.
fn infer_kind(id: &str, text: &str) -> &'static str {
    if id.starts_with("tell:secret-") { return "needs_you"; }
    if id.starts_with("tell:push-undelivered") { return "delivery"; }
    let low = text.to_ascii_lowercase();
    if low.contains("needs you") || low.contains("needs your") || low.contains("your call")
        || low.contains("approve") || low.contains("approval") || low.contains("waiting on you")
        || low.contains("blocked") || text.contains('?')
    {
        return "needs_you";
    }
    if low.contains("released") || low.contains("release ") || low.contains("/releases/tag/") {
        return "release";
    }
    if low.contains("landed") || low.contains("merged") || low.contains("on main") || low.contains("/pull/") {
        return "landed";
    }
    if low.starts_with("finished:") || low.starts_with("done:") || low.contains("completed") {
        return "completed";
    }
    "notice"
}

/// Split a legacy batched `tell:` text into individual chunks (`\n\n---\n\n` or bullet list `- ...`).
fn split_legacy_chunks(text: &str) -> Vec<String> {
    let norm = text.replace("\r\n", "\n");
    let trimmed = norm.trim();
    if trimmed.is_empty() { return vec![]; }
    if trimmed.contains("\n\n---\n\n") {
        return trimmed
            .split("\n\n---\n\n")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() >= 2 && lines.iter().all(|l| l.trim_start().starts_with("- ")) {
        return lines
            .into_iter()
            .map(|l| l.trim_start().trim_start_matches("- ").trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    vec![trimmed.to_string()]
}

/// Normalize a persisted `"push{...}"` object or synthesize one from a legacy `tell:` message.
/// Returns `None` for ordinary conversational assistant messages (non-`tell:` with no `"push"` metadata).
pub fn card(id: &str, akind: &str, text: &str, at: u64) -> Option<Value> {
    if let Some(raw) = akind.strip_prefix("push") {
        if let Ok(v) = serde_json::from_str::<Value>(raw) {
            if v["items"].as_array().is_some_and(|a| !a.is_empty()) {
                return Some(v);
            }
        }
    }
    if !super::thread::told_row(id) {
        return None;
    }
    let chunks = split_legacy_chunks(text);
    if chunks.is_empty() { return None; }
    let mut items = Vec::with_capacity(chunks.len());
    let mut urgent = false;
    for chunk in &chunks {
        let inferred = infer_kind(id, chunk);
        let (kind, badge, tone) = kind_meta(inferred);
        if kind == "needs_you" { urgent = true; }
        let (title, body) = split_title_body(chunk);
        let (ref_label, ref_url, source) = ref_info("", chunk, "");
        let checks = extract_checks(chunk);
        let next = extract_next(chunk);
        let mut item = json!({
            "kind": kind,
            "badge": badge,
            "tone": tone,
            "title": title,
            "body": body,
            "at": at,
        });
        if !source.is_empty() { item["source"] = json!(source); }
        if !ref_label.is_empty() { item["refLabel"] = json!(ref_label); }
        if !ref_url.is_empty() { item["refUrl"] = json!(ref_url); }
        if !checks.is_empty() { item["checks"] = json!(checks); }
        if !next.is_empty() { item["next"] = json!(next); }
        items.push(item);
    }
    let summary = items.first().and_then(|i| i["title"].as_str()).unwrap_or("").to_string();
    Some(json!({
        "v": 1,
        "urgent": urgent,
        "summary": summary,
        "items": items,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_assistant_message_is_not_a_push_card() {
        assert!(card("m123", "", "Sure, let's check the schematic.", 100).is_none());
        assert!(card("a42", "", "PR #101 landed on main.", 100).is_none());
    }

    #[test]
    fn structured_batch_builds_crisp_push_items() {
        let xs = vec![
            json!({
                "kind": "needs_you",
                "ref": "ask:q-lic",
                "text": "KiCad licence choice: GPL-only or keep extra notices?\nWaiting on your call before tagging. (backplane://thread/t-kicad)",
                "at": 1700000100
            }),
            json!({
                "kind": "landed",
                "ref": "pr:BackplaneWorks/Backplane#1842",
                "text": "PR #1842 merged to main.\nAll 42 checks passed.\nNext: test rev-C board",
                "at": 1700000095
            }),
        ];
        let p = from_batch(&xs, |th| if th == "t-kicad" { "Lead: KiCad".into() } else { String::new() }, 1700000100);
        assert_eq!(p["urgent"], true);
        assert_eq!(p["items"].as_array().unwrap().len(), 2);
        let first = &p["items"][0];
        assert_eq!(first["kind"], "needs_you");
        assert_eq!(first["badge"], "NEEDS YOU");
        assert_eq!(first["tone"], "warn");
        assert_eq!(first["refUrl"], "backplane://thread/t-kicad");
        let second = &p["items"][1];
        assert_eq!(second["kind"], "landed");
        assert_eq!(second["badge"], "LANDED");
        assert_eq!(second["tone"], "ok");
        assert_eq!(second["refLabel"], "PR #1842");
        assert_eq!(second["refUrl"], "https://github.com/BackplaneWorks/Backplane/pull/1842");
        assert_eq!(second["checks"], "passed");
        assert_eq!(second["next"], "test rev-C board");
        // Round-trip through akind
        let akind = format!("push{p}");
        let out = card("tell:1", &akind, "ignored", 1700000100).unwrap();
        assert_eq!(out["items"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn legacy_tell_messages_upgrade_automatically() {
        let single = card("tell:1794-1", "", "PR #1406 landed on main (https://github.com/BackplaneWorks/Backplane/pull/1406).\nTests passed.", 100).unwrap();
        assert_eq!(single["urgent"], false);
        assert_eq!(single["items"][0]["kind"], "landed");
        assert_eq!(single["items"][0]["refLabel"], "PR #1406");
        assert_eq!(single["items"][0]["checks"], "passed");

        let multi = card("tell:1794-2", "", "- Approve deploy to staging? (backplane://thread/t-dep)\n- Release v0.16.2 published (https://github.com/BackplaneWorks/Backplane/releases/tag/v0.16.2)", 200).unwrap();
        assert_eq!(multi["urgent"], true);
        assert_eq!(multi["items"].as_array().unwrap().len(), 2);
        assert_eq!(multi["items"][0]["kind"], "needs_you");
        assert_eq!(multi["items"][1]["kind"], "release");
        assert_eq!(multi["items"][1]["refLabel"], "v0.16.2");
    }

    #[test]
    fn thread_entries_emit_push_for_tell_and_keep_chat_plain() {
        use super::super::thread::{entries, Ent};
        let push_json = from_batch(
            &[json!({
                "kind": "landed",
                "ref": "pr:BackplaneWorks/Backplane#1842",
                "text": "PR #1842 merged to main.\nChecks passed.",
                "at": 1700000100
            })],
            |_| String::new(),
            1700000100,
        );
        let es = vec![
            Ent { id: "u1".into(), msg: true, role: "user".into(), akind: String::new(), text: "What's the status?".into(), at: 1700000010 },
            Ent { id: "a1".into(), msg: true, role: "assistant".into(), akind: String::new(), text: "All quiet so far.".into(), at: 1700000015 },
            Ent { id: "tell:1".into(), msg: true, role: "assistant".into(), akind: format!("push{push_json}"), text: "PR #1842 merged to main.\nChecks passed.".into(), at: 1700000100 },
        ];
        let out = entries(&es, false, &|_| false, 1700000200_000, None, &|_| 0, 0).unwrap();
        assert!(out[1].get("push").is_none(), "normal conversational reply has no push card");
        let p = out[2].get("push").expect("tell: entry emits structured push card");
        assert_eq!(p["items"][0]["badge"], "LANDED");
        assert_eq!(p["items"][0]["refLabel"], "PR #1842");
    }

    #[test]
    fn apply_acks_and_summary_tracks_unread_and_collapses_acknowledged() {
        let p1 = from_batch(&[json!({"kind":"landed","ref":"pr:o/r#1","text":"PR #1 merged.","at":100})], |_| String::new(), 100);
        let p2 = from_batch(&[json!({"kind":"needs_you","ref":"ask:a1","text":"Approve deploy?","at":200})], |_| String::new(), 200);
        let mut entries = vec![
            json!({"id":"tell:1","kind":"assistant","push":p1}),
            json!({"id":"tell:2","kind":"assistant","push":p2}),
        ];
        // Neither acked
        let s = apply_acks_and_summary(&mut entries, 0, |_| false).unwrap();
        assert_eq!((s["unread"].as_u64(), s["needsYou"].as_u64(), s["latestId"].as_str()), (Some(2), Some(1), Some("tell:2")));
        assert_eq!(entries[0]["push"]["acked"], false);
        assert_eq!(entries[1]["push"]["acked"], false);
        // Ack tell:1 specifically
        let s = apply_acks_and_summary(&mut entries, 0, |id| id == "tell:1").unwrap();
        assert_eq!((s["unread"].as_u64(), s["needsYou"].as_u64()), (Some(1), Some(1)));
        assert_eq!(entries[0]["push"]["acked"], true);
        assert_eq!(entries[1]["push"]["acked"], false);
        // Ack all up to 200 -> summary disappears (None)
        assert!(apply_acks_and_summary(&mut entries, 200, |_| false).is_none());
        assert_eq!(entries[0]["push"]["acked"], true);
        assert_eq!(entries[1]["push"]["acked"], true);
    }
}
