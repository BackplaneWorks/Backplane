//! The words a thread's row previews: which part of a message, and how much of it. The saved previews (previews.rs) are trusted only by a build whose
//! code here is the same (fold_inputs.rs), so what makes a preview's text belongs in this file.
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;

const PREVIEW: usize = 140;
pub(super) fn clip(s: &str, n: usize) -> String { let t: String = s.chars().take(n).collect(); t.replace('\n', " ") }
fn is_attachment_line(l: &str) -> bool { (l.starts_with("[attachment: ") || l.starts_with("[Attached image: ")) && l.ends_with(']') }
pub(crate) fn shown_text(t: &str) -> Cow<'_, str> {
    if !t.contains("[attachment: ") && !t.contains("[Attached image: ") { return Cow::Borrowed(t) }
    Cow::Owned(t.lines().filter(|l| !is_attachment_line(l.trim())).collect::<Vec<_>>().join("\n").trim_end().to_string())
}
/// Only a person's whole leading reply block is transport. Split it before hiding attachment lines, as in user_entry.
pub(crate) fn reply_body(user: bool, text: &str) -> Option<&str> {
    if !user { return None }
    crate::bots::reply::parts(text).map(|(_, _, body)| body)
}
/// Search also returns thread rows. A reply there previews its own body.
pub(super) fn message_preview(r: &crate::model::Row) -> String {
    let body = reply_body(r.role == "user", &r.text).unwrap_or(&r.text);
    clip(&shown_text(body), PREVIEW)
}

#[derive(Deserialize)]
struct PreviewEv<'a> {
    #[serde(rename = "$", borrow)]
    t: Cow<'a, str>,
    #[serde(borrow)]
    role: Option<Cow<'a, str>>,
    #[serde(borrow)]
    text: Option<Cow<'a, str>>,
}

#[inline]
fn preview_from_msg(role: &str, text: &str) -> Option<String> {
    let text_cow: Cow<'_, str> = if text.starts_with(crate::model::voice_mark::OPEN) {
        Cow::Owned(crate::model::voice_mark::split(text).0)
    } else {
        Cow::Borrowed(text)
    };
    if text_cow.trim().is_empty() {
        return None;
    }
    let body = reply_body(role == "user", &text_cow).unwrap_or(&text_cow);
    Some(clip(&shown_text(body), PREVIEW))
}

/// Fast-filter and extract a preview from a raw log line with exact parity to `parse_row` + `message_preview`,
/// without allocating a full `Row` or polluting `store.row_cache`.
/// Returns `Ok(Some(preview))` for non-blank `MessagePosted`, `Ok(None)` for non-message / blank rows,
/// and `Err(())` for invalid JSON lines.
pub(super) fn preview_from_raw(line: &str) -> Result<Option<String>, ()> {
    let s = line.trim();
    if !s.starts_with('{') || !s.ends_with('}') {
        return Err(());
    }
    // O(1) skip for standard compact non-MessagePosted log lines (e.g. giant ActivityLogged tool results).
    if let Some(rest) = s.strip_prefix("{\"$\":\"") {
        if let Some(end) = rest.as_bytes().iter().take(40).position(|&b| b == b'"') {
            let tag = &rest[..end];
            if !tag.is_empty() && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && tag != "MessagePosted" {
                return Ok(None);
            }
        }
    }
    if let Ok(ev) = serde_json::from_str::<PreviewEv<'_>>(s) {
        if ev.t != "MessagePosted" {
            return Ok(None);
        }
        return Ok(preview_from_msg(ev.role.as_deref().unwrap_or(""), ev.text.as_deref().unwrap_or("")));
    }
    let v: Value = serde_json::from_str(s).map_err(|_| ())?;
    if v["$"].as_str().unwrap_or("") != "MessagePosted" {
        return Ok(None);
    }
    Ok(preview_from_msg(
        v.get("role").and_then(Value::as_str).unwrap_or(""),
        v.get("text").and_then(Value::as_str).unwrap_or(""),
    ))
}
