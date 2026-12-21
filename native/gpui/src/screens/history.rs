//! The rows of a thread held beyond the hub's newest page. The hub draws at most one page of a thread at a time and a view stays on the page
//! it asked for, so the window keeps what it has read here: `merge` lays each new picture of the newest page over the rows held, `splice` lays a
//! page read for history into them, and `changed` says which rows the timeline's list must measure again. Pages overlap by half, so a page finds
//! its place by the rows it shares. Pure: no window, no hub.
use serde::Deserialize;
use serde_json::Value;
use std::{collections::{HashMap, HashSet}, ops::Range};

#[path = "../../../activity.rs"]
mod activity;

/// Adjacent blocks are separate anchors for history overlap, but one disclosure
/// for the reader. Only children of the open run may intervene.
pub(crate) fn activity_blocks(rows: &[Value]) -> impl Iterator<Item = &Value> {
    rows.iter().take_while(|r| r["run"].is_string() || r["activity"].is_object())
        .filter(|r| r["kind"] == "fold")
}

// Match the phones and Web. Estimate wrapping without measuring offscreen
// rows in the virtual list. Stop once the eight-line threshold is reached.
fn detail_lines(text: &str) -> usize {
    text.split('\n').take(8).map(|line| line.chars().take(512).count().max(1).div_ceil(64)).sum()
}

pub(crate) fn long_detail(text: &str) -> bool { detail_lines(text) >= 8 }

fn activity_start(rows: &[Value], mut i: usize) -> usize {
    while i > 0 && (rows[i-1]["run"].is_string() || rows[i-1]["activity"].is_object()) { i -= 1; }
    i
}

/// Only the final child draws a footer. Use the visible header's value so
/// clicking it refreshes every page of the same disclosure.
pub(crate) fn activity_footer(rows: &[Value], i: usize) -> Option<&Value> {
    if !rows[i]["run"].is_string() || rows.get(i+1).is_some_and(|r| r["run"].is_string() || r["activity"].is_object()) {
        return None;
    }
    let mut start = activity_start(rows, i);
    // Interior (single-page) folds have no activity summary.
    if rows[start]["run"].is_string() { start = start.checked_sub(1)?; }
    let head = &rows[start];
    if head["kind"] != "fold" || head["open"] != true { return None; }
    let mut lines = 0;
    for (n, row) in rows[start+1..=i].iter().filter(|r| r["run"].is_string()).enumerate() {
        // A thought has its own disclosure. Running and subagent calls are clipped.
        lines += if row["folds"] == true || row["now"] == true || row["sub"].as_str().is_some_and(|s| !s.is_empty()) {
            1
        } else { detail_lines(row["text"].as_str().unwrap_or_default()) };
        if n >= 4 || lines >= 8 { return Some(head); }
    }
    None
}

/// None for a continuation. Leave old hubs' ordinary headers alone.
pub(crate) fn activity_header(rows: &[Value], i: usize) -> Option<String> {
    let head = &rows[i];
    if head["activity"].is_object() {
        if i > 0 && (rows[i-1]["run"].is_string() || rows[i-1]["activity"].is_object()) { return None }
        let mut blocks = activity_blocks(&rows[i..]).peekable();
        blocks.next();
        if blocks.peek().is_some() {
            let Ok(mut total) = activity::Summary::deserialize(&head["activity"]) else { return Some(head["text"].as_str().unwrap_or_default().to_owned()) };
            for block in blocks {
                let Ok(part) = activity::Summary::deserialize(&block["activity"]) else { continue };
                total.thinking |= part.thinking;
                total.calls += part.calls;
                total.steps += part.steps;
                total.steers += part.steers;
                total.running = part.running;
                for name in part.names { total.name(name); }
            }
            return Some(total.label())
        }
    }
    Some(head["text"].as_str().unwrap_or_default().to_owned())
}

/// The most rows held for one thread. The list draws only what is on screen, so this bounds memory, not frame time.
pub const MAX_ROWS: usize = 8192;
/// While the reader's top row is within this many rows of the first one held, a page that lands asks for the next at once (glue.rs `older_landed`).
pub const RUNWAY_ROWS: usize = 40;
/// Delay before showing the subtle non-blocking "Loading earlier…" indicator while an automatic fetch is in flight.
pub const SLOW_PAGING_MS: u64 = 350;
/// Where a row read for history remembers its page, so a fold opened in it can be read again. Not the hub's: `changed` ignores it.
pub const PAGE_KEY: &str = "historyPage";

/// Paged rows are local, separate from delta bases. Keep their raw text
/// searchable and defer the expanded Markdown tree to visible rows.
/// The prefix identifies where to put back a duplicate paragraph string.
/// Ordinary arrays are still accepted from live pictures and older hubs.
pub(crate) fn stamp(row: &mut Value, cursor: String) {
    row[PAGE_KEY] = Value::String(cursor);
    let Some(text) = row["text"].as_str() else { return };
    let Some(blocks) = row["blocks"].as_array().filter(|b| !b.is_empty()) else { return };
    let repeated = if !text.is_empty() && blocks[0]["text"] == text { 't' }
        else if !text.is_empty() && blocks[0]["kids"][0]["text"] == text { 'k' }
        else { 'a' };
    let data = &mut row["blocks"];
    match repeated {
        't' => data[0]["text"] = Value::Null,
        'k' => data[0]["kids"][0]["text"] = Value::Null,
        _ => {}
    }
    let mut bytes = vec![repeated as u8];
    // serde_json::Value has string keys and a Vec writer cannot fail.
    serde_json::to_writer(&mut bytes, data).expect("serialize history blocks");
    *data = Value::String(String::from_utf8(bytes).unwrap());
}

pub(crate) fn expanded_blocks(row: &Value) -> Option<Value> {
    row.get(PAGE_KEY)?;
    let packed = row["blocks"].as_str()?;
    let mut blocks: Value = serde_json::from_str(packed.get(1..)?).ok()?;
    match packed.as_bytes().first()? {
        b't' => *blocks.get_mut(0)?.get_mut("text")? = row["text"].clone(),
        b'k' => *blocks.get_mut(0)?.get_mut("kids")?.get_mut(0)?.get_mut("text")? = row["text"].clone(),
        b'a' => {}
        _ => return None,
    }
    Some(blocks)
}

pub(crate) fn begin_return<T: Clone>(read: &mut HashSet<String>, offset: Option<&T>) -> Option<T> {
    read.clear();
    offset.cloned()
}

/// Keep the newest page for instant paint on return. The last removed row names the
/// first page to request again. Only discard a contiguous prefix with known cursors.
/// The reader's row id lives separately in offsets and drives timeline_seek on return.
pub(crate) fn release_pages(thread: &mut Value) {
    let Some(rows) = thread.get_mut("entries").and_then(Value::as_array_mut) else { return };
    let n = rows.iter().take_while(|r| r[PAGE_KEY].as_str().is_some_and(|s| !s.is_empty())).count();
    if n == 0 || n == rows.len() { return }
    let cursor = rows[n-1][PAGE_KEY].take();
    *rows = rows.split_off(n);
    thread["historyOlder"] = cursor;
}

/// Snapshot of the reader's exact viewport anchor before a splice or merge.
/// Captures the top visible row's id and pixel offset plus up to 4 subsequent stable anchor rows,
/// so even if the top row is a cut fold (`fold:7`) replaced by a merged fold (`fold:1`) on prepend,
/// the viewport stays pinned to the exact same visual position with zero jump.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollAnchor {
    pub was_following: bool,
    pub item_ix: usize,
    pub offset_in_item: f32,
    pub anchors: Vec<(String, usize)>,
    run: Option<String>,
    expanded_thought: bool,
}

/// Capture the reader's visual anchor from `rows` at `(item_ix, offset_in_item)`.
pub fn capture_anchor(rows: &[Value], item_ix: usize, offset_in_item: f32) -> ScrollAnchor {
    if item_ix >= rows.len() {
        return ScrollAnchor { was_following: true, item_ix, offset_in_item: 0.0, anchors: Vec::new(), run: None, expanded_thought: false };
    }
    let mut anchors = Vec::with_capacity(5);
    if let Some(first) = rows[item_ix]["id"].as_str().filter(|s| !s.is_empty()) {
        anchors.push((first.to_string(), 0));
    }
    for (delta, row) in rows[item_ix..].iter().enumerate().skip(1) {
        if anchors.len() >= 5 { break; }
        if anchor(row) {
            anchors.push((id(row).to_string(), delta));
        }
    }
    let top = &rows[item_ix];
    ScrollAnchor { was_following: false, item_ix, offset_in_item, anchors,
        run: top["run"].as_str().map(|id| format!("fold:{id}")),
        expanded_thought: top["folds"] == true && top["open"] == true }
}

/// After `ListState::splice(old_range, new_count)` has run, compute whether an explicit `scroll_to`
/// correction is needed to preserve the exact visual anchor in `new_rows`.
/// Returns `None` when the list should stay as-is (following bottom, or GPUI's `splice` already shifted
/// `item_ix` to the exact same anchor row with its original `offset_in_item`).
pub fn resolve_anchor(anchor: &ScrollAnchor, old_range: &Range<usize>, new_count: usize, new_rows: &[Value]) -> Option<(usize, f32)> {
    if anchor.was_following || anchor.anchors.is_empty() || new_rows.is_empty() {
        return None;
    }
    let primary_id = &anchor.anchors[0].0;
    if !old_range.contains(&anchor.item_ix) {
        let shifted = if old_range.end <= anchor.item_ix {
            anchor.item_ix.saturating_sub(old_range.end - old_range.start) + new_count
        } else {
            anchor.item_ix
        };
        if new_rows.get(shifted).and_then(|r| r["id"].as_str()) == Some(primary_id.as_str()) {
            return None;
        }
    }
    // Primary anchor survived (e.g. inside overlapped splice range): restore exact item + pixel offset.
    if let Some(ix) = new_rows.iter().position(|r| r["id"].as_str() == Some(primary_id.as_str())) {
        // A tall thought can shrink to a single line under the viewport.
        let closed = anchor.expanded_thought && new_rows[ix]["open"] == false;
        return Some((ix, if closed { 0. } else { anchor.offset_in_item }));
    }
    // A collapse can remove every fallback row. Pin the surviving summary,
    // walking back over any hidden continuation headers from older pages.
    if let Some(run) = &anchor.run {
        if let Some(ix) = new_rows.iter().position(|r| id(r) == run && r["open"] == false) {
            return Some((activity_start(new_rows, ix), 0.));
        }
    }
    // Primary row was replaced (e.g. a cut fold merged into a full fold): anchor via first surviving row below it.
    for (fb_id, delta) in anchor.anchors.iter().skip(1) {
        if let Some(fb_ix) = new_rows.iter().position(|r| r["id"].as_str() == Some(fb_id.as_str())) {
            return Some((fb_ix.saturating_sub(*delta), 0.0));
        }
    }
    None
}

/// Decide whether to proactively prefetch the next older history page.
/// - While `seeking` (restoring a deep thread position): always prefetch.
/// - While following the bottom (`top_ix >= item_count`): GPUI's `ListState` only measures the
///   viewport plus `LIST_OVERDRAW` (640 px), so `max` stays ~640 px regardless of how many unmeasured
///   rows sit above. Only prime 1 page when `item_count < 16 && max < runway_px` (e.g. an initial page
///   of folded tool runs that doesn't even fill a screen); never dump history on initial thread open.
/// - While scrolled up (`top_ix < item_count`): prefetch whenever within `RUNWAY_ROWS` of the top of
///   loaded history, OR within `runway_px` pixels when near the measured top (avoiding spurious fetches
///   when hundreds of unmeasured rows still sit above the viewport).
pub fn should_prefetch_older(top_ix: usize, item_count: usize, y: f32, max: f32, seeking: bool, runway_px: f32) -> bool {
    if seeking { return true; }
    if item_count == 0 { return false; }
    if top_ix >= item_count {
        return item_count < 16 && max < runway_px;
    }
    top_ix < RUNWAY_ROWS || (top_ix < RUNWAY_ROWS * 2 && y.min(max) < runway_px)
}

fn id(row: &Value) -> &str { row["id"].as_str().unwrap_or("") }

/// An older hub can still send a temporary reply beside the Working row.
/// Filter the displayed picture without changing the base for wire deltas.
pub fn visible_row(row: &Value) -> bool {
    !id(row).starts_with("@stream:") && !(row["kind"] == "assistant" && row["streaming"] == true)
}

/// A row that names a place in the thread. The hub's live rows (`@working:<thread>`, `@stream:<thread>`) keep one id whatever the thread
/// has become, so they say nothing about where a page sits: a picture of the newest page found its place at the "Working" row of an old
/// stretch, every newer row above that row in the picture went as a "cut head", and Bub's thread stayed at 01:47 for hours (Nov 11).
fn anchor(row: &Value) -> bool { let i = id(row); !i.is_empty() && !i.starts_with('@') }
/// The first row of `page` that `rows` also holds: (its index in `rows`, its index in `page`). Live rows are no anchor.
fn first_shared(rows: &[Value], page: &[Value]) -> Option<(usize, usize)> {
    let at: HashMap<&str, usize> = rows.iter().enumerate().filter(|(_, r)| anchor(r)).map(|(i, r)| (id(r), i)).collect();
    page.iter().enumerate().filter(|(_, r)| anchor(r)).find_map(|(j, r)| at.get(id(r)).map(|i| (*i, j)))
}
/// The most rows at the top of a newest page that may be missing from the rows held and still be only the cut head of a run held whole
/// (a fold's id changes with where the page cuts it). More, and the rows held are not the stretch just above the page: they are not merged.
pub const CUT_HEAD: usize = 2;

/// How far up the rows held a picture of the newest page may find its place: the newest page sits at the end of what is held, so a row it
/// shares further up (a run's fold id seen again, a row an older page brought back above) is not where it starts. Matching it there cut every
/// row read for history away, the list asked for those pages again, the next picture cut them again: the thread flashed between its newest
/// page and its history many times a second (Nov 10, both recordings of opening Bub).
pub fn tail_from(rows: &[Value], fresh: &[Value]) -> usize {
    // Closing a large drawer can shrink a whole page to two rows. Its open
    // children must not push the fold header out of the overlap search.
    let mut budget = fresh.len() * 2 + 16;
    for (i, row) in rows.iter().enumerate().rev() {
        if !row["run"].is_string() {
            budget -= 1;
            if budget == 0 { return i }
        }
    }
    0
}
/// The first row of `fresh` that the tail of `rows` (from `tail_from`) also holds: (its index in `rows`, its index in `fresh`).
/// None too when the page's first shared row comes after more than CUT_HEAD rows the tail does not hold: merging there would drop them.
fn first_shared_tail(rows: &[Value], fresh: &[Value]) -> Option<(usize, usize)> {
    let from = tail_from(rows, fresh);
    first_shared(&rows[from..], fresh).map(|(i, j)| (i + from, j)).filter(|(_, j)| *j <= CUT_HEAD)
}
/// Where a picture of the newest page starts in the rows held (None: it shares nothing with them).
pub fn merge_point(rows: &[Value], fresh: &[Value]) -> Option<usize> { first_shared_tail(rows, fresh).map(|(i, _)| i) }

/// A new picture of the newest page over the rows held: the rows above it stay, and from the first row they share the picture is the truth, so a
/// reply that ended, a run that shut or a row the hub took away goes with it. The page's rows before that first shared row are only the cut head of
/// a run the rows held have whole. Shares nothing: the thread moved on by more than a page, and the picture stands alone.
pub fn merge(mut rows: Vec<Value>, fresh: Vec<Value>) -> Vec<Value> {
    match first_shared_tail(&rows, &fresh) {
        Some((i, j)) => { rows.truncate(i); rows.retain(anchor); rows.extend(fresh.into_iter().skip(j)); rows }
        None => fresh,
    }
}

/// The rows held without the message the hub just deleted (screens/msgdel.rs), and where it was: a row read for history sits above the hub's newest page,
/// so no later picture would take it away. None: it was not held (the next picture has it gone anyway).
pub fn without(mut rows: Vec<Value>, gone: &str) -> (Vec<Value>, Option<usize>) {
    match rows.iter().position(|r| anchor(r) && id(r) == gone) { Some(i) => { rows.remove(i); (rows, Some(i)) } None => (rows, None) }
}

/// A history page's own rows: the hub ends every page with the thread's live rows (`@stream:`, `@working:`) while a turn runs, older pages too.
/// Those belong to the newest page the rows held already end with; matched as shared rows they made a page replace every row held from its
/// first shared row to the end, so two pages in, the newest rows were gone, the next picture shared nothing and the list started over, reading
/// the same two pages again and again (Nov 12, after a restart resumed every thread's turn: Bub's chat stuck at its last dozen rows).
fn page_rows(rows: &[Value], mut page: Vec<Value>) -> Vec<Value> {
    page.retain(anchor);
    // A run at the older page's boundary may end mid-fold. Its ID names the
    // first tool, so the same closed fold on the newer page covers at least
    // that much. Keep its label and live flag without parsing localized text.
    if let Some(edge) = page.last_mut().filter(|e| e["kind"] == "fold" && e["open"] == false) {
        if let Some(held) = rows.iter().find(|r| id(r) == id(edge) && r["kind"] == "fold" && r["open"] == false) {
            edge.clone_from(held);
        }
    }
    page
}
/// A page read for history laid into the rows held. Rows it shares are replaced by the page's, its rows above them go on top, and the rows held below
/// the last row it shares stay. A top row held before the first shared one is the cut head of a run the older page has whole. A page with nothing
/// shared sits above everything: it is the page just older than the rows held.
pub fn splice(rows: Vec<Value>, page: Vec<Value>) -> Vec<Value> {
    let page = page_rows(&rows, page);
    let Some((first, j)) = first_shared(&rows, &page) else { return page.into_iter().chain(rows).collect() };
    let (keep_top, last, last_in_page) = splice_plan(&rows, &page, first, j);
    let tail = rows[last + 1..].to_vec();
    let mut out: Vec<Value> = rows[..keep_top].to_vec();
    out.extend(page.into_iter().take(last_in_page + 1));
    out.extend(tail);
    out
}
/// Where a page goes: the rows held kept on top (`..keep_top`), the last held row it replaces (`last`), and its own last row that goes in (`last_in_page`).
fn splice_plan(rows: &[Value], page: &[Value], first: usize, j: usize) -> (usize, usize, usize) {
    let shared: HashSet<&str> = rows.iter().map(id).collect();
    let last_in_page = page.iter().rposition(|r| shared.contains(id(r))).unwrap_or(j);
    let last = rows.iter().rposition(|r| id(r) == id(&page[last_in_page])).unwrap_or(first);
    // In a page ending at a fold, its header can be the final shared
    // anchor. Its children are part of the replacement in both directions.
    // Otherwise the refreshed header opens without any rows, or shuts but
    // leaves the old children in the list.
    let through_children = |entries: &[Value], index: usize| {
        let Some(run) = id(&entries[index]).strip_prefix("fold:") else { return index };
        index + entries[index + 1..].iter().take_while(|e| e["run"].as_str() == Some(run)).count()
    };
    (if j > 0 && first <= 1 { 0 } else { first }, through_children(rows, last), through_children(page, last_in_page))
}
/// `splice` and what it changed (as `changed(&rows, &spliced, 0)` says), without copying the rows held: they are moved, and only the stretch the
/// page replaces is compared. A long thread read far back holds thousands of rows; each page that lands used to copy and compare all of them.
pub fn splice_changed(mut rows: Vec<Value>, page: Vec<Value>) -> (Vec<Value>, Range<usize>, Range<usize>) {
    let page = page_rows(&rows, page);
    let Some((first, j)) = first_shared(&rows, &page) else {
        let (n, held) = (page.len(), rows.len());
        let (a, b) = if n == 0 { (held..held, held..held) } else { (0..0, 0..n) };
        return (page.into_iter().chain(rows).collect(), a, b);
    };
    let (keep_top, last, last_in_page) = splice_plan(&rows, &page, first, j);
    if last + 1 < keep_top { let spliced = splice(rows.clone(), page); let (a, b) = changed(&rows, &spliced, 0); return (spliced, a, b); } // (no such page from the hub)
    let (a, b) = changed(&rows[keep_top..=last], &page[..=last_in_page], 0);
    let tail = rows.split_off(last + 1); rows.truncate(keep_top);
    rows.extend(page.into_iter().take(last_in_page + 1)); rows.extend(tail);
    (rows, a.start + keep_top..a.end + keep_top, b.start + keep_top..b.end + keep_top)
}

/// `merge` plus the exact changed slice `(old_range, new_range)` (relative to `rows`) and any newly-arrived entry ids
/// in the merged tail, without cloning `rows[i..]` or scanning `0..i` on every streaming tick.
/// Returns `Err(fresh)` when `fresh` shares no anchor with the tail of `rows`.
pub fn merge_changed(mut rows: Vec<Value>, fresh: Vec<Value>) -> Result<(Vec<Value>, usize, Range<usize>, Range<usize>, Vec<String>), Vec<Value>> {
    let Some((i, j)) = first_shared_tail(&rows, &fresh) else { return Err(fresh); };
    let new_tail = &fresh[j..];
    let had: HashSet<&str> = rows[i..].iter().filter_map(|r| r["id"].as_str()).collect();
    // Revealing existing tool details is not message arrival. Animating the
    // margin of each revealed row moves the entire bottom-aligned list.
    let new_ids: Vec<String> = new_tail.iter().filter(|r| r["kind"] != "fold" && !r["run"].is_string()).filter_map(|r| r["id"].as_str()).filter(|id| !had.contains(id)).map(str::to_string).collect();
    // History pages discard live rows in page_rows. Only the overlapping
    // newest page can still contain one above the shared anchor.
    let has_stale_live = rows[tail_from(&rows, &fresh)..i].iter().any(|r| !anchor(r));
    if !has_stale_live {
        let (a, b) = changed(&rows[i..], new_tail, 0);
        rows.truncate(i);
        rows.extend(fresh.into_iter().skip(j));
        return Ok((rows, i, a.start + i..a.end + i, b.start + i..b.end + i, new_ids));
    }
    let old_len = rows.len();
    rows.truncate(i);
    rows.retain(anchor);
    let kept = rows.len();
    rows.extend(fresh.into_iter().skip(j));
    let new_len = rows.len();
    Ok((rows, kept, kept..old_len, kept..new_len, new_ids))
}

fn same_row(a: &Value, b: &Value) -> bool {
    // The fold header is one clipped line. Replace its data for painting and
    // keyboard actions, but keep its measured height and the reader's offset.
    if a["kind"] == "fold" && b["kind"] == "fold" && id(a) == id(b) { return true }
    match (a.as_object(), b.as_object()) {
        (Some(x), Some(y)) => {
            // Fast-reject on cheap scalar fields before deep-comparing `blocks` (which sorts alphabetically first in BTreeMap).
            let x_len = x.len() - usize::from(x.contains_key(PAGE_KEY));
            let y_len = y.len() - usize::from(y.contains_key(PAGE_KEY));
            if x_len != y_len
                || x.get("id") != y.get("id")
                || x.get("text") != y.get("text")
                || x.get("open") != y.get("open")
                || x.get("streaming") != y.get("streaming")
            {
                return false;
            }
            x.iter().filter(|(k, _)| *k != PAGE_KEY).eq(y.iter().filter(|(k, _)| *k != PAGE_KEY))
        }
        _ => a == b,
    }
}

/// The rows that differ: `old[r.0]` was replaced by `new[r.1]`, the rows around them unchanged. `from`: the rows before it are known to be the same.
pub fn changed(old: &[Value], new: &[Value], from: usize) -> (Range<usize>, Range<usize>) {
    let limit = old.len().min(new.len());
    let mut start = from.min(limit);
    while start < limit && same_row(&old[start], &new[start]) { start += 1; }
    let (mut a, mut b) = (old.len(), new.len());
    while a > start && b > start && same_row(&old[a - 1], &new[b - 1]) { a -= 1; b -= 1; }
    (start..a, start..b)
}

/// The next older page to ask for after one landed: none at the start of the thread, none past the cap, and never a page already read for the
/// rows held (`seen`, by `page_mark`): a hub answering the same cursor, or two cursors that lead to each other, would otherwise be asked for
/// ever, and every page that lands moves the rows on screen (Nov 10: a 27-row and a 2-row page in turn, 40 a second).
pub fn next_older(read: &str, older: &str, has_more: bool, rows: usize, seen: &HashSet<String>) -> String {
    if !has_more || older == read || rows >= MAX_ROWS || seen.contains(&page_mark(older)) { String::new() } else { older.to_string() }
}
/// The page to ask for next after a picture of the newest page was laid over the rows held. `at`: where it went in them (rows held above it
/// keep the cursor they were read to, `held`). With none above, the newest window's own cursor, unless that page was read already: then the
/// cursor the reading got to stands. (Setting it to none there stopped history for good: a page of only hidden rows adds nothing above, the
/// next picture went at 0, and Bub's thread could not be scrolled up at all, Nov 11.)
pub fn older_after_picture(at: usize, held: &str, older: &str, has_more: bool, seen: &HashSet<String>) -> String {
    if at > 0 { return held.to_string(); }
    if !has_more || older.is_empty() { return String::new(); }
    if seen.contains(&page_mark(older)) { held.to_string() } else { older.to_string() }
}
/// What names a page whatever else its cursor carries: its `before` (the hub's epoch and target change nothing about which rows it holds).
pub fn page_mark(cursor: &str) -> String {
    match serde_json::from_str::<Value>(cursor) { Ok(c) if !c["before"].is_null() => c["before"].as_str().map_or_else(|| c["before"].to_string(), str::to_string), _ => cursor.to_string() }
}

#[cfg(test)]
mod tests {
    #[test] fn a_deleted_message_leaves_the_rows_held_wherever_it_was() {
        let rows = |ids: &[&str]| -> Vec<Value> { ids.iter().map(|i| serde_json::json!({"id": i, "kind": "user"})).collect() };
        let ids = |r: &[Value]| -> Vec<String> { r.iter().map(|x| x["id"].as_str().unwrap().to_string()).collect() };
        let (r, at) = without(rows(&["m1", "a1", "m2", "@working:t1"]), "m1"); assert_eq!((ids(&r), at), (vec!["a1".to_string(), "m2".into(), "@working:t1".into()], Some(0)), "a row read for history, above the newest page");
        let (r, at) = without(rows(&["m1", "a1", "m2"]), "m2"); assert_eq!((ids(&r), at), (vec!["m1".to_string(), "a1".into()], Some(2)), "the thread's last message");
        let (r, at) = without(rows(&["m1"]), "zz"); assert_eq!((ids(&r), at), (vec!["m1".to_string()], None), "not held: nothing moves");
        let (r, at) = without(rows(&["m1", "@working:t1"]), "@working:t1"); assert_eq!((r.len(), at), (2, None), "a live row is no message");
    }

    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    #[test]
    fn returning_reader_prefetches_released_cursor_and_expands_exact_blocks() {
        for original in [json!([{"tag":"p","kids":[{"text":"hello"}]}]), json!([{"text":"hello"}]),
                         json!([{"tag":"a","href":"u","text":"other"}])] {
            let mut row = json!({"id":"a","text":"hello","blocks":original});
            stamp(&mut row, "near".into());
            assert_eq!(expanded_blocks(&row), Some(original));
            let mut thread = json!({"entries":[row,{"id":"b"}]});
            release_pages(&mut thread);
            let mut read = HashSet::from([page_mark("near")]);
            let offsets = HashMap::from([("t", ("a", 12))]);
            let seeking = begin_return(&mut read, offsets.get("t"));
            let cursor = thread["historyOlder"].as_str().unwrap();
            assert_eq!(cursor, "near");
            assert!(!read.contains(&page_mark(cursor)));
            assert!(should_prefetch_older(1, 1, 0., 1000., seeking.is_some(), 640.));
        }
    }
    #[test]
    fn offscreen_releases_only_reloadable_pages_and_recovers_every_row() {
        let mut thread = json!({"entries":[{"id":"a","historyPage":"older"},{"id":"b","historyPage":"near"},
            {"id":"c","historyPage":"near"},{"id":"d"},{"id":"e"}],"historyOlder":""});
        let before = thread.clone();
        release_pages(&mut thread);
        assert_eq!(thread["historyOlder"], "near");
        let rows = thread["entries"].as_array().unwrap().clone();
        assert_eq!(rows.len(), 2);
        let original = before["entries"].as_array().unwrap();
        let near = splice_changed(rows, original[1..3].to_vec()).0;
        let all = splice_changed(near, original[..2].to_vec()).0;
        assert_eq!(&all, original);
        let mut unknown = json!({"entries":[{"id":"a"},{"id":"b","historyPage":"far"}]});
        let keep = unknown.clone();
        release_pages(&mut unknown);
        assert_eq!(unknown, keep);
    }
    fn rows(ids: &[&str]) -> Vec<Value> { ids.iter().map(|i| json!({"id": i, "text": i})).collect() }
    fn ids(r: &[Value]) -> Vec<&str> { r.iter().map(id).collect() }
    #[test] fn old_hub_partials_are_hidden_while_working_and_posted_rows_remain() {
        let mut picture = rows(&["m", "fold:t", "@stream:t", "@working:t"]);
        picture.push(json!({"id":"temp", "kind":"assistant", "streaming":true}));
        picture.retain(visible_row);
        assert_eq!(ids(&picture), ["m", "fold:t", "@working:t"]);
        assert_eq!(ids(&merge(picture, rows(&["m", "fold:t", "reply"]))), ["m", "fold:t", "reply"]);
    }
    #[test] fn a_stale_live_row_above_a_picture_does_not_stay() {
        assert_eq!(ids(&merge(rows(&["a", "@working:t", "b", "@working:t"]), rows(&["b", "c", "@working:t"]))), ["a", "b", "c", "@working:t"]);
        assert_eq!(ids(&merge(rows(&["a", "b", "@working:t", "c"]), rows(&["c", "d", "@working:t"]))), ["a", "b", "c", "d", "@working:t"]);
    }
    #[test] fn a_new_picture_keeps_the_rows_above_it_and_takes_the_rest() {
        assert_eq!(ids(&merge(rows(&["a", "b", "c", "d"]), rows(&["c", "d", "e"]))), ["a", "b", "c", "d", "e"]);
    }
    #[test] fn a_window_that_slid_past_a_row_does_not_lose_it() {
        // the hub's page moved down by two: what fell off its top is still held
        assert_eq!(ids(&merge(rows(&["a", "b", "c", "d"]), rows(&["c", "d", "e", "f"]))), ["a", "b", "c", "d", "e", "f"]);
    }
    #[test] fn a_row_the_hub_took_away_from_the_newest_page_goes() {
        assert_eq!(ids(&merge(rows(&["a", "b", "@live:t"]), rows(&["a", "b", "m"]))), ["a", "b", "m"]);
    }
    #[test] fn the_cut_head_of_a_run_in_a_new_picture_gives_way_to_the_whole_run() {
        assert_eq!(ids(&merge(rows(&["fold:1", "m", "n"]), rows(&["fold:7", "m", "n", "o"]))), ["fold:1", "m", "n", "o"]);
    }
    #[test] fn a_picture_that_shares_nothing_stands_alone() { assert_eq!(ids(&merge(rows(&["a"]), rows(&["x", "y"]))), ["x", "y"]); }
    #[test] fn an_older_page_goes_on_top_once_each() {
        assert_eq!(ids(&splice(rows(&["c", "d", "e"]), rows(&["a", "b", "c", "d"]))), ["a", "b", "c", "d", "e"]);
    }
    #[test] fn an_older_page_replaces_the_cut_head_of_a_run() {
        assert_eq!(ids(&splice(rows(&["fold:7", "m", "n"]), rows(&["a", "fold:1", "m"]))), ["a", "fold:1", "m", "n"]);
    }
    #[test] fn older_page_keeps_the_newer_closed_fold_at_its_boundary() {
        let held = json!({"id":"fold:s","kind":"fold","text":"52 tool calls","open":false,"live":false});
        let cut = json!({"id":"fold:s","kind":"fold","text":"12 tool calls","open":false,"live":true});
        let rows = vec![json!({"id":"m"}), held.clone(), json!({"id":"@working:t"})];
        let page = vec![json!({"id":"a"}), json!({"id":"m"}), cut, json!({"id":"@working:t"})];
        let expected = splice(rows.clone(), page.clone());
        let (merged, old, new) = splice_changed(rows, page);
        assert_eq!(merged, expected);
        assert_eq!(ids(&merged), ["a", "m", "fold:s", "@working:t"]);
        assert_eq!(merged[2], held);
        assert_eq!((old, new), (0..0, 0..1));
    }
    #[test] fn splice_changed_says_what_splice_and_changed_say() {
        let row = |id: &str, t: &str| serde_json::json!({"id": id, "text": t});
        let held = |v: &[(&str, &str)]| v.iter().map(|(i, t)| row(i, t)).collect::<Vec<_>>();
        let cases: Vec<(Vec<Value>, Vec<Value>)> = vec![
            (held(&[("c", ""), ("d", ""), ("e", "")]), held(&[("a", ""), ("b", ""), ("c", ""), ("d", "")])),
            (held(&[("c", ""), ("d", ""), ("e", "")]), held(&[("a", ""), ("b", ""), ("c", "new"), ("d", "")])),
            (held(&[("fold:7", ""), ("m", ""), ("n", "")]), held(&[("a", ""), ("fold:1", ""), ("m", "")])),
            (held(&[("c", "")]), held(&[("a", ""), ("b", "")])),
            (held(&[("c", "")]), vec![]),
            (held(&[("a", ""), ("fold:1", ""), ("m", ""), ("z", "")]), held(&[("fold:1", ""), ("t1", ""), ("t2", ""), ("m", "")])),
            (held(&[("a", ""), ("fold:1", ""), ("t1", ""), ("t2", ""), ("m", ""), ("z", "")]), held(&[("fold:1", ""), ("m", "")])),
            (held(&[("x", ""), ("y", ""), ("p", ""), ("q", ""), ("r", "")]), held(&[("o", ""), ("p", "x"), ("q", "")])),
            (vec![], held(&[("a", "")])),
        ];
        for (rows, page) in cases {
            let want = splice(rows.clone(), page.clone()); let (a, b) = changed(&rows, &want, 0);
            let (got, x, y) = splice_changed(rows.clone(), page.clone());
            assert_eq!(ids(&got), ids(&want), "{rows:?} + {page:?}"); assert_eq!(got, want); assert_eq!((x, y), (a, b), "{rows:?} + {page:?}");
        }
    }
    #[test] fn a_history_page_read_while_a_turn_runs_keeps_the_newest_rows() {
        let held = rows(&["c", "d", "e", "@stream:t", "@working:t"]);
        let page = rows(&["a", "b", "c", "@stream:t", "@working:t"]);
        assert_eq!(ids(&splice(held.clone(), page.clone())), ["a", "b", "c", "d", "e", "@stream:t", "@working:t"]);
        let (got, _, _) = splice_changed(held, page); assert_eq!(ids(&got), ["a", "b", "c", "d", "e", "@stream:t", "@working:t"]);
        // the next older page, then the newest picture again: it still finds its place, nothing starts over
        let (got, _, _) = splice_changed(got, rows(&["x", "y", "a", "@working:t"]));
        assert_eq!(merge_point(&got, &rows(&["d", "e", "f", "@working:t"])), Some(5));
    }
    #[test] fn an_older_page_with_no_overlap_sits_above() { assert_eq!(ids(&splice(rows(&["c"]), rows(&["a", "b"]))), ["a", "b", "c"]); }
    #[test] fn a_page_read_again_opens_a_run_in_the_middle_and_leaves_the_rest() {
        assert_eq!(ids(&splice(rows(&["a", "fold:1", "m", "z"]), rows(&["fold:1", "t1", "t2", "m"]))), ["a", "fold:1", "t1", "t2", "m", "z"]);
        assert_eq!(ids(&splice(rows(&["a", "fold:1", "t1", "t2", "m", "z"]), rows(&["fold:1", "m"]))), ["a", "fold:1", "m", "z"], "shutting it takes its rows away");
    }
    #[test] fn only_the_rows_that_differ_are_measured_again() {
        assert_eq!(changed(&rows(&["a", "b", "c"]), &rows(&["a", "x", "c"]), 0), (1..2, 1..2));
        assert_eq!(changed(&rows(&["c", "d"]), &rows(&["a", "b", "c", "d"]), 0), (0..0, 0..2));
        assert_eq!(changed(&rows(&["a", "b"]), &rows(&["a", "b", "c"]), 2), (2..2, 2..3));
        assert_eq!(changed(&rows(&["a"]), &rows(&["a"]), 0), (1..1, 1..1));
    }
    #[test] fn a_rows_page_mark_is_no_change() {
        let mut marked = rows(&["a"]); marked[0][PAGE_KEY] = json!("p1");
        assert_eq!(changed(&rows(&["a"]), &marked, 0), (1..1, 1..1));
    }
    #[test] fn paging_ends_at_the_start_at_the_cap_and_on_a_repeated_cursor() {
        let none = HashSet::new();
        assert_eq!(next_older("p1", "p2", true, 10, &none), "p2");
        assert_eq!(next_older("p1", "p2", false, 10, &none), ""); assert_eq!(next_older("p1", "p1", true, 10, &none), ""); assert_eq!(next_older("p1", "p2", true, MAX_ROWS, &none), "");
    }
    fn cur(before: u64, epoch: &str) -> String { json!({"version": 1, "epoch": epoch, "target": {"kind": "thread", "id": "t"}, "query": "", "before": before.to_string()}).to_string() }
    #[test] fn two_cursors_that_lead_to_each_other_are_read_once_each() {
        // the Nov 10 loop: A's page names B, B's names A again; each read once, then paging stops
        let (a, b) = (cur(900, "1"), cur(880, "1"));
        let mut seen = HashSet::new();
        seen.insert(page_mark(&a)); assert_eq!(next_older(&a, &b, true, 30, &seen), b);
        seen.insert(page_mark(&b)); assert_eq!(next_older(&b, &a, true, 32, &seen), "", "A again");
        assert_eq!(next_older(&b, &cur(900, "2"), true, 32, &seen), "", "the same page under a new epoch is the same page");
        assert_eq!(page_mark(&a), "900"); assert_eq!(page_mark("plain"), "plain");
    }
    #[test] fn the_working_row_is_no_place_and_a_picture_far_ahead_stands_alone() {
        // Nov 11: rows held stopped at 01:47 with the hub's "Working" row; every newer picture shared only that row
        let held = rows(&["a", "b", "m147", "@working:t"]);
        let fresh = rows(&["n1", "n2", "n3", "n4", "@working:t"]);
        assert_eq!(merge_point(&held, &fresh), None, "nothing real shared: the picture stands alone");
        assert_eq!(ids(&merge(held.clone(), fresh.clone())), ["n1", "n2", "n3", "n4", "@working:t"]);
        // shared, but after three rows the rows held do not have: not the stretch above the page
        let held = rows(&["a", "b", "c"]);
        assert_eq!(merge_point(&held, &rows(&["x", "y", "z", "c", "d"])), None);
        assert_eq!(ids(&merge(held, rows(&["x", "y", "z", "c", "d"]))), ["x", "y", "z", "c", "d"]);
        // a new message at the bottom while a turn works: appended, the working row follows
        assert_eq!(ids(&merge(rows(&["a", "b", "@working:t"]), rows(&["a", "b", "c", "@working:t"]))), ["a", "b", "c", "@working:t"]);
    }
    #[test] fn a_picture_over_rows_with_nothing_above_keeps_the_reading_going() {
        let (a, b) = (cur(900, "1"), cur(880, "1"));
        let mut seen = HashSet::new();
        assert_eq!(older_after_picture(0, "", &a, true, &seen), a, "nothing read yet: the newest window's page");
        seen.insert(page_mark(&a));
        assert_eq!(older_after_picture(0, &b, &a, true, &seen), b, "A read and it added no row: B, where the reading got to, stands");
        assert_eq!(older_after_picture(3, &b, &a, true, &seen), b);
        assert_eq!(older_after_picture(0, &b, "", false, &seen), "", "the thread starts here");
    }
    #[test] fn a_picture_finds_its_place_in_the_tail_and_never_cuts_the_history_above() {
        // an older page brought a row back above everything ("m", a run's fold seen again); the newest picture also has it: before, merge cut at
        // index 0 and every row read for history went
        let mut held: Vec<String> = vec!["m".into()]; for i in 0..200 { held.push(format!("h{i}")); } for x in ["x", "y", "z"] { held.push(x.into()); }
        let held: Vec<&str> = held.iter().map(String::as_str).collect();
        let got = merge(rows(&held), rows(&["m", "y", "z", "n"]));
        assert_eq!(got.len(), 205, "{:?}", ids(&got)[..3].to_vec());
        assert_eq!(ids(&got)[..2], ["m", "h0"]); assert_eq!(ids(&got)[got.len() - 3..], ["y", "z", "n"]);
        assert_eq!(merge_point(&rows(&held), &rows(&["m", "y", "z", "n"])), Some(202));
    }
    #[test] fn refreshing_a_page_ending_at_a_fold_adds_and_removes_just_its_children() {
        let mut shut = rows(&["m", "fold:a", "fold:d", "d", "reply"]);
        shut[1]["kind"] = json!("fold"); shut[1]["open"] = json!(false);
        shut[3]["run"] = json!("d");
        let mut open = shut[..2].to_vec();
        open[1]["open"] = json!(true);
        open.push(json!({"id":"a", "run":"a", "tone":"thinking"}));
        open.push(json!({"id":"b", "run":"a", "tone":"tool"}));
        let (expanded, _, _) = splice_changed(shut.clone(), open);
        assert_eq!(ids(&expanded), ["m","fold:a","a","b","fold:d","d","reply"]);
        let (closed, _, _) = splice_changed(expanded, shut[..2].to_vec());
        assert_eq!(closed, shut);
    }

    #[test] fn footer_targets_one_logical_fold_and_close_restores_its_header() {
        let mut rows = vec![json!({"id":"before"}), json!({"id":"fold:a","kind":"fold","open":true,"value":"0a"})];
        for i in 0..5 {
            rows.push(json!({"id":i.to_string(),"run":"a","text":"pwd"}));
            assert_eq!(activity_footer(&rows, rows.len()-1).is_some(), i >= 4);
        }
        rows[1]["activity"] = json!({});
        rows.push(json!({"id":"fold:b","kind":"fold","open":true,"value":"0b","activity":{}}));
        rows.push(json!({"id":"b","run":"b","text":"log"}));
        assert!(activity_footer(&rows, 6).is_none());
        assert_eq!(activity_footer(&rows, 8).unwrap()["value"], "0a");
        let anchor = capture_anchor(&rows, 8, 400.);
        rows.retain(|r| !r["run"].is_string());
        for head in &mut rows[1..] { head["open"] = json!(false); }
        assert_eq!(resolve_anchor(&anchor, &(1..9), 2, &rows), Some((1, 0.)));
    }

    #[test] fn tall_single_detail_and_nested_thought_have_separate_footers() {
        let mut rows = vec![json!({"kind":"fold","open":true}),json!({"id":"a","run":"a","text":"x".repeat(449)})];
        assert!(activity_footer(&rows, 1).is_some());
        assert!(!long_detail(&"x".repeat(448)));
        assert!(long_detail("a\nb\nc\nd\ne\nf\ng\nh"));
        rows[1]["folds"] = json!(true);
        rows[1]["open"] = json!(true);
        assert!(activity_footer(&rows, 1).is_none());
        let anchor = capture_anchor(&rows, 1, 800.);
        rows[1]["open"] = json!(false);
        assert_eq!(resolve_anchor(&anchor, &(1..2), 1, &rows), Some((1, 0.)));
    }

    #[test] fn a_mixed_run_has_one_header_even_across_history_blocks() {
        let head = |id: &str, n: usize, thinking: bool, names: &[&str]| json!({"kind":"fold", "id":id, "activity":{
            "calls":n, "thinking":thinking, "steps":0, "steers":0, "names":names }});
        let mut rows = vec![head("fold:a", 80, true, &["Bash", "Read"]), head("fold:b", 20, false, &["Read", "Edit"]),
            json!({"kind":"assistant","id":"reply"}), head("fold:c", 1, false, &["Write"])];
        assert_eq!(activity_header(&rows, 0).unwrap(), "thinking · 100 tool calls · Bash, Read, Edit");
        assert!(activity_header(&rows, 1).is_none());
        rows.insert(1, json!({"kind":"act","tone":"thinking","run":"a","id":"a","folds":true}));
        assert_eq!(activity_header(&rows, 0).unwrap(), "thinking · 100 tool calls · Bash, Read, Edit");
        assert!(activity_header(&rows, 2).is_none());
        assert_eq!(activity_blocks(&rows).map(id).collect::<Vec<_>>(), ["fold:a", "fold:b"]);
    }

    #[test] fn streaming_a_fold_repaints_without_remeasuring_or_replaying_arrival() {
        let head = |n| json!({"kind":"fold","id":"fold:a","text":format!("{n} calls"),"open":false});
        let mut held = rows(&["prompt"]);
        held.push(head(1));
        for n in 2..100 {
            let (next, _, old, new, born) = merge_changed(held, vec![head(n)]).unwrap();
            assert!(old.is_empty() && new.is_empty() && born.is_empty());
            assert_eq!(next[1], head(n));
            held = next;
        }
        let mut opened = vec![head(99)];
        opened[0]["open"] = json!(true);
        opened.extend((0..99).map(|i| json!({"id":format!("t{i}"),"run":"a","kind":"act"})));
        let (held, _, old, new, born) = merge_changed(held, opened).unwrap();
        assert_eq!((old, new), (2..2, 2..101));
        assert!(born.is_empty());
        let (closed, _, old, new, _) = merge_changed(held, vec![head(99)]).unwrap();
        assert_eq!((old, new), (2..101, 2..2));
        assert_eq!(ids(&closed), ["prompt", "fold:a"]);
    }

    #[test] fn merge_changed_reports_exact_tail_diff_and_new_ids_without_cloning_history() {
        let held = rows(&["a", "b", "c", "d"]);
        // streaming update on last row only
        let mut fresh = rows(&["c", "d"]);
        fresh[1]["text"] = json!("d updated");
        let (merged, at, old_r, new_r, new_ids) = merge_changed(held.clone(), fresh).unwrap();
        assert_eq!(at, 2);
        assert_eq!(old_r, 3..4);
        assert_eq!(new_r, 3..4);
        assert!(new_ids.is_empty());
        assert_eq!(merged[3]["text"], "d updated");

        // unchanged tail -> empty splice range
        let (merged2, _, old_r2, new_r2, new_ids2) = merge_changed(held.clone(), rows(&["c", "d"])).unwrap();
        assert_eq!(old_r2.len(), 0);
        assert_eq!(new_r2.len(), 0);
        assert!(new_ids2.is_empty());
        assert_eq!(merged2.len(), 4);

        // newly appended message -> exact new_ids
        let (merged3, _, old_r3, new_r3, new_ids3) = merge_changed(held.clone(), rows(&["c", "d", "e"])).unwrap();
        assert_eq!(old_r3, 4..4);
        assert_eq!(new_r3, 4..5);
        assert_eq!(new_ids3, vec!["e".to_string()]);
        assert_eq!(ids(&merged3), ["a", "b", "c", "d", "e"]);

        // no shared anchor -> Err(fresh)
        let disjoint = rows(&["x", "y"]);
        assert_eq!(ids(&merge_changed(held, disjoint).unwrap_err()), ["x", "y"]);
    }
    #[test] fn scroll_anchor_preserves_exact_row_and_offset_across_prepend_and_cut_fold_merge() {
        // 1. Reader at bottom (following) -> resolve_anchor returns None (stays bottom-aligned)
        let held = rows(&["c", "d", "e"]);
        let a_bot = capture_anchor(&held, 3, 0.0);
        assert!(a_bot.was_following);
        assert_eq!(resolve_anchor(&a_bot, &(0..0), 2, &rows(&["a", "b", "c", "d", "e"])), None);

        // 2. Clean prepend strictly above anchor -> GPUI splice already shifts item_ix; no extra scroll_to needed
        let a_mid = capture_anchor(&held, 1, 42.5);
        assert_eq!(resolve_anchor(&a_mid, &(0..0), 2, &rows(&["a", "b", "c", "d", "e"])), None);

        // 3. Overlapped splice containing anchor row -> restores exact new index and pixel offset
        let a_ov = capture_anchor(&held, 0, 17.25);
        assert_eq!(resolve_anchor(&a_ov, &(0..1), 3, &rows(&["a", "b", "c", "d", "e"])), Some((2, 17.25)));

        // 4. Cut fold at top (`fold:7`) replaced by full fold (`fold:1`) on prepend -> falls back to surviving anchor `m`
        let fold_held = rows(&["fold:7", "m", "n"]);
        let a_fold = capture_anchor(&fold_held, 0, 12.0);
        let merged = rows(&["a", "b", "fold:1", "m", "n"]);
        // `m` was delta=1 below `fold:7`; in `merged`, `m` is at index 3, so 3 - 1 = 2 (`fold:1`) instead of jumping to 0!
        assert_eq!(resolve_anchor(&a_fold, &(0..1), 3, &merged), Some((2, 0.0)));
    }
    #[test] fn should_prefetch_older_primes_runway_without_eager_initial_open_or_unmeasured_storm() {
        // Normal initial thread open at bottom (even when ListState only measured 640px overdraw!): do NOT eagerly fetch
        assert!(!should_prefetch_older(32, 32, 640.0, 640.0, false, 1600.0));
        assert!(!should_prefetch_older(32, 32, 2400.0, 2400.0, false, 1600.0));
        // Short initial page at bottom (e.g. 6 folded tool-call rows, max < 1600px): prime 1 page of runway
        assert!(should_prefetch_older(6, 6, 300.0, 300.0, false, 1600.0));
        // Scrolled up near top within RUNWAY_ROWS (even if rows are tall and y > 1600px): prefetch!
        assert!(should_prefetch_older(25, 200, 3200.0, 15000.0, false, 1600.0));
        // Scrolled up with 150 unmeasured rows above (y = 640px because only overdraw is measured): do NOT spuriously fetch!
        assert!(!should_prefetch_older(150, 200, 640.0, 4000.0, false, 1600.0));
        // Scrolled up at row 50 with y < 1600px (near measured top): prefetch!
        assert!(should_prefetch_older(50, 200, 1200.0, 12000.0, false, 1600.0));
        // Seeking a saved place always prefetches
        assert!(should_prefetch_older(200, 200, 9000.0, 9000.0, true, 1600.0));
        // Empty list without seeking never prefetches
        assert!(!should_prefetch_older(0, 0, 0.0, 0.0, false, 1600.0));
    }
}
