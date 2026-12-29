//! A schematic's Sheets menu (the Schematic page's "Sheets (N)", a Split's schematic pane, and tiled schematic panes):
//! the design's sheets as the hub lists them (`Event::Sheets`, the hierarchy in pre-order, indented by depth), the one
//! on show marked, plus canvas sheet-box hit testing, inspector card "Open sheet" resolution, and a breadcrumb/parent bar.
//! A design of more than `FIND_OVER` sheets gets a search field on top, focused on opening: typing keeps the sheets whose
//! name has every word, each under its parent path; Up and Down move, Enter opens, Esc shuts.
use super::{
    composer::{Composer, ComposerEvent},
    plot::{self, Card, Sheet},
};
use crate::{
    hub::Command,
    i18n::{tf, trs},
    theme, Backplane,
};
use gpui::{prelude::*, *};

/// The search field shows with more sheets than this (the phones' pickers search from the same count).
pub const FIND_OVER: usize = 10;

/// The menu's state, one per schematic pane (held on its camera, `PlotView::sheets`).
#[derive(Default)]
pub struct SheetsUi {
    pub find: Option<Entity<Composer>>,
    /// The highlighted row of those listed (None: the sheet on show, until a key moves it or the search changes).
    pub ix: Option<usize>,
    /// The search the rows were last listed for; the sheet on show as last drawn (an index into the sheets), for the keys.
    pub q: String,
    pub here: usize,
    pub scroll: ScrollHandle,
}

fn frame_root_path(key: &str) -> (&str, &str) {
    let mut it = key.splitn(3, '|');
    let _kind = it.next().unwrap_or("");
    (it.next().unwrap_or(""), it.next().unwrap_or(""))
}

/// The row on show for a schematic source `key`, preferring `active_ordinal` when it still matches the same file
/// (distinguishing multi-instance sub-sheets that reuse the same `.kicad_sch` file).
pub fn active(sheets: &[Sheet], key: &str, active_ordinal: Option<usize>) -> usize {
    if sheets.is_empty() { return 0; }
    let (root, path) = frame_root_path(key);
    if path.is_empty() { return 0; }
    if let Some(ord) = active_ordinal {
        if let Some(s) = sheets.get(ord) {
            if plot::sheet_path_matches(&s.file, path, root) { return ord; }
        }
    }
    if let Some(i) = sheets.iter().position(|s| !s.leaf && plot::sheet_path_matches(&s.file, path, root)) {
        return i;
    }
    if let Some(i) = sheets.iter().position(|s| plot::sheet_path_matches(&s.file, path, root)) {
        return i;
    }
    if key.ends_with('|') { return 0; }
    sheets.iter().enumerate().skip(1).find(|(_, s)| !s.file.is_empty() && key.ends_with(s.file.as_str())).map_or(0, |(i, _)| i)
}

/// Backwards-compatible wrapper for callers without an instance ordinal.
#[allow(dead_code)]
pub fn current(sheets: &[Sheet], key: &str) -> usize { active(sheets, key, None) }

/// Immediate parent row index of `cur` in pre-order `sheets`, or `None` at depth 0.
pub fn parent(sheets: &[Sheet], cur: usize) -> Option<usize> {
    let depth = sheets.get(cur)?.depth;
    if depth == 0 { return None; }
    (0..cur).rev().find(|&j| sheets[j].depth < depth)
}

/// Ancestor chain from top sheet (`0`) down to `cur` (inclusive), outermost first.
pub fn ancestors(sheets: &[Sheet], cur: usize) -> Vec<usize> {
    if sheets.get(cur).is_none() { return Vec::new(); }
    let mut trail = vec![cur];
    let mut i = cur;
    while let Some(p) = parent(sheets, i) {
        trail.push(p);
        i = p;
    }
    trail.reverse();
    trail
}

/// Direct non-cycle child sheet row indices of `cur`.
pub fn children(sheets: &[Sheet], cur: usize) -> Vec<usize> {
    let Some(depth) = sheets.get(cur).map(|s| s.depth) else { return Vec::new(); };
    let mut out = Vec::new();
    for (i, row) in sheets.iter().enumerate().skip(cur + 1) {
        if row.depth <= depth { break; }
        if row.depth == depth + 1 && !row.leaf {
            out.push(i);
        }
    }
    out
}

/// Hit-test direct child sheet symbols at plot point `(x_um, y_um)` in micrometres.
/// When boxes nest/overlap, picks the smallest area box (matching iOS & Android).
pub fn hit_child(sheets: &[Sheet], cur: usize, x_um: f32, y_um: f32) -> Option<usize> {
    if !x_um.is_finite() || !y_um.is_finite() { return None; }
    let mut best: Option<(usize, f32)> = None;
    for idx in children(sheets, cur) {
        let Some([x0, y0, x1, y1]) = sheets[idx].bbox_um else { continue };
        if x_um >= x0 && x_um <= x1 && y_um >= y0 && y_um <= y1 {
            let area = (x1 - x0).max(0.0) * (y1 - y0).max(0.0);
            if best.is_none_or(|(_, a)| area < a) {
                best = Some((idx, area));
            }
        }
    }
    best.map(|(i, _)| i)
}

/// Value to send with `view-sheet` for row `i` on canvas `slot`.
/// Standalone/Split (`slot < 3`) sends `""` for the top sheet so the hub clears `@view.sheet`;
/// tiled panes (`slot >= 3`) always send the explicit top sheet file (`sheets[0].file`) so
/// retargeting a tile showing a non-default board's hierarchy never jumps back to the project default.
pub fn action_file_for_slot(sheets: &[Sheet], i: usize, slot: usize) -> String {
    if i == 0 && slot < 3 {
        String::new()
    } else {
        sheets.get(i).map(|s| s.file.clone()).unwrap_or_default()
    }
}

/// Value to send with `view-sheet` for row `i` (`""` for the top sheet, else its file path).
pub fn action_file(sheets: &[Sheet], i: usize) -> String {
    action_file_for_slot(sheets, i, 0)
}

/// Resolve an "Open sheet" target from a picked inspector `Card` (`title == "sheet"`).
/// Returns `(matching_row_ordinal, view_sheet_file_arg, display_name)`.
pub fn card_target(card: &Card, sheets: &[Sheet], cur: usize, frame_key: &str) -> Option<(Option<usize>, String, String)> {
    if !card.title.eq_ignore_ascii_case("sheet") { return None; }
    let raw_file = card.rows.iter().find(|(k, _)| k == "file").map(|(_, v)| v.trim()).unwrap_or("");
    if raw_file.is_empty() { return None; }
    let name = card.rows.iter().find(|(k, _)| k == "name").map(|(_, v)| v.trim()).unwrap_or("");
    let (root, frame_path) = frame_root_path(frame_key);
    let cur_file = sheets.get(cur).map(|s| s.file.as_str()).filter(|s| !s.is_empty()).unwrap_or(frame_path);
    let resolved = plot::resolve_card_sheet_path(raw_file, cur_file, root)?;
    let kids = children(sheets, cur);
    let matched = kids.iter().copied().find(|&i| !name.is_empty() && sheets[i].name == name && plot::sheet_path_matches(&sheets[i].file, &resolved, root))
        .or_else(|| kids.iter().copied().find(|&i| plot::sheet_path_matches(&sheets[i].file, &resolved, root)))
        .or_else(|| {
            if kids.is_empty() {
                sheets.iter().position(|s| !s.leaf && !name.is_empty() && s.name == name && plot::sheet_path_matches(&s.file, &resolved, root))
                    .or_else(|| sheets.iter().position(|s| !s.leaf && plot::sheet_path_matches(&s.file, &resolved, root)))
            } else {
                None
            }
        });
    if let Some(i) = matched {
        let label = if !sheets[i].name.is_empty() { sheets[i].name.clone() }
            else if !name.is_empty() { name.to_string() }
            else { sheets[i].file.rsplit('/').next().unwrap_or(&sheets[i].file).to_string() };
        return Some((Some(i), action_file(sheets, i), label));
    }
    let label = if !name.is_empty() { name.to_string() } else { resolved.rsplit('/').next().unwrap_or(&resolved).to_string() };
    Some((None, resolved, label))
}

/// Where the query's words fall in a name, case ignored: None when a word is not in it, else (every word starts a word of the name,
/// the name starts with the first word). A word of the name starts after a character that is no letter or digit, at a lower-to-upper
/// change (camelCase), and where letters and digits meet.
fn hits(name: &str, q: &str) -> Option<(bool, bool)> {
    let n: Vec<char> = name.chars().collect();
    let low: Vec<char> = n.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let starts = |p: usize| p == 0 || { let (a, b) = (n[p - 1], n[p]); !a.is_alphanumeric() || (a.is_lowercase() && b.is_uppercase()) || (a.is_alphabetic() != b.is_alphabetic()) };
    let (mut all_starts, mut lead) = (true, false);
    for (k, w) in q.split_whitespace().enumerate() {
        let w: Vec<char> = w.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
        let at: Vec<usize> = (0..=low.len().saturating_sub(w.len())).filter(|&p| low.len() >= w.len() && low[p..p + w.len()] == w[..]).collect();
        if at.is_empty() { return None }
        all_starts &= at.iter().any(|&p| starts(p));
        if k == 0 { lead = at.contains(&0) }
    }
    Some((all_starts, lead))
}
/// How well a name answers a search: 0 not at all, 1 every word is in it, 2 every word starts a word of it, 3 and it starts with the first.
pub fn rank(name: &str, q: &str) -> u8 {
    match hits(name, q) { None => 0, Some((true, true)) => 3, Some((true, false)) => 2, Some(_) => 1 }
}
/// The rows a search lists, as indices into `sheets`: all of them in the hub's order for an empty search, else the matching ones, the best
/// first and in the hub's order among equals.
pub fn sheet_matches(sheets: &[Sheet], q: &str) -> Vec<usize> {
    if q.trim().is_empty() { return (0..sheets.len()).collect() }
    let mut v: Vec<(usize, u8)> = sheets.iter().enumerate().map(|(i, s)| (i, rank(&s.name, q))).filter(|x| x.1 > 0).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v.into_iter().map(|x| x.0).collect()
}
/// The sheets above row `i` (its parent's name, theirs...), outermost first, without the top sheet every row is under: "Power / Regulators".
pub fn path(sheets: &[Sheet], i: usize) -> String {
    let Some(mut d) = sheets.get(i).map(|s| s.depth) else { return String::new() };
    let mut up = vec![];
    for s in sheets[..i].iter().rev() {
        if s.depth < d { d = s.depth; if d == 0 { break } up.push(s.name.as_str()); }
    }
    up.reverse(); up.join(" / ")
}
/// The highlighted row after a move of `d` from `ix` (None: from the row on show) in `n` rows, wrapping round.
pub fn step(ix: Option<usize>, here_at: Option<usize>, d: i32, n: usize) -> usize {
    if n == 0 { return 0 }
    match ix.or(here_at) { Some(i) => (i as i32 + d).rem_euclid(n as i32) as usize, None => if d < 0 { n - 1 } else { 0 } }
}
/// The row highlighted as drawn: the one the keys chose, else the sheet on show when no search narrows the list, else the first.
pub fn shown_ix(ix: Option<usize>, rows: &[usize], here: usize) -> Option<usize> {
    if rows.is_empty() { return None }
    Some(ix.map_or_else(|| rows.iter().position(|&r| r == here).unwrap_or(0), |i| i.min(rows.len() - 1)))
}

fn ui(this: &mut Backplane, slot: usize) -> &mut SheetsUi { &mut this.screens.pv(slot).sheets }
fn query(ui: &SheetsUi, cx: &App) -> String { ui.find.as_ref().map(|f| f.read(cx).content.to_string()).unwrap_or_default() }
fn popover_id(slot: usize) -> &'static str {
    match slot {
        0 => "sheets",
        1 => "split-sheets",
        _ => "tile-sheets",
    }
}

/// Current schematic frame key and sheet list for canvas `slot`.
pub fn slot_frame_key(this: &Backplane, slot: usize) -> String {
    if slot >= 3 {
        if let Some(tid) = this.screens.plots.tile_for_slot(slot) {
            if let Some(k) = this.screens.plots.tile_keys(tid).first() { return k.clone(); }
        }
    }
    if slot == 1 {
        if let Some(k) = this.data["thread"]["viewer"]["panes"][0]["key"].as_str() {
            return k.to_string();
        }
    }
    this.screens.plot.frame.as_ref().map(|f| f.key.clone()).unwrap_or_default()
}

pub fn for_slot<'a>(this: &'a Backplane, slot: usize, frame_key: &str) -> (&'a [Sheet], &'a [(String, Vec<String>)]) {
    let tid = (slot >= 3).then(|| this.screens.plots.tile_for_slot(slot)).flatten();
    this.screens.plot.sheets_for(tid, frame_key)
}

/// Navigate schematic canvas `slot` to a target sheet (handling tile focus for docked panes,
/// preserving multi-instance ordinal, clearing stale selection, and guarding against double-click races).
pub fn open_sheet(this: &mut Backplane, slot: usize, target_idx: Option<usize>, mut file: String, frame_key: &str, cx: &mut Context<Backplane>) {
    if slot >= 3 {
        if file.is_empty() && target_idx == Some(0) {
            let (sh, _) = for_slot(this, slot, frame_key);
            if let Some(top) = sh.first().map(|s| s.file.clone()).filter(|s| !s.is_empty()) {
                file = top;
            }
        }
        if let Some(tid) = this.screens.plots.tile_for_slot(slot).map(str::to_owned) {
            if this.data["thread"]["viewer"]["layout"]["focus"] != tid.as_str() {
                let _ = this.tx.try_send(Command::Action("layout-focus".into(), serde_json::json!({"tile": tid}).to_string()));
            }
        }
        this.screens.plots.record_sheet_nav(slot, target_idx, file.clone(), frame_key.to_string());
    }
    let pv = this.screens.pv(slot);
    pv.sheets_open = false;
    pv.picked = None;
    pv.card = None;
    pv.lit.clear();
    pv.pending_dbl_sheet = None;
    pv.sheet_ordinal = target_idx;
    pv.navigating_from = Some((frame_key.to_string(), std::time::Instant::now()));
    let _ = this.tx.try_send(Command::Action("view-sheet".into(), file));
    cx.notify();
}

/// The button's press: open or shut the menu of pane `slot` (0 the Schematic page, 1 a Split's schematic, >=3 a tiled schematic).
pub fn toggle(this: &mut Backplane, slot: usize, window: &mut Window, cx: &mut Context<Backplane>) {
    let pid = popover_id(slot);
    let pv = this.screens.pv(slot);
    // the press that ends in this click shut the menu already (a press outside it, on this button): it stays shut
    if !pv.sheets_open && super::popover::just_shut(pid) { cx.notify(); return }
    let on = !this.screens.pv(slot).sheets_open;
    set_open(this, slot, on, Some(window), cx);
}
/// Open (an empty search, the sheet on show highlighted, the field focused when there is a window to focus it in) or shut the menu.
pub fn set_open(this: &mut Backplane, slot: usize, on: bool, window: Option<&mut Window>, cx: &mut Context<Backplane>) {
    this.screens.pv(slot).sheets_open = on;
    if !on { cx.notify(); return }
    if ui(this, slot).find.is_none() {
        let f = cx.new(|cx| Composer::one_row(cx, "AskInput"));
        // (popup_open: Up and Down move the highlighted row instead of the caret)
        f.update(cx, |i, _| { i.set_placeholder(&trs("Find a sheet")); i.popup_open = true; });
        // (only a change of the search draws the menu again: the field's caret is its own)
        cx.observe(&f, move |this, f, cx| { let q = f.read(cx).content.to_string(); let u = ui(this, slot); if q != u.q { u.q = q; u.ix = None; u.scroll.set_offset(point(px(0.), px(0.))); cx.notify(); } }).detach();
        cx.subscribe(&f, move |this, _, ev: &ComposerEvent, cx| match ev {
            ComposerEvent::Submit | ComposerEvent::PopupPick => {
                let q = ui(this, slot).q.clone();
                let key = slot_frame_key(this, slot);
                let rows = {
                    let (sh, _) = for_slot(this, slot, &key);
                    sheet_matches(sh, &q)
                };
                let u = ui(this, slot);
                if let Some(i) = shown_ix(u.ix, &rows, u.here) { let s = rows[i]; pick(this, slot, s, cx); }
            }
            ComposerEvent::PopupMove(d) => {
                let q = ui(this, slot).q.clone();
                let key = slot_frame_key(this, slot);
                let rows = {
                    let (sh, _) = for_slot(this, slot, &key);
                    sheet_matches(sh, &q)
                };
                let u = ui(this, slot);
                let at = shown_ix(u.ix, &rows, u.here);
                u.ix = Some(step(at, None, *d, rows.len()));
                if let Some(i) = u.ix { u.scroll.scroll_to_item(i); }
                cx.notify();
            }
            _ => {}
        }).detach();
        ui(this, slot).find = Some(f);
    }
    let key = slot_frame_key(this, slot);
    let count = for_slot(this, slot, &key).0.len();
    let u = ui(this, slot); u.ix = None; u.q.clear(); u.scroll.set_offset(point(px(0.), px(0.)));
    if let Some(f) = u.find.clone() {
        f.update(cx, |i, cx| i.set(String::new(), cx));
        if let Some(w) = window { if count > FIND_OVER { w.focus(&f.read(cx).focus_handle(cx)); } }
    }
    cx.notify();
}
/// Show sheet `i` in pane `slot` and shut the menu.
fn pick(this: &mut Backplane, slot: usize, i: usize, cx: &mut Context<Backplane>) {
    let key = slot_frame_key(this, slot);
    let file = {
        let (sh, _) = for_slot(this, slot, &key);
        action_file_for_slot(sh, i, slot)
    };
    open_sheet(this, slot, Some(i), file, &key, cx);
}
/// Escape while a Sheets menu is open shuts it. True when it took the key.
pub fn escape(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    let mut took = false;
    for pv in this.screens.plots.mounted() {
        if pv.sheets_open { pv.sheets_open = false; took = true; }
    }
    if took { cx.notify(); }
    took
}

/// Compact breadcrumb bar shown under the schematic header while viewing a sub-sheet (`here > 0`):
/// one-click Up button to the immediate parent, followed by clickable ancestor crumbs back to Top sheet.
pub fn breadcrumb_bar(cx: &mut Context<Backplane>, light: bool, slot: usize, sheets: &[Sheet], here: usize, frame_key: &str) -> Option<AnyElement> {
    if here == 0 || sheets.len() < 2 { return None; }
    let parent_idx = parent(sheets, here)?;
    let trail = ancestors(sheets, here);
    let c = |n: &str| theme::color(light, n);
    let label_of = |i: usize| -> String {
        if i == 0 {
            let n = sheets[0].name.trim();
            if n.is_empty() { trs("Top sheet") } else { n.to_string() }
        } else {
            sheets[i].name.clone()
        }
    };
    let parent_name = label_of(parent_idx);
    let parent_file = action_file_for_slot(sheets, parent_idx, slot);
    let fkey_up = frame_key.to_string();
    let up_btn = div().id(SharedString::from(format!("sheet-up-{slot}"))).flex().items_center().justify_center()
        .h(crate::scale::tpx(20.)).px_1().gap_1().cursor_pointer()
        .border_1().border_color(c("line")).bg(c("raise")).text_color(c("text"))
        .hover(|s| s.border_color(c("accent")).text_color(c("accent")))
        .tooltip(crate::keys::tip(&tf("gpui.mech.open.parent", &[("name", parent_name.clone().into())]), "", light))
        .child(crate::art::icon("arrow-up", 11., c("dim")))
        .on_click(cx.listener(move |this, _, _, cx| open_sheet(this, slot, Some(parent_idx), parent_file.clone(), &fkey_up, cx)));
    let mut crumbs = div().id(SharedString::from(format!("sheet-crumbs-{slot}"))).flex().items_center().gap_1().flex_1().min_w_0().overflow_hidden();
    let last_pos = trail.len().saturating_sub(1);
    for (pos, &idx) in trail.iter().enumerate() {
        if pos > 0 {
            crumbs = crumbs.child(crate::art::icon("chevron-right", 11., c("faint")));
        }
        let is_last = pos == last_pos;
        let lbl = label_of(idx);
        let el = div().id(SharedString::from(format!("sheet-crumb-{slot}-{idx}")))
            .min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
            .when(is_last, |d| d.flex_shrink_0().text_color(c("text")).font_weight(FontWeight::MEDIUM))
            .when(!is_last, |d| {
                let file = action_file_for_slot(sheets, idx, slot);
                let fkey = frame_key.to_string();
                let tip = tf("gpui.mech.open.parent", &[("name", lbl.clone().into())]);
                d.flex_shrink().text_color(c("dim")).cursor_pointer()
                    .hover(|s| s.text_color(c("accent")))
                    .tooltip(crate::keys::tip(&tip, "", light))
                    .on_click(cx.listener(move |this, _, _, cx| open_sheet(this, slot, Some(idx), file.clone(), &fkey, cx)))
            })
            .child(lbl);
        crumbs = crumbs.child(el);
    }
    Some(div().id(SharedString::from(format!("sheet-bar-{slot}"))).flex_none()
        .h(crate::scale::tpx(26.)).flex().items_center().gap_2().px_2()
        .text_size(crate::scale::tpx(11.)).bg(c("panel")).border_b_1().border_color(c("rule"))
        .child(up_btn).child(crumbs).into_any_element())
}

/// The open menu of pane `slot` under its button: the search field (more than `FIND_OVER` sheets), then the rows, scrolling past its height.
/// Without a search the hierarchy is indented by depth; a search lists the matches flat, each after its parent path (dimmed), the words marked.
pub fn menu(cx: &mut Context<Backplane>, light: bool, slot: usize, sheets: &[Sheet], ui: &mut SheetsUi, here: usize) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    ui.here = here;
    let finding = sheets.len() > FIND_OVER;
    let q = if finding { query(ui, cx) } else { String::new() };
    let rows = sheet_matches(sheets, &q);
    let hi = shown_ix(ui.ix, &rows, here);
    let flat = !q.trim().is_empty();
    let pop = popover_id(slot);
    let id = match slot { 0 => "sheets".to_string(), 1 => "split-sheets".to_string(), s => format!("tile-sheets-{s}") };
    // (its rows are its children in order, so the scroll handle's item n is row n)
    let mut list = div().id(SharedString::from(format!("{id}-rows"))).flex().flex_col().flex_1().min_h_0().overflow_y_scroll().track_scroll(&ui.scroll).p_1();
    for (n, &i) in rows.iter().enumerate() {
        let sh = &sheets[i];
        let on = i == here;
        let up = if flat { path(sheets, i) } else { String::new() };
        let name = match (flat, super::palette::mark(&sh.name, &q)) {
            (true, Some(r)) => StyledText::new(sh.name.clone()).with_highlights([(r, HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() })]).into_any_element(),
            _ => sh.name.clone().into_any_element(),
        };
        let row_prefix = match slot { 0 => "sheet".to_string(), 1 => "split-sheet".to_string(), s => format!("tile-sheet-{s}") };
        list = list.child(div().id(SharedString::from(format!("{row_prefix}-{i}"))).flex().items_center().min_w_0().pr_2().py(px(3.)).cursor_pointer()
            .pl(px(6. + if flat { 0. } else { 12. * sh.depth.min(8) as f32 }))
            .border_l_2().border_color(if on { c("accent") } else { gpui::transparent_black().into() })
            .when(hi == Some(n), |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
            .text_color(c(if on { "accent" } else { "text" }))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().flex().items_center()
                .when(!up.is_empty(), |d| d.child(div().flex_shrink().min_w_0().overflow_hidden().text_ellipsis().text_color(c("dim")).child(format!("{up} / "))))
                .child(div().flex_shrink_0().child(name)))
            .on_click(cx.listener(move |this, _, _, cx| pick(this, slot, i, cx))));
    }
    if rows.is_empty() { list = list.child(div().px_2().py_1().text_color(c("dim")).child(trs("Nothing matches"))); }
    let field = ui.find.clone().filter(|_| finding).map(|f| div().id(SharedString::from(format!("{id}-find"))).m_1().px_2().py_1().bg(c("bg")).border_1().border_color(c("line")).child(f));
    div().id(SharedString::from(format!("{id}-list"))).mt(px(2.)).min_w(px(240.)).max_w(px(420.)).max_h(crate::scale::tpx(420.)).flex().flex_col()
        .text_size(crate::scale::tpx(12.)).bg(c("panel")).border_1().border_color(c("line")).shadow_lg().occlude()
        .on_mouse_down_out(cx.listener(move |this, _, _, cx| { this.screens.pv(slot).sheets_open = false; super::popover::shut(pop); cx.notify(); }))
        .children(field).child(list).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn multi_level() -> Vec<Sheet> {
        let rows = [
            "0\t0\tmain.kicad_sch\t/proj/main.kicad_sch",
            "1\t0\tPower\t/proj/sub/power.kicad_sch",
            "2\t0\tRegulators\t/proj/sub/reg.kicad_sch",
            "2\t1\tLoopBack\t/proj/main.kicad_sch",
            "1\t0\tChannel A\t/proj/ch.kicad_sch",
            "1\t0\tChannel B\t/proj/ch.kicad_sch",
        ].join("\n");
        let boxes = [
            "/proj/main.kicad_sch\t10 20 60 50\t70 20 120 50\t70 60 120 90",
            "/proj/sub/power.kicad_sch\t15 25 45 45\t50 25 80 45",
        ].join("\n");
        plot::sheet_rows_with_boxes(&rows, &boxes)
    }

    #[test]
    fn hit_child_picks_smallest_box_and_ignores_cycles() {
        let sheets = multi_level();
        // Top sheet children: Power [10..60, 20..50]mm, Channel A [70..120, 20..50]mm, Channel B [70..120, 60..90]mm
        assert_eq!(hit_child(&sheets, 0, 30_000.0, 35_000.0), Some(1));
        assert_eq!(hit_child(&sheets, 0, 90_000.0, 35_000.0), Some(4));
        assert_eq!(hit_child(&sheets, 0, 90_000.0, 75_000.0), Some(5));
        assert_eq!(hit_child(&sheets, 0, 5_000.0, 5_000.0), None);
        // Inside Power (index 1): Regulators [15..45, 25..45]mm hits; LoopBack (cycle) is ignored!
        assert_eq!(hit_child(&sheets, 1, 25_000.0, 35_000.0), Some(2));
        assert_eq!(hit_child(&sheets, 1, 65_000.0, 35_000.0), None);

        // Nested/overlapping boxes pick the smallest area box
        let overlap_rows = "0\t0\troot.kicad_sch\t/p/root.kicad_sch\n1\t0\tBig\t/p/big.kicad_sch\n1\t0\tSmall\t/p/small.kicad_sch";
        let overlap_boxes = "/p/root.kicad_sch\t0 0 100 100\t20 20 40 40";
        let ov = plot::sheet_rows_with_boxes(overlap_rows, overlap_boxes);
        assert_eq!(hit_child(&ov, 0, 30_000.0, 30_000.0), Some(2));
        assert_eq!(hit_child(&ov, 0, 5_000.0, 5_000.0), Some(1));
    }

    #[test]
    fn active_parent_ancestors_and_multi_instance_navigation() {
        let sheets = multi_level();
        // Top sheet
        assert_eq!(active(&sheets, "1|/proj|", None), 0);
        assert_eq!(parent(&sheets, 0), None);
        assert_eq!(ancestors(&sheets, 0), vec![0]);
        // Multi-level: Regulators -> Power -> main
        assert_eq!(active(&sheets, "1|/proj|/proj/sub/reg.kicad_sch", None), 2);
        assert_eq!(parent(&sheets, 2), Some(1));
        assert_eq!(parent(&sheets, 1), Some(0));
        assert_eq!(ancestors(&sheets, 2), vec![0, 1, 2]);
        assert_eq!(action_file(&sheets, 0), "");
        assert_eq!(action_file(&sheets, 1), "/proj/sub/power.kicad_sch");
        assert_eq!(action_file_for_slot(&sheets, 0, 0), "");
        assert_eq!(action_file_for_slot(&sheets, 0, 1), "");
        // Tiled panes (`slot >= 3`) preserve the tile's own top sheet path rather than sending ""
        assert_eq!(action_file_for_slot(&sheets, 0, 3), "/proj/main.kicad_sch");
        assert_eq!(action_file_for_slot(&sheets, 1, 3), "/proj/sub/power.kicad_sch");
        // Multi-instance Channel B (ordinal 5) stays selected when ordinal matches same file
        assert_eq!(active(&sheets, "1|/proj|/proj/ch.kicad_sch", Some(5)), 5);
        assert_eq!(active(&sheets, "1|/proj|/proj/ch.kicad_sch", Some(4)), 4);
        assert_eq!(active(&sheets, "1|/proj|/proj/ch.kicad_sch", Some(1)), 4);
    }

    #[test]
    fn card_target_resolves_relative_parent_and_windows_paths() {
        let sheets = multi_level();
        let card = plot::card("sheet;name=Power;file=sub/power.kicad_sch").unwrap();
        let (idx, file, label) = card_target(&card, &sheets, 0, "1|/proj|").unwrap();
        assert_eq!(idx, Some(1));
        assert_eq!(file, "/proj/sub/power.kicad_sch");
        assert_eq!(label, "Power");

        // Multi-instance card disambiguates by sheet name
        let ch_b = plot::card("sheet;name=Channel B;file=ch.kicad_sch").unwrap();
        let (idx, file, label) = card_target(&ch_b, &sheets, 0, "1|/proj|").unwrap();
        assert_eq!(idx, Some(5));
        assert_eq!(file, "/proj/ch.kicad_sch");
        assert_eq!(label, "Channel B");

        // Parent-relative sheet from inside /proj/sub/power.kicad_sch -> ../ch.kicad_sch
        let rel_up = plot::card("sheet;name=Shared;file=../ch.kicad_sch").unwrap();
        let (_, file, _) = card_target(&rel_up, &sheets, 1, "1|/proj|/proj/sub/power.kicad_sch").unwrap();
        assert_eq!(file, "/proj/ch.kicad_sch");

        // Escape outside project root is rejected
        let bad = plot::card("sheet;name=Evil;file=../../etc/evil.kicad_sch").unwrap();
        assert!(card_target(&bad, &sheets, 1, "1|/proj|/proj/sub/power.kicad_sch").is_none());

        // Windows paths
        let win_rows = "0\t0\tmain.kicad_sch\tC:\\proj\\main.kicad_sch\n1\t0\tIO\tC:\\proj\\sub\\io.kicad_sch";
        let win_boxes = "C:\\proj\\main.kicad_sch\t10 10 50 40";
        let win_sheets = plot::sheet_rows_with_boxes(win_rows, win_boxes);
        assert_eq!(hit_child(&win_sheets, 0, 25_000.0, 25_000.0), Some(1));
        let win_card = plot::card("sheet;name=IO;file=sub\\io.kicad_sch").unwrap();
        let (idx, file, _) = card_target(&win_card, &win_sheets, 0, "1|C:\\proj|").unwrap();
        assert_eq!(idx, Some(1));
        assert_eq!(file, "C:/proj/sub/io.kicad_sch");
    }
}
