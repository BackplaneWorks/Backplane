//! Mailroom push notification cards (`entry.push`): turns structured mailroom tells (from `gate::tell_flush`
//! on `MessagePosted.push` -> `Row.akind = "push{...}"`) and legacy/unstructured `tell:` messages into a uniform,
//! scannable push-notification payload for GPUI, Web, iOS and Android.
//!
//! Pure: no IO, no globals. Clients render `entry.push` as one card (or a burst card when `items.len() > 1`)
//! while keeping regular conversational replies plain. A tell is Markdown: every word a card shows is worked out here
//! (present/pushtext.rs), so no client shows a raw `**`, a backtick or a `[label](address)`, and nothing is cut inside one.
use super::pushtext::{self as pt, Seg};
use serde_json::{json, Value};

/// Window in seconds within which adjacent push cards with the same ack state fold into one burst card live on screen.
pub const BURST_FOLD_SECS: u64 = 15;

/// Setting key for acknowledging a single push notification message (`SettingSet` = `"1"`).
pub fn ack_key(msg_id: &str) -> String { format!("mail.push.ack.{msg_id}") }

/// Setting key for marking all push notifications in a thread read up to a unix timestamp (seconds).
pub fn ack_all_key(thread: &str) -> String { format!("mail.push.ack_all.{thread}") }

/// Whether a push notification at `at` (seconds) is acknowledged by either its own key or `ack_all`.
pub fn is_acked(at: u64, ack_all_at: u64, has_ack: bool) -> bool {
    has_ack || (ack_all_at > 0 && at <= ack_all_at)
}

fn id_all_acked(id: &str, is_id_acked: &impl Fn(&str) -> bool) -> bool {
    let mut any = false;
    for part in id.split(',').filter(|s| !s.is_empty()) {
        any = true;
        if !is_id_acked(part) {
            return false;
        }
    }
    any
}

fn push_at_bounds(entry: &Value) -> (u64, u64) {
    let mut min_at = u64::MAX;
    let mut max_at = 0u64;
    if let Some(items) = entry.get("push").and_then(|p| p.get("items")).and_then(Value::as_array) {
        for it in items {
            let at = it["at"].as_u64().unwrap_or(0);
            if at > 0 {
                min_at = min_at.min(at);
                max_at = max_at.max(at);
            }
        }
    }
    if min_at == u64::MAX { (0, 0) } else { (min_at, max_at) }
}

/// Live burst folding: merge adjacent push-card entries that share the same ack state and arrived
/// within `window_secs` of the previous item in the burst, with zero debounce wait on emission.
/// Same-ref updates (e.g. two rapid turns on the same thread) replace the older item in place;
/// urgent (`needs_you`) items float to the top of the burst.
pub fn fold_bursts(
    entries: &mut Vec<Value>,
    ack_all_at: u64,
    is_id_acked: impl Fn(&str) -> bool,
    window_secs: u64,
) {
    if entries.len() < 2 || window_secs == 0 {
        return;
    }
    let mut out: Vec<Value> = Vec::with_capacity(entries.len());
    for entry in entries.drain(..) {
        let cur_has_push = entry.get("push").and_then(Value::as_object).is_some();
        let can_merge = if cur_has_push {
            out.last().is_some_and(|prev| {
                if prev.get("push").and_then(Value::as_object).is_none() {
                    return false;
                }
                // each answers a message of its own: one card would lose a reference
                if prev["replyTo"] != entry["replyTo"] { return false }
                let (_, prev_max) = push_at_bounds(prev);
                let (cur_min, cur_max) = push_at_bounds(&entry);
                let prev_acked = is_acked(prev_max, ack_all_at, id_all_acked(prev["id"].as_str().unwrap_or(""), &is_id_acked));
                let cur_acked = is_acked(cur_max, ack_all_at, id_all_acked(entry["id"].as_str().unwrap_or(""), &is_id_acked));
                prev_acked == cur_acked && prev_max > 0 && cur_min > 0 && cur_min.abs_diff(prev_max) <= window_secs
            })
        } else {
            false
        };
        if !can_merge {
            out.push(entry);
            continue;
        }
        let prev = out.last_mut().unwrap();
        let prev_id = prev["id"].as_str().unwrap_or("").to_string();
        let cur_id = entry["id"].as_str().unwrap_or("");
        if !cur_id.is_empty() {
            prev["id"] = json!(if prev_id.is_empty() { cur_id.to_string() } else { format!("{prev_id},{cur_id}") });
        }
        let prev_text = prev["text"].as_str().unwrap_or("").trim().to_string();
        let cur_text = entry["text"].as_str().unwrap_or("").trim().to_string();
        let parts: Vec<String> = [prev_text, cur_text].into_iter().filter(|s| !s.is_empty()).collect();
        let joined_text = match parts.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            many if many.iter().any(|s| s.contains('\n')) => many.join("\n\n---\n\n"),
            many => many.iter().map(|s| if s.starts_with("- ") { s.clone() } else { format!("- {s}") }).collect::<Vec<_>>().join("\n"),
        };
        prev["text"] = json!(joined_text);
        if let Some(st) = entry.get("stamp").filter(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
            prev["stamp"] = st.clone();
        }
        if let Some(cur_files) = entry.get("files").and_then(Value::as_array) {
            if !cur_files.is_empty() {
                let files = prev.as_object_mut().unwrap().entry("files").or_insert_with(|| json!([]));
                if let Some(arr) = files.as_array_mut() {
                    for f in cur_files {
                        if !arr.contains(f) {
                            arr.push(f.clone());
                        }
                    }
                }
            }
        }
        let cur_items = entry["push"]["items"].as_array().cloned().unwrap_or_default();
        if let Some(prev_push) = prev.get_mut("push").and_then(Value::as_object_mut) {
            let mut items = prev_push.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
            for it in cur_items {
                let r = it["ref"].as_str().unwrap_or("");
                if !r.is_empty() {
                    if let Some(slot) = items.iter_mut().find(|x| {
                        x["ref"].as_str() == Some(r) && !(x["reportStopped"] == true && it["reportStopped"] != true)
                    }) {
                        *slot = it;
                        continue;
                    }
                }
                items.push(it);
            }
            items.sort_by_key(|i| i["kind"] != "needs_you");
            let urgent = items.iter().any(|i| i["kind"] == "needs_you");
            let summary = items.first().and_then(|i| i.get("title")).cloned().unwrap_or_else(|| json!(""));
            prev_push.insert("urgent".into(), json!(urgent));
            prev_push.insert("summary".into(), summary);
            prev_push.insert("items".into(), Value::Array(items));
        }
    }
    *entries = out;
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
        let (_, at) = push_at_bounds(entry);
        let Some(push) = entry.get_mut("push").and_then(Value::as_object_mut) else { continue };
        let acked = is_acked(at, ack_all_at, id_all_acked(&id, &is_id_acked));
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
        "failed" | "error" => ("failed", "FAILED", "bad"),
        "stopped" => ("stopped", "STOPPED", "warn"),
        "blocked" => ("needs_you", "NEEDS YOU", "warn"),
        "delivery" => ("delivery", "DELIVERY", "warn"),
        _ => ("notice", "UPDATE", "dim"),
    }
}

/// A headline no longer than this is the tell's first line whole; a longer line gives its first sentence, or is cut between words.
const TITLE_SOFT: usize = 150;
const TITLE_MAX: usize = 200;
/// A folded card's body: this many characters of it, as one paragraph.
const PREVIEW_MAX: usize = 220;
const NEXT_MAX: usize = 320;

/// What a tell says, in the parts a card draws: its headline, the rest as Markdown, and its "Next: …" line (said once, out of the rest).
struct Words { title: Vec<Seg>, body: String, next: Vec<Seg> }

/// The words after a line's "Next:" (`**Next:** …`, `- Next step: …`); None for any other line.
fn next_rest(line: &str) -> Option<&str> {
    let t = pt::strip_block_prefix(line).trim_start_matches(['*', '_']);
    let low = t.to_ascii_lowercase();
    let n = ["next steps", "next step", "next up", "next"].iter().find(|w| low.starts_with(*w))?.len();
    let rest = t[n..].trim_start_matches(['*', '_']).strip_prefix(':')?;
    let rest = rest.trim_start_matches(['*', '_']).trim();
    (!rest.is_empty()).then_some(rest)
}

/// A body's lines with each link to a file reading as the file's name. Only such lines are written again; fences and the rest stay as they came.
fn tidy_body(md: &str) -> String {
    let mut fence = false;
    let lines: Vec<String> = md.lines().map(|l| {
        if pt::is_fence(l) { fence = !fence; return l.to_string() }
        if fence || !(l.contains("](file:") || l.contains("](/") || l.contains("](~/") || l.contains("](<")) { return l.to_string() }
        let t = l.trim_end(); let core = pt::strip_block_prefix(t);
        format!("{}{}", &t[..t.len() - core.len()], pt::to_md(&pt::inline(core)))
    }).collect();
    lines.join("\n").trim_matches('\n').to_string()
}

/// Whether a single line is the hub's own 20-turn launch-report suspension warning.
fn is_loop_note_line(line: &str) -> bool {
    let t = line.trim();
    let Some(rest) = t.strip_prefix("Reports from this thread stop here: it went back and forth with you ") else { return false };
    let Some((n, rest)) = rest.split_once(" times with no word from the person. thread_update {threadId: ") else { return false };
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) { return false }
    let Some(id) = rest.strip_suffix(", report: true} starts them again.") else { return false };
    !id.is_empty() && !id.chars().any(char::is_whitespace)
}

/// Split a trailing standalone launch-report suspension warning paragraph from `text`.
pub fn split_trailing_loop_note<'a>(text: &'a str) -> (&'a str, Option<&'a str>) {
    let trimmed = text.trim_end();
    if is_loop_note_line(trimmed) {
        return ("", Some(trimmed));
    }
    for sep in ["\n\n", "\r\n\r\n"] {
        if let Some((before, last)) = trimmed.rsplit_once(sep) {
            let last_trimmed = last.trim();
            if !last_trimmed.contains('\n') && is_loop_note_line(last_trimmed) {
                return (before.trim_end(), Some(last_trimmed));
            }
        }
    }
    (text, None)
}

fn words(raw: &str, report_stopped: bool) -> Words {
    let clean = raw.replace("\r\n", "\n");
    let (main, loop_warn) = if report_stopped {
        split_trailing_loop_note(&clean)
    } else {
        (clean.as_str(), None)
    };
    let mut lines: Vec<&str> = main.lines().collect();
    let mut next = Vec::new();
    let mut fence = false;
    let at = lines.iter().position(|l| { if pt::is_fence(l) { fence = !fence; return false } !fence && next_rest(l).is_some() });
    if let Some(i) = at { next = pt::clip(&pt::inline(next_rest(lines[i]).unwrap_or("")), NEXT_MAX).0; lines.remove(i); }
    if let Some(warn) = loop_warn {
        if !next.is_empty() { next.push(Seg { text: " · ".into(), ..Seg::default() }); }
        next.push(Seg { text: warn.to_string(), ..Seg::default() });
    }
    let Some(first) = lines.iter().position(|l| !l.trim().is_empty() && !pt::is_rule(l) && !pt::is_fence(l)) else {
        // a tell that is only its next step: that is the headline
        return Words { title: std::mem::take(&mut next), body: String::new(), next: Vec::new() }
    };
    let head = pt::inline(pt::strip_block_prefix(lines[first]));
    let rest = tidy_body(&lines[first + 1..].join("\n"));
    let n = pt::len(&head);
    let (title, lead) = if n <= TITLE_SOFT { (head, String::new()) }
        else if let Some(at) = pt::sentence_end(&head, 24, TITLE_SOFT) { let (h, t) = pt::split_at(&head, at); (h, pt::to_md(&t)) }
        else if n <= TITLE_MAX { (head, String::new()) }
        else { (pt::clip(&head, TITLE_SOFT).0, pt::to_md(&head)) };
    let body = [lead, rest].into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n\n");
    Words { title, body, next }
}

/// A body folded to one paragraph of `PREVIEW_MAX` characters, and whether opening the card shows more than it (it was cut, or the body has lists,
/// a table, code or more than two lines).
fn preview(body: &str) -> (String, bool) {
    let mut segs: Vec<Seg> = Vec::new();
    let (mut fence, mut lines, mut blocky) = (false, 0usize, false);
    for l in body.lines() {
        if pt::is_fence(l) { fence = !fence; blocky = true; continue }
        let t = l.trim();
        if t.is_empty() || (!fence && pt::is_rule(t)) { continue }
        lines += 1;
        let mut part = if fence { vec![Seg { text: t.to_string(), code: true, ..Seg::default() }] }
            else if t.starts_with('|') { blocky = true; pt::inline(&t.trim_matches('|').split('|').map(str::trim).collect::<Vec<_>>().join(" · ")) }
            else { let core = pt::strip_block_prefix(t); if core.len() != t.len() { blocky = true; } pt::inline(core) };
        if !segs.is_empty() { segs.push(Seg { text: " ".into(), ..Seg::default() }); }
        segs.append(&mut part);
    }
    let (cut, was_cut) = pt::clip(&segs, PREVIEW_MAX);
    (pt::to_md(&cut), was_cut || blocky || lines > 2)
}

/// A body's words with no Markdown in them, line for line (what a client that draws no Markdown shows).
fn plain_body(body: &str) -> String {
    let mut fence = false;
    body.lines().filter_map(|l| {
        if pt::is_fence(l) { fence = !fence; return None }
        if fence { return Some(l.to_string()) }
        if pt::is_rule(l) { return None }
        let t = l.trim_end(); let core = t.trim_start().trim_start_matches('#').trim_start();
        Some(format!("{}{}", &t[..t.len() - t.trim_start().len()], pt::plain(&pt::inline(core))))
    }).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// One line of Markdown as plain words: a mailroom row's subject or first line.
pub fn plain_line(s: &str) -> String { pt::plain(&pt::inline(pt::strip_block_prefix(s.lines().next().unwrap_or("")))) }

/// What a link in a tell's words is as a button: a pull request, an issue, a commit, a release, a thread. None for any other address (it stays a
/// link in the words).
fn action_label(u: &str) -> Option<String> {
    if u.starts_with("backplane://thread/") { return Some("Open thread".into()) }
    if !u.starts_with("https://github.com/") { return None }
    let short = pt::short_url(u);
    if u.contains("/pull/") && short.starts_with('#') { return Some(format!("PR {short}")) }
    if u.contains("/issues/") && short.starts_with('#') { return Some(format!("Issue {short}")) }
    (u.contains("/commit/") || u.contains("/releases/tag/")).then_some(short)
}

/// A card's buttons: what the tell is about first (its verified ref), then the pull requests, commits, releases and threads its words link, three at most.
fn links(ref_label: &str, ref_url: &str, raw: &str) -> Vec<Value> {
    let same = |a: &str, b: &str| a.trim_end_matches('/').split('#').next() == b.trim_end_matches('/').split('#').next();
    let mut out: Vec<(String, String)> = Vec::new();
    if !ref_label.is_empty() && !ref_url.is_empty() { out.push((ref_label.to_string(), ref_url.to_string())); }
    let mut fence = false;
    for l in raw.lines() {
        if pt::is_fence(l) { fence = !fence; continue }
        if fence { continue }
        for s in pt::inline(l) {
            if s.href.is_empty() || out.len() >= 3 || out.iter().any(|(_, u)| same(u, &s.href)) { continue }
            if let Some(label) = action_label(&s.href) { if !out.iter().any(|(l, _)| *l == label) { out.push((label, s.href)); } }
        }
    }
    out.into_iter().map(|(label, url)| json!({"label": label, "url": url})).collect()
}

/// One item as the clients draw it, from what was stored of it (`meta`: kind, at, source, ref, refLabel, refUrl) and its own words (`raw`).
/// `title`, `body` and `next` are plain words (a one-line row, a client that draws no Markdown); `titleMd`, `bodyMd`, `previewMd` and `nextMd` are
/// the same as Markdown every mark of which is closed. `previewMd` is there only when the body folds.
fn shown_item(meta: &Value, raw: &str, at: u64) -> Value {
    let (kind, badge, tone) = kind_meta(meta["kind"].as_str().unwrap_or("notice"));
    let report_stopped = meta["reportStopped"] == true;
    let w = words(raw, report_stopped);
    let mut item = json!({
        "kind": kind, "badge": badge, "tone": tone, "at": meta["at"].as_u64().unwrap_or(at),
        "title": pt::plain(&w.title), "titleMd": pt::to_md(&w.title),
        "body": plain_body(&w.body), "bodyMd": w.body,
    });
    if report_stopped { item["reportStopped"] = json!(true); }
    for k in ["source", "ref", "refLabel", "refUrl"] { if let Some(v) = meta[k].as_str().filter(|v| !v.is_empty()) { item[k] = json!(v); } }
    // Preserve routing separately from the human-readable source (often just a repo name).
    for (key, aliases) in [("threadId", ["threadId", "thread_id", "thread"]), ("projectId", ["projectId", "project_id", "project"])] {
        if let Some(id) = aliases.iter().find_map(|k| meta[*k].as_str().filter(|id| !id.is_empty())) {
            item[key] = json!(id);
        }
    }
    if !w.body.is_empty() { let (pv, more) = preview(&w.body); if more { item["previewMd"] = json!(pv); } }
    let checks = extract_checks(raw);
    if !checks.is_empty() { item["checks"] = json!(checks); }
    if !w.next.is_empty() { item["next"] = json!(pt::plain(&w.next)); item["nextMd"] = json!(pt::to_md(&w.next)); }
    let mut ls = links(meta["refLabel"].as_str().unwrap_or(""), meta["refUrl"].as_str().unwrap_or(""), raw);
    if ls.len() < 3 {
        if let Some(th_id) = meta["thread"].as_str().filter(|s| !s.is_empty()) {
            let th_url = format!("backplane://thread/{th_id}");
            if !ls.iter().any(|l| l["url"].as_str() == Some(th_url.as_str()) || l["label"].as_str() == Some("Open thread")) {
                ls.push(json!({"label": "Open thread", "url": th_url}));
            }
        }
    }
    if !ls.is_empty() { item["links"] = json!(ls); }
    item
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

/// Build the structured `"push"` payload persisted on `MessagePosted` when `gate::tell_flush` flushes a batch: what each tell is (its kind, its
/// verified ref and where that goes) and its own words whole. What a card shows of the words is worked out when it is drawn (`card`).
pub fn from_batch(
    xs: &[Value],
    thread_title: impl Fn(&str) -> String,
    now: u64,
) -> Value {
    let mut items = Vec::with_capacity(xs.len());
    let mut urgent = false;
    for raw in xs {
        let (kind, badge, tone) = kind_meta(raw["kind"].as_str().unwrap_or("notice"));
        if kind == "needs_you" { urgent = true; }
        let text = raw["text"].as_str().unwrap_or("").trim();
        let rkey = raw["ref"].as_str().unwrap_or("");
        let th_id = rkey.strip_prefix("thread:").or_else(|| raw["thread"].as_str()).unwrap_or("");
        let th_title = if th_id.is_empty() { String::new() } else { thread_title(th_id) };
        let (ref_label, ref_url, source) = ref_info(rkey, text, &th_title);
        let mut item = json!({"kind": kind, "badge": badge, "tone": tone, "text": text, "at": raw["at"].as_u64().unwrap_or(now)});
        if !source.is_empty() { item["source"] = json!(source); }
        if !rkey.is_empty() { item["ref"] = json!(rkey); }
        if !ref_label.is_empty() { item["refLabel"] = json!(ref_label); }
        if !ref_url.is_empty() { item["refUrl"] = json!(ref_url); }
        if !th_id.is_empty() && !rkey.starts_with("thread:") { item["thread"] = json!(th_id); }
        if raw["reportStopped"] == true { item["reportStopped"] = json!(true); }
        // A verified tell can name the owner without adding another action to the card.
        for key in ["projectId", "threadId"] {
            if let Some(id) = raw[key].as_str().filter(|id| !id.is_empty()) { item[key] = json!(id); }
        }
        items.push(item);
    }
    let summary = items
        .first()
        .and_then(|i| i["text"].as_str().map(|t| pt::plain(&words(t, i["reportStopped"] == true).title)))
        .unwrap_or_default();
    json!({
        "v": 2,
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

/// A push card as the clients draw it: from a persisted `"push{...}"` object or, for a legacy `tell:` message, from its text.
/// Returns `None` for ordinary conversational assistant messages (non-`tell:` with no `"push"` metadata).
/// The words always come from the tell itself: a stored item's `text`, or (an item an older hub stored with a headline it had cut at 140
/// characters, in the middle of a `**` or a link) its share of the message's text, so those cards read whole too.
pub fn card(id: &str, akind: &str, text: &str, at: u64) -> Option<Value> {
    // Cards render a summary without reply images. Burst folding also replaces the
    // message id that authorizes message.image. Keep pictured tells as standalone replies.
    if (super::thread::told_row(id) || akind.starts_with("push")) && crate::files::mimg::may(text)
        && !crate::files::mimg::paths_for_present(text).is_empty() { return None }
    let stored = akind.strip_prefix("push").and_then(|raw| serde_json::from_str::<Value>(raw).ok()).filter(|v| v["items"].as_array().is_some_and(|a| !a.is_empty()));
    let items: Vec<Value> = if let Some(v) = &stored {
        let its = v["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let chunks = if its.len() == 1 { vec![text.trim().to_string()] } else { split_legacy_chunks(text) };
        its.iter().enumerate().map(|(i, it)| {
            let raw = match it["text"].as_str() {
                Some(t) => t.to_string(),
                None if chunks.len() == its.len() && !chunks[i].is_empty() => chunks[i].clone(),
                None => [it["title"].as_str().unwrap_or(""), it["body"].as_str().unwrap_or("")].into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n"),
            };
            shown_item(it, &raw, at)
        }).collect()
    } else {
        if !super::thread::told_row(id) { return None }
        let chunks = split_legacy_chunks(text);
        if chunks.is_empty() { return None }
        chunks.iter().map(|chunk| {
            let (ref_label, ref_url, source) = ref_info("", chunk, "");
            shown_item(&json!({"kind": infer_kind(id, chunk), "source": source, "refLabel": ref_label, "refUrl": ref_url}), chunk, at)
        }).collect()
    };
    let urgent = items.iter().any(|i| i["kind"] == "needs_you");
    let summary = items[0]["title"].clone();
    Some(json!({"v": 2, "urgent": urgent, "summary": summary, "items": items}))
}

/// The same local and mirrored projects and copy-to-owner map as the sidebar.
pub struct Projects<'a> {
    pub local: &'a crate::state::State,
    pub far: &'a [(String, &'a crate::state::State)],
    pub joined: &'a std::collections::HashMap<String, String>,
}

/// Keep the lookup alongside the result so the timeline cache can also notice
/// renames, moves, a changed badge or a previously missing mirror coming online.
pub struct ProjectWatch {
    thread: Option<String>,
    project: Option<String>,
    shown: Option<ProjectMark>,
}

impl ProjectWatch {
    pub fn same_target(&self, other: &Self) -> bool {
        self.thread == other.thread && self.project == other.project
    }
}

#[derive(PartialEq, serde::Serialize)]
struct ProjectMark {
    id: String,
    title: String,
    icon: &'static str,
    css: &'static str,
}

impl Projects<'_> {
    fn states(&self) -> impl Iterator<Item = &crate::state::State> {
        std::iter::once(self.local).chain(self.far.iter().map(|(_, st)| *st))
    }

    fn resolve_ref<'a>(&'a self, thread: Option<&str>, project: Option<&'a str>) -> Option<(&'a crate::state::State, &'a str, &'a crate::state::Project)> {
        let current = thread.and_then(|id| self.states().find_map(|st| st.threads.get(id)));
        current.map(|t| t.project.as_str()).into_iter().chain(project).find_map(|id| {
            let id = self.joined.get(id).map_or(id, String::as_str);
            self.states().find_map(|st| st.projects.get(id).filter(|p| !p.title.trim().is_empty()).map(|p| (st, id, p)))
        })
    }

    fn badge_of<'a>(st: &'a crate::state::State, id: &str, title: &str) -> (&'static str, &'static str) {
        let mut buf = String::with_capacity(16 + id.len());
        let mut get = |k: &str| -> &'a str {
            buf.clear();
            buf.push_str("project.");
            buf.push_str(k);
            buf.push('.');
            buf.push_str(id);
            st.settings.get(&buf).map_or("", String::as_str)
        };
        let pick = get("pick");
        let color = super::badge::color_eff(get("color"), pick, id);
        let icon = super::badge::icon_eff(get("icon"), pick, title);
        (icon, super::badge::css_of(color))
    }

    fn resolve(&self, thread: Option<&str>, project: Option<&str>) -> Option<ProjectMark> {
        let (st, id, p) = self.resolve_ref(thread, project)?;
        let (icon, css) = Self::badge_of(st, id, &p.title);
        Some(ProjectMark { id: id.to_owned(), title: p.title.clone(), icon, css })
    }

    pub fn unchanged(&self, w: &ProjectWatch) -> bool {
        match (self.resolve_ref(w.thread.as_deref(), w.project.as_deref()), &w.shown) {
            (None, None) => true,
            (Some((st, id, p)), Some(shown)) => {
                if shown.id != id || shown.title != p.title { return false }
                let (icon, css) = Self::badge_of(st, id, &p.title);
                shown.icon == icon && shown.css == css
            }
            _ => false,
        }
    }

    /// Each item can have a different owner. A legacy tell can have only a deep link.
    pub fn enrich(&self, push: &mut Value, mut watch: impl FnMut(ProjectWatch)) {
        let Some(items) = push["items"].as_array_mut() else { return };
        for item in items {
            let key = item["ref"].as_str().unwrap_or("");
            let project = item["projectId"].as_str();
            let thread = key.strip_prefix("thread:")
                .or_else(|| item["threadId"].as_str())
                .or_else(|| {
                    let ask = key.strip_prefix("ask:")?;
                    self.states().find_map(|st| st.asks.get(ask)).map(|a| a.0.as_str())
                })
                .or_else(|| {
                    if project.is_some() { return None }
                    let mut ids = item["refUrl"].as_str().into_iter()
                        .chain(item["links"].as_array().into_iter().flatten().filter_map(|l| l["url"].as_str()))
                        .filter_map(|url| url.strip_prefix("backplane://thread/")?.split(['?', '#', '/']).next());
                    let first = ids.next()?;
                    ids.all(|id| id == first).then_some(first)
                });
            if thread.is_none() && project.is_none() { continue }
            let shown = self.resolve(thread, project);
            let lookup = ProjectWatch { thread: thread.map(str::to_owned), project: project.map(str::to_owned), shown };
            if let Some(p) = &lookup.shown { item["project"] = json!(p); }
            watch(lookup);
        }
    }
}

/// The desktop draws a card's Markdown from the hub's own blocks (`blocks`: present/thread.rs `md_blocks`), as it draws a reply: each `…Md` of an
/// item beside its `…Blocks`.
pub fn with_blocks(push: &mut Value, blocks: &dyn Fn(&str) -> Vec<Value>) {
    let Some(items) = push.get_mut("items").and_then(Value::as_array_mut) else { return };
    for it in items {
        for (md, key) in BLOCK_KEYS {
            if let Some(b) = it[md].as_str().filter(|s| !s.trim().is_empty()).map(blocks) { it[key] = json!(b); }
        }
    }
}
/// An item's Markdown fields and the blocks `with_blocks` puts beside them.
pub const BLOCK_KEYS: [(&str, &str); 4] = [("titleMd", "titleBlocks"), ("previewMd", "previewBlocks"), ("bodyMd", "bodyBlocks"), ("nextMd", "nextBlocks")];

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn fold_bursts_preserves_report_stopped_item_and_blocks_unverified_loop_note_promotion() {
        let warn = "Reports from this thread stop here: it went back and forth with you 20 times with no word from the person. thread_update {threadId: t-1, report: true} starts them again.";
        let stopped_text = format!("Worker finished.\nDetails.\n\n{warn}");
        let p_warn = from_batch(
            &[json!({"kind":"needs_you","ref":"thread:t-1","text":stopped_text,"at":100,"reportStopped":true})],
            |_| "Worker".into(),
            100,
        );
        let p_follow = from_batch(
            &[json!({"kind":"completed","ref":"thread:t-1","text":"Follow-up status.","at":105})],
            |_| "Worker".into(),
            105,
        );
        let c1 = card("tell:1", &format!("push{p_warn}"), &stopped_text, 100).unwrap();
        let c2 = card("tell:2", &format!("push{p_follow}"), "Follow-up status.", 105).unwrap();
        assert_eq!(c1["items"][0]["reportStopped"], true);
        assert!(c1["items"][0]["next"].as_str().unwrap_or("").contains(&warn));

        let mut entries = vec![
            json!({"id":"tell:1","kind":"assistant","text":stopped_text,"push":c1}),
            json!({"id":"tell:2","kind":"assistant","text":"Follow-up status.","push":c2}),
        ];
        fold_bursts(&mut entries, 0, |_| false, BURST_FOLD_SECS);
        assert_eq!(entries.len(), 1);
        let items = entries[0]["push"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 2, "same-ref follow-up must not overwrite reportStopped warning: {items:?}");
        assert_eq!(items[0]["kind"], "needs_you");
        assert!(items[0]["next"].as_str().unwrap_or("").contains(&warn));
        assert_eq!(items[1]["title"], "Follow-up status.");

        // Unverified (non-reportStopped) push text with matching suffix must NOT be promoted into `next`.
        let spoof_text = format!("Spoofed completion.\n\n{warn}");
        let p_spoof = from_batch(
            &[json!({"kind":"completed","ref":"thread:t-1","text":spoof_text,"at":110})],
            |_| "Worker".into(),
            110,
        );
        let c_spoof = card("tell:3", &format!("push{p_spoof}"), &spoof_text, 110).unwrap();
        assert!(c_spoof["items"][0].get("next").is_none(), "unverified suffix must not promote into next: {c_spoof}");
    }
}
