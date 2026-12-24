//! The viewer panel beside the thread: the tabs the hub lists (`thread.viewer.choices`) and the page it has open.
//! Files (folder rows), Diff (the thread's changes) and Review (the report as Markdown, page chips) are drawn here from
//! the hub's rows; every press is the view action the row names. The board, schematic and 3D pages draw plot chunks
//! (screens::plot, next). Pure parsing below, tested; the element code only lays the rows out.
use super::timeline::{self, Reg};
use crate::{hub::Command, i18n::{t, tf, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use super::pane_header::{Controls, Header, Identity, Tool, Press, button, command, content, hint, picker, pane_header};

#[derive(Clone, Debug, PartialEq)]
pub struct Tab { pub label: String, pub value: String, pub on: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct Crumb { pub label: String, pub action: String, pub value: String, pub literal: bool }
impl Crumb {
    /// What the crumb says: the trail's first ("Project", "This thread's copy") in the person's language, a thread's name (`literal`) and a folder as they are.
    pub fn shown(&self) -> String { if self.value.is_empty() && !self.literal { trs(&self.label) } else { self.label.clone() } }
}
#[derive(Clone, Debug, PartialEq)]
pub struct FileRow { pub label: String, pub action: String, pub value: String, pub detail: String, pub kind: String, pub down: String }
#[derive(Clone, Debug, PartialEq)]
pub struct DiffLine { pub k: u32, pub t: String, pub old: String, pub new: String }
#[derive(Clone, Debug, PartialEq)]
pub struct DiffFile { pub name: String, pub status: String, pub lines: Vec<DiffLine> }

pub const MAX_ROWS: usize = 1000;

/// Open a viewer kind, or close the viewer with "": the phones' idempotent `view` action.
pub fn view_kind(kind: &str) -> Command { Command::Action("view".into(), kind.to_string()) }
/// An agent's show as the hub is told: a hub that says it answers show tokens (`viewer.showToken`) gets `view-show` with the kind, the whole path and
/// the token exactly as pushed (nothing dropped); any other hub gets plain `view` as before (the page, and the part only for a model).
pub fn show_command(viewer: &Value, kind: &str, path: &str, token: &str) -> Option<Command> {
    let (k, part) = shown(kind, path)?;
    if viewer["showToken"] == true && !token.is_empty() { return Some(Command::Action("view-show".into(), format!("{kind}\t{path}\t{token}"))) }
    Some(view_kind(&match part { Some(p) => format!("{k}\t{p}"), None => k }))
}
pub fn close() -> Command { view_kind("") }
/// A rail press (or its key) on a viewer kind: the kind the rail shows lit (the hub's page, or the one just pressed) shuts the viewer, as a press
/// on the web's shown tab did; any other kind opens. Still the idempotent `view` action either way, decided from what is on the screen.
pub fn rail_command(viewer: &Value, diff_on: bool, pending: Option<&str>, kind: &str) -> Command {
    let lit = !diff_on && (pending.is_some() || viewer["open"].as_str().map_or(false, |o| !o.is_empty())) && active_kind(viewer, pending) == kind;
    let cmd = if lit && !kind.is_empty() { close() } else { view_kind(kind) };
    if let Command::Action(_, k) = &cmd { PRESSED.with(|p| *p.borrow_mut() = Some((k.clone(), std::time::Instant::now()))); }
    cmd
}
/// The page a rail press just asked for ("" a close), until the hub's picture shows it (at most PRESS_WAIT): the pane opens (or shuts) at the press,
/// laid out as that page will be, instead of after the hub's round trip (11-05: a viewer opens at the moment of the press); a press from one open page
/// to another shows the new page loading at once, not the old page until the hub answers (a 0.16 report: the tab lit, its page came seconds later).
/// (the window's own thread: presses and pictures are both handled there)
thread_local! { static PRESSED: std::cell::RefCell<Option<(String, std::time::Instant)>> = const { std::cell::RefCell::new(None) }; }
pub fn pressed(now_open: &str) -> Option<String> {
    PRESSED.with(|p| { let mut g = p.borrow_mut();
    let Some((k, at)) = g.clone() else { return None };
    // answered (the hub shows that page, or shut it), or too old to be waiting still
    if at.elapsed() > PRESS_WAIT || (!k.is_empty() && opened_as(now_open, &k)) || (k.is_empty() && now_open.is_empty()) { *g = None; return None }
    Some(k) })
}
/// What the pane drew last: its page (with " pressed" while a press waits for the hub) and the loading line it shows ("" none): the e2e's `{"read":"pane"}`.
thread_local! { static DRAWN: std::cell::RefCell<(String, String)> = const { std::cell::RefCell::new((String::new(), String::new())) }; }
/* i18n-ok: an e2e script's read, never drawn */ pub fn drawn() -> String { DRAWN.with(|d| { let d = d.borrow(); format!("{}|{}", d.0, d.1) }) }
/// The hub said no: nothing is coming for the last press (its tab stops waiting).
pub fn forget_press() { PRESSED.with(|p| *p.borrow_mut() = None) }
/// Whether the hub's page `open` (its rail kind: `active_kind`) is what a press on `kind` asked for (a Files press may land on a file it opened).
fn opened_as(open: &str, kind: &str) -> bool { open == kind || (kind == "files" && matches!(open, "image" | "pdf" | "text")) }
/// How long a press waits for the hub to show its page before the pane gives way to what the hub shows (a cold board's first plot takes seconds).
pub const PRESS_WAIT: std::time::Duration = std::time::Duration::from_secs(12);
/// Open in KiCad on another machine: the hub starts KiCad on the thread's design (kicad/open.rs), on its own screen; offered while the viewer has
/// a board or schematic and this window cannot hold KiCad itself (pane_actions: where it can, Open in KiCad is the editor in the pane).
/// Open in KiCad names what the viewer draws (its key, `<kind>|<root>|<file>`; a split's first pane), so the hub opens exactly that.
pub fn kicad_open(viewer: &Value) -> Command { Command::Action("kicad-open".into(), shown_key(viewer)) }
pub fn shown_key(viewer: &Value) -> String {
    let k = string(viewer, "key");
    if !k.is_empty() && !k.starts_with("split|") { return k }
    arr(viewer, "panes").map(|p| string(p, "key")).find(|k| !k.is_empty()).unwrap_or(k)
}
/// The button's words. KiCad opens where the design is, on the hub's own machine: with a hub on another machine the button says whose screen.
pub fn kicad_open_label(hub_addr: Option<&str>, thread_machine: Option<&str>) -> String {
    // a thread of another machine (its mark names it) opens there, whichever hub the window is on
    if let Some(m) = thread_machine.filter(|m| !m.is_empty()) { return tf("gpui.c.kicad.open.on", &[("machine", m.into())]) }
    match hub_addr.map(|a| a.rsplit_once(':').map_or(a, |(h, _)| h)) {
        Some(h) if !h.is_empty() && !matches!(h, "127.0.0.1" | "localhost" | "[::1]") => tf("gpui.c.kicad.open.on", &[("machine", h.split('.').next().unwrap_or(h).into())]),
        _ => trs("Open in KiCad"),
    }
}
/// What the pane's bar offers for KiCad: the editor in this pane (Open in KiCad, then View), KiCad on the hub's own machine, or nothing.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum KicadOffer { Pane, There, None }
/// One button, never two: a window that can hold KiCad (`holds`: kicad_pane::local) opens it in the pane and has no button for a separate
/// KiCad app (not over a diff, which is no document to edit); one that cannot starts KiCad where the hub is, unless the pane is editing.
pub fn kicad_offer(design: bool, gerbers: bool, diff_on: bool, editing: bool, holds: bool) -> KicadOffer {
    if !design || gerbers { return KicadOffer::None }
    match holds { true if !diff_on => KicadOffer::Pane, false if !editing => KicadOffer::There, _ => KicadOffer::None }
}
/// The thread's project is an Altium one (the hub's `cad`): Open in Altium, no KiCad pane.
pub fn is_altium(viewer: &Value) -> bool { viewer["cad"] == "altium" }
pub fn has_design(viewer: &Value) -> bool { tabs(viewer).iter().any(|t| matches!(t.value.as_str(), "board" | "schematic")) }
/// #1347: whether a design page's own document is in the project, from the hub's `has` (#1349): Board and 3D the board, Schematic the
/// schematic. None where that is not known (`has` absent: another machine's thread, an older hub) or the page has no document of its
/// own: there everything stays as it was. Never a stat of the files here.
pub fn page_document(viewer: &Value, page: &str) -> Option<bool> {
    let has = viewer.get("has").filter(|h| h.is_object())?;
    match page { "board" | "3d" => Some(has["board"] == true), "schematic" => Some(has["schematic"] == true), _ => None } // i18n-ok: rail page kinds
}
/// Whether Open in KiCad is offered on `page` (#1347): only on a page with an editor of its own (Board, Schematic, 3D), and there only
/// while its document is in the project (KiCad would ask to create it over the app: #1326; `has` absent: as before, while the project has
/// a board or a schematic). Never on Files, Review, Mech, Browser, Split: since KiCad was embedded (Nov 11) it opens only over a design
/// page, and the control the tab bar's removal (25c7d352a) left on every page was a press that did nothing.
pub fn edit_design(viewer: &Value, page: &str) -> bool {
    viewer["cad"] != "tscircuit" && matches!(page, "board" | "schematic" | "3d") && page_document(viewer, page).unwrap_or_else(|| has_design(viewer)) // i18n-ok: rail page kinds
}
/// Where an Edit asked for from `page` goes (#1347: a context menu's, the boards menu's, a script's, one kept until the viewer's
/// picture): `Here` on a design page; from a page with no editor of its own, `To` the design page whose document the project has (the
/// Board, or the Schematic of a project without one; `has` absent: the Board, as before), or `Nothing` when it has neither.
#[derive(Debug, PartialEq)]
pub enum EditGo { Here, To(&'static str), Nothing }
pub fn edit_go(viewer: &Value, page: &str) -> EditGo {
    if matches!(page, "board" | "schematic" | "3d") { return EditGo::Here } // i18n-ok: rail page kinds
    let Some(has) = viewer.get("has").filter(|h| h.is_object()) else { return EditGo::To("board") }; // i18n-ok: rail page kind
    if has["board"] == true { EditGo::To("board") } else if has["schematic"] == true { EditGo::To("schematic") } else { EditGo::Nothing } // i18n-ok: rail page kinds
}

fn arr<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> { v[k].as_array().into_iter().flatten() }
pub fn tabs(viewer: &Value) -> Vec<Tab> { arr(viewer, "choices").map(|c| Tab { label: string(c, "label"), value: string(c, "value"), on: c["on"].as_bool().unwrap_or(false) }).collect() }
pub fn crumbs(files: &Value) -> Vec<Crumb> { arr(files, "trail").map(crumb).collect() }
pub fn crumb(c: &Value) -> Crumb { Crumb { label: string(c, "label"), action: string(c, "action"), value: string(c, "value"), literal: c["literal"] == true } }
pub fn file_rows(files: &Value) -> Vec<FileRow> { arr(files, "rows").map(|r| FileRow { label: string(r, "label"), action: string(r, "action"), value: string(r, "value"), detail: string(r, "detail"), kind: string(r, "kind"), down: string(r, "down") }).collect() }
pub fn diff_files(diff: &Value) -> Vec<DiffFile> {
    arr(diff, "files").map(|f| DiffFile { name: string(f, "name"), status: string(f, "status"),
        lines: arr(f, "lines").map(|l| DiffLine { k: l["k"].as_u64().unwrap_or(0) as u32, t: string(l, "t"), old: string(l, "o"), new: string(l, "n") }).collect() }).collect()
}
/// The sign and the kind of colour a diff line takes: 1 added, 2 removed, 4 a hunk header, the rest context.
pub fn diff_sign(k: u32) -> &'static str { match k { 1 => "+", 2 => "-", _ => " " } }

/// The kind the viewer shows: the hub's marked tab, or the one just pressed until the hub answers. A page with no tab of its own (Split,
/// Browser) is its open kind; a file opened from Files is Files'.
pub fn active_kind(viewer: &Value, pending: Option<&str>) -> String {
    pending.map(str::to_string).or_else(|| tabs(viewer).into_iter().find(|t| t.on).map(|t| t.value))
        .unwrap_or_else(|| match viewer["open"].as_str().unwrap_or("") { "image" | "pdf" | "text" => "files".into(), "board" if viewer["gerbers"] == true => "gerbers".into(), o => o.to_string() })
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Part {
    pub label: String, pub value: String, pub on: bool,
    /// What the hub's catalog (host solidcraft/catalog.rs) says the file is: `role` (assembly, subassembly, part, model, broken, export,
    /// variant, file), its word (`kind`), its icon, its picker group, a line about it (`note`), its folder, and whether its group is folded.
    pub role: String, pub kind: String, pub icon: String, pub group: String, pub note: String, pub dir: String, pub folded: bool,
}
/// The Mechanical page's parts (`viewer.mech.parts`): a press is `mech-part value`.
pub fn mech_parts(viewer: &Value) -> Vec<Part> { arr(&viewer["mech"], "parts").map(part_of).collect() }
fn part_of(p: &Value) -> Part {
    Part { label: string(p, "label"), value: string(p, "value"), on: p["on"].as_bool().unwrap_or(false), role: string(p, "role"), kind: string(p, "kind"), icon: string(p, "icon"),
        group: string(p, "group"), note: string(p, "note"), dir: string(p, "dir"), folded: p["folded"].as_bool().unwrap_or(false) }
}

/// A row of the Mech picker: a group's heading (its word, how many, whether it is folded now and can be opened) or a file.
#[derive(Clone, Debug, PartialEq)]
pub enum PickRow { Head { label: String, count: usize, shut: bool, foldable: bool }, Item(Part), More(usize) }
/// The most files a group lists before "type to find the rest" (a build folder can hold hundreds).
pub const PICK_GROUP_MAX: usize = 120;
/// The picker's rows in the hub's order: each group under its heading; a folded group (exports, build outputs) shows its heading only
/// until opened, except while a search is typed (every match shows). Groups with no match are left out.
pub fn pick_rows(viewer: &Value, query: &str, opened: &std::collections::HashSet<String>) -> Vec<PickRow> {
    group_parts(mech_parts(viewer),query,opened)
}

fn group_parts(source:Vec<Part>, query:&str, opened:&std::collections::HashSet<String>) -> Vec<PickRow> {
    let q = query.trim().to_lowercase();
    let parts: Vec<Part> = source.into_iter().filter(|p| q.is_empty() || p.value.to_lowercase().contains(&q) || p.label.to_lowercase().contains(&q) || p.kind.to_lowercase() == q).collect();
    let mut out = vec![]; let mut i = 0;
    while i < parts.len() {
        let g = parts[i].group.clone(); let j = parts[i..].iter().position(|p| p.group != g).map_or(parts.len(), |k| i + k);
        // exports and build outputs stay folded under their heading (with how many match) while a search is typed too: the designs lead
        let foldable = parts[i].folded;
        let shut = foldable && !opened.contains(&g) && !parts[i..j].iter().any(|p| p.on);
        if !g.is_empty() { out.push(PickRow::Head { label: g.clone(), count: j - i, shut, foldable }); }
        if !shut {
            out.extend(parts[i..j].iter().take(PICK_GROUP_MAX).cloned().map(PickRow::Item));
            if j - i > PICK_GROUP_MAX { out.push(PickRow::More(j - i - PICK_GROUP_MAX)); }
        }
        i = j;
    }
    out
}
/// A path cut in its middle to `max` characters ("mech/…/deep/part.sc"), keeping the file's name whole.
pub fn middle(path: &str, max: usize) -> String {
    let n = path.chars().count(); if n <= max || max < 8 { return path.to_string() }
    let keep_end = path.rsplit('/').next().map_or(max / 2, |f| f.chars().count() + 1).min(max - 4).max(max / 2);
    let head: String = path.chars().take(max - keep_end - 1).collect(); let tail: String = path.chars().skip(n - keep_end).collect();
    format!("{head}…{tail}")
}
/// A Mech file the hub names (`trail`, `links`, `usedBy` rows): its path, word and icon.
#[derive(Clone, Debug, PartialEq)]
pub struct Ref { pub value: String, pub label: String, pub kind: String, pub role: String, pub icon: String, pub state: String, pub uses: u64 }
pub fn mech_refs(mech: &Value, key: &str) -> Vec<Ref> {
    arr(mech, key).map(|r| Ref { value: string(r, "value"), label: string(r, "label"), kind: string(r, "kind"), role: string(r, "role"), icon: string(r, "icon"),
        state: string(r, "state"), uses: r["uses"].as_u64().unwrap_or(0) }).collect()
}

/// The 3D page may be shown only when the model it holds is the source the viewer asks for (`viewer.key`): one page serves every thread, so a
/// switched thread or a new part waits for its own frame instead of showing the last model.
pub fn solid_ready(want: &str, have: &str) -> bool { want.is_empty() || want == have }
/// Whether `view` draws the 3D page for this thread (3D or Split, the pane open, no diff over it): when not, the page is put away
/// (SolidPage::put_away: its pictures leave the GPU's atlas). Desktop Mech uses SolidCraft instead of SolidPage.
pub fn shows_solid(thread: &Value) -> bool { is_open(thread) && !thread["diff"].is_object() && match thread["viewer"]["open"].as_str() { Some("3d" | "split") => true, Some("mech") => mech_native(thread), _ => false } }

/// An agent's viewer_show (`kind`, `path`) as the page to open and, for a model, the part on it: Some((view kind, part)). A kind the viewer has no page for is ignored.
pub fn shown(kind: &str, path: &str) -> Option<(String, Option<String>)> {
    let l = path.to_ascii_lowercase();
    let model = crate::viewers::solidcraft_pane::is_cad_file(&l);
    let k = match kind { "board" | "pcb" => "board", "schematic" | "sch" => "schematic", "3d" if model => "mech", "3d" => "3d", "mech" | "split" | "browser" | "files" | "review" | "gerbers" => kind,
        "" if l.ends_with(".kicad_pcb") || l.ends_with(".pcbdoc") => "board", "" if l.ends_with(".kicad_sch") || l.ends_with(".schdoc") => "schematic", "" if model => "mech", _ => return None };
    Some((k.to_string(), (k == "mech" && model).then(|| path.to_string())))
}

/// Whether this picture uses the stored multi-tile renderer. Main's Split page has its own renderer.
pub fn is_tiled(viewer: &Value) -> bool {
    // Older hubs emitted split limits only for a stored multi-tile layout.
    viewer["tiled"].as_bool().unwrap_or_else(|| viewer["splitLimits"].is_object())
}


/// Whether the panel is open: a viewer page is on, or the thread has a diff.
/// Whether the pane is up: a page the hub has open, or a rail press it has not answered yet (`pane_page`): the pane opens and shuts at the press.
pub fn is_open(thread: &Value) -> bool { pane_page(thread, false).is_some() }
/// Whether the hub's picture has a page open (Diff included).
fn hub_open(thread: &Value) -> bool { thread["diff"].is_object() || thread["viewer"]["open"].as_str().map_or(false, |o| !o.is_empty()) }

/// A viewer page's bar, its first row: the thread header's height (head::ROW_H) and its structural rule (--rule), so the pane's line is the
/// one the sidebar's first row and the thread header draw across the window (the top bar's bottom + ROW_H). Its buttons are the header's
/// tools' height (head::BTN_H, `tall`), centred on that band.
pub fn bar(light: bool) -> Div {
    div().flex_shrink_0().h(crate::scale::tpx(super::head::ROW_H)).flex().items_center().gap_2().px_3().border_b_1().border_color(theme::color(light, "rule"))
}
/// The bar of a page whose buttons may not fit one line (Files, Diff, Review, Mech): one line on the header's band while they fit, else
/// it wraps and grows down from there (its first line stays on the band).
pub fn bar_wrap(light: bool) -> Div {
    div().flex_shrink_0().min_h(crate::scale::tpx(super::head::ROW_H)).flex().flex_wrap().items_center().gap_x_2().gap_y_1().px_3().py(px(3.5)).border_b_1().border_color(theme::color(light, "rule"))
}
/// A button of a viewer bar: the header's tool height, its content centred.
pub fn tall<E: Styled>(e: E) -> E { e.h(crate::scale::tpx(super::head::BTN_H)).flex().items_center().whitespace_nowrap() }

/// Shared visual primitives for calm, scannable viewer toolbars (matching `head.rs`).
pub(crate) fn toolbar_divider(light: bool) -> Div {
    div().w(px(1.)).h(crate::scale::tpx(14.)).flex_none().bg(theme::color(light, "line"))
}

pub(crate) fn active_tint_bg(light: bool) -> Rgba {
    let mut tint = theme::color(light, "accent");
    tint.a = if light { 0.12 } else { 0.18 };
    tint
}

pub(crate) fn active_tint_border(light: bool) -> Rgba {
    let mut bd = theme::color(light, "accent");
    bd.a = if light { 0.42 } else { 0.50 };
    bd
}

pub(crate) fn follow_dot(light: bool, on: bool) -> Div {
    let c = |n: &str| theme::color(light, n);
    if on {
        div().flex_none().size(px(6.)).rounded_full().bg(c("accent"))
    } else {
        div().flex_none().size(px(6.)).rounded_full().border_1().border_color(c("dim"))
    }
}

/// Recessed segmented-control track (used by `[ Viewer | KiCad ]` and `[ Preview | Edit | Diff ]`).
pub(crate) fn seg_track(light: bool, accent_border: bool) -> Div {
    let c = |n: &str| theme::color(light, n);
    div().flex().flex_shrink_0().items_center().h(crate::scale::tpx(super::head::BTN_H)).p(px(1.)).gap(px(1.))
        .border_1().border_color(if accent_border { active_tint_border(light) } else { c("line") })
        .bg(c(if light { "raise" } else { "view" }))
}

/// One segment inside `seg_track`. `accent_active` gives an unmistakable solid accent fill (e.g. live KiCad edit mode).
pub(crate) fn seg_item(light: bool, active: bool, accent_active: bool, el: Stateful<Div>) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    let el = el.h_full().px(px(7.)).flex().items_center().text_size(crate::scale::tpx(11.5)).line_height(crate::scale::tpx(14.)).whitespace_nowrap();
    if active && accent_active {
        el.bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::MEDIUM)
    } else if active {
        el.bg(c(if light { "on-accent" } else { "raise" }))
            .border_1().border_color(c("rule"))
            .text_color(c("text")).font_weight(FontWeight::MEDIUM)
    } else {
        el.text_color(c("dim"))
    }
}

fn btn(cx: &mut Context<Backplane>, light: bool, id: String, label: String, on: bool, cmd: Command) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let d = tall(div().id(SharedString::from(id)).px_2().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1());
    let d = if on {
        d.bg(active_tint_bg(light)).text_color(c("accent")).border_color(active_tint_border(light)).font_weight(FontWeight::MEDIUM)
    } else {
        d.border_color(gpui::transparent_black()).text_color(c("dim")).hover(|s| s.bg(c("raise")).text_color(c("text")))
    };
    let cmd = std::cell::RefCell::new(Some(cmd));
    d.child(label).on_click(cx.listener(move |this, _, _, cx| { if let Some(Command::Action(a, v)) = cmd.borrow().as_ref().map(|c| match c { Command::Action(a, v) => Command::Action(a.clone(), v.clone()), _ => Command::Page(String::new()) }) { if a == "studio-png" { this.studio_action("png",cx); return; } let _ = this.tx.try_send(Command::Action(a, v)); } cx.notify(); })).into_any_element()
}

/// Mech: a chip per part over the part's 3D; the bar stays on the header's line, and empty/loading states sit centred in the pane body below it.
pub(crate) fn mech_controls(viewer: &Value) -> Vec<crate::pane_tool::PaneTool<Command>> {
    use crate::pane_tool::PaneTool;
    let mut controls: Vec<_> = mech_parts(viewer).into_iter().enumerate().map(|(i, part)| {
        let mut tool = PaneTool::new(format!("mech-part-{i}"), part.label, Command::Action("mech-part".into(), part.value));
        tool.active = part.on;
        tool
    }).collect();
    controls.push(PaneTool::new("mech-refresh", trs("Refresh"), Command::Action("mech-refresh".into(), String::new())));
    controls
}

/// A download the hub offers (`down`, a hub address, and `downName`): the Mech part on show (`viewer.mech`) or a part of its list.
pub fn down_of(v: &Value) -> Option<(String, String)> {
    let (u, n) = (string(v, "down"), string(v, "downName"));
    (!u.is_empty()).then(|| { let n = if n.is_empty() { u.rsplit(['/', '=']).next().unwrap_or("").to_string() } else { n }; (u, n) })
}
fn matching_parts(viewer: &Value, query: &str) -> Vec<Part> {
    let query = query.trim().to_lowercase();
    mech_parts(viewer).into_iter().filter(|part| part.value.to_lowercase().contains(&query)
        || part.label.to_lowercase().contains(&query)).collect()
}

fn pick_part(app: &mut Backplane, value: String, cx: &mut Context<Backplane>) {
    app.screens.plots[0].part_search = None; app.screens.plots[0].mech_refs_open = false;
    let _ = app.tx.try_send(Command::Action("mech-part".into(), value));
    cx.notify();
}

fn shelf_key(app: &Backplane) -> String {
    let thread = &app.data["thread"];
    let id = string(&thread["project"],"id");
    if id.is_empty() { return String::new() }
    if let Some(p) = super::projects::find(&app.data,id.rsplit('|').next().unwrap_or("")) {
        return string(p,"id");
    }
    let full = string(thread,"id");
    let hub = full.rsplit_once('|').map_or("", |(h,_)| h);
    format!("{hub}\u{1f}{id}")
}

pub(super) fn sync_shelf(app:&mut Backplane) {
    let owner = shelf_key(app);
    let pv = &mut app.screens.plots[0];
    if pv.shelf_owner == owner { return }
    pv.shelf = app.local.mech_shelf.get(&owner).cloned().unwrap_or_default();
    pv.shelf_owner = owner;
    pv.mech_all = false;
    pv.part_search = None;
}

pub(super) fn ask_model(app:&mut Backplane, owner:&str, cx:&mut Context<Backplane>) {
    if owner.is_empty() || app.screens.projects.first_send.is_some() { return }
    let query = if let Some(pid) = app.project_page.as_deref() {
        if super::projects::find(&app.data,pid).is_none_or(|p|p["id"] != owner) { return }
        let current = &app.input.read(cx).content;
        if !current.is_empty() {
            if !current.starts_with(&t("gpui.mech.request")) && app.screens.projects.refused.is_empty() {
                app.screens.projects.refused = t("gpui.mech.draft").to_string();
            }
            app.want_focus = true;
            cx.notify();
            return
        }
        if app.screens.projects.refused == t("gpui.mech.draft").to_string() {
            app.screens.projects.refused.clear();
        }
        String::new()
    } else {
        if owner != shelf_key(app) || app.thread_source != "hub" { return }
        let pid = super::projects::resolve_pid(&app.data, &string(&app.data["thread"]["project"],"id"));
        if pid.is_empty() { return }
        let query = app.screens.plots[0].part_search.take().map(|f| f.read(cx).content.to_string()).unwrap_or_default();
        app.open_project(pid, cx);
        query
    };
    let request = format!("{} {}", t("gpui.mech.request"),query);
    app.screens.last_caret = request.len();
    app.input.update(cx, |input,cx| input.set(request,cx));
    app.want_focus = true;
    cx.notify();
}

// Older hubs have no onShelf bit. Keep their primary model accessible,
// and let the full catalog be searched regardless of visibility overrides.
fn shelf_parts(viewer:&Value, overrides:&std::collections::BTreeMap<String,bool>, all:bool) -> Vec<(Part,bool)> {
    let rows = arr(&viewer["mech"],"parts").collect::<Vec<_>>();
    let assembly = rows.iter().any(|r| r["role"] == "assembly");
    rows.into_iter().enumerate().filter_map(|(i,row)| {
        let part = part_of(row);
        let include = overrides.get(&part.value).copied().unwrap_or_else(||
            row["onShelf"].as_bool().unwrap_or(part.role == "assembly" || (!assembly && i == 0)));
        (all || include).then_some((part,include))
    }).collect()
}

pub(super) fn toggle_parts(app: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>) {
    use super::composer::{Composer, ComposerEvent};
    if app.screens.plots[0].part_search.take().is_some() || super::popover::just_shut("mech-picker") { cx.notify(); return }
    app.screens.plots[0].mech_all = false;
    let field = cx.new(|cx| Composer::one_row(cx, "AskInput"));
    field.update(cx, |f, _| f.set_placeholder(&trs("Name or path")));
    cx.observe(&field, |_, _, cx| cx.notify()).detach();
    cx.subscribe(&field, |app, field, event: &ComposerEvent, cx| {
        if matches!(event, ComposerEvent::Submit) {
            let pv = &app.screens.plots[0];
            let query = field.read(cx).content.trim().to_string();
            let parts = shelf_parts(&app.data["thread"]["viewer"],&pv.shelf,pv.mech_all || !query.is_empty());
            if let Some(part) = group_parts(parts.into_iter().map(|(p,_)|p).collect(), &query,&pv.mech_opened)
                .into_iter().find_map(|r| if let PickRow::Item(p)=r {Some(p)} else {None}) {
                pick_part(app, part.value, cx);
            }
        }
    }).detach();
    w.focus(&field.read(cx).focus_handle(cx));
    app.screens.plots[0].part_search = Some(field);
    cx.notify();
}

/// A hub-named icon, or `fallback` when the icon set lacks it.
fn icon_of(name: &str, fallback: &'static str, size: f32, color: Rgba) -> AnyElement { crate::art::icon(crate::art::icon_name(name).unwrap_or(fallback), size, color) }
/// A kind's word as a small mono tag ("ASSEMBLY"): what a file is said in words, never by colour alone.
fn kind_tag(light: bool, kind: &str, warn: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().flex_none().px(px(4.)).border_1().border_color(if warn { c("bad") } else { c("line") }).text_color(if warn { c("bad") } else { c("dim") })
        .font(crate::art::mono_font()).text_size(crate::scale::tpx(9.5)).child(trs(kind).to_uppercase()).into_any_element()
}

pub(super) fn exit_solidcraft(cx: &Context<Backplane>,light:bool) -> AnyElement {
    div().h(crate::scale::tpx(30.)).flex_none().flex().justify_end().bg(theme::color(light, "panel"))
        .child(div().id("solidcraft-full").flex().items_center().px_3().cursor_pointer().hover(|s| s.bg(theme::color(light,"raise")))
            .child(trs("Exit full screen")).on_click(cx.listener(|this, _, _, cx| this.solidcraft_set_full(false, cx)))).into_any_element()
}

fn mech_header(cx: &mut Context<Backplane>, light: bool, viewer: &Value, pv: &super::plotview::PlotView, mut header: Header, mut camera: Vec<Tool>) -> AnyElement {
    if SOLIDCRAFT_FULL.load(std::sync::atomic::Ordering::Relaxed) && camera.iter().any(|tool| tool.id == "solidcraft-full") {
        return exit_solidcraft(cx,light);
    }
    { let m = &viewer["mech"]; let file = string(m, "rel"); let name = file.rsplit('/').next().unwrap_or("").to_string();
      // no CAD file in the project: the title says so instead of "Source unavailable"
      if name.is_empty() && !string(m, "say").is_empty() && string(m, "say") != "Loading…" { header.identity.mech_file(&t("gpui.mech.empty.title"), "", ""); }
      else { header.identity.mech_file(&name, &string(m, "kind"), &file); } }
    // A single model can still be removed or restored.
    if !mech_parts(viewer).is_empty() {
        let popup = pv.part_search.as_ref().map(|field| {
            let c = |n: &str| theme::color(light, n);
            let query = field.read(cx).content.trim().to_string();
            let all = pv.mech_all || !query.is_empty();
            let parts = shelf_parts(viewer,&pv.shelf,all);
            let visible: std::collections::HashSet<_> = parts.iter().filter(|(_,on)|*on).map(|(p,_)|p.value.clone()).collect();
            let rows = group_parts(parts.into_iter().map(|(p,_)|p).collect(), &query,&pv.mech_opened);
            let downs: Vec<(String, Option<(String, String)>)> = arr(&viewer["mech"], "parts").map(|p| (string(p, "value"), down_of(p))).collect();
            // the folder most files are in: a row says its folder only when it is another one
            let usual = { let mut n: std::collections::HashMap<String, usize> = Default::default(); for p in mech_parts(viewer) { *n.entry(p.dir).or_default() += 1; } n.into_iter().max_by_key(|(_, c)| *c).map(|(d, _)| d).unwrap_or_default() };
            let mut list = div().id("mech-menu-list").flex().flex_col().max_h(px(440.)).overflow_y_scroll();
            let mut shown = 0;
            for row in rows {
                match row {
                    PickRow::Head { label, count, shut, foldable } => {
                        let g = label.clone();
                        list = list.child(crate::ui::with_rect(div().id(SharedString::from(format!("mech-group-{label}"))), || format!("mech-group-{label}")).flex().items_center().gap_1().px_2().pt(px(8.)).pb(px(3.))
                            .text_size(crate::scale::tpx(10.)).text_color(c("dim")).font(crate::art::mono_font())
                            .when(foldable, |d| d.cursor_pointer().hover(|s| s.text_color(c("text"))).child(crate::art::icon(if shut { "chevron-right" } else { "chevron-down" }, 10., c("dim")))
                                .on_click(cx.listener(move |app, _, _, cx| { let o = &mut app.screens.plots[0].mech_opened; if !o.remove(&g) { o.insert(g.clone()); } cx.notify(); })))
                            .child(trs(&label).to_uppercase()).child(div().text_color(c("faint")).child(count.to_string())));
                    }
                    PickRow::More(n) => { list = list.child(div().px_2().py_1().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(tf("gpui.mech.more", &[("n", (n as u64).into())]))); }
                    PickRow::Item(part) => {
                        shown += 1;
                        let value = part.value.clone();
                        // a part's right click: Download (its file, as the hub serves it)
                        let down = downs.iter().find(|(v, _)| *v == value).and_then(|(_, d)| d.clone());
                        let warn = part.role == "broken";
                        let on = visible.contains(&value);
                        let owner = pv.shelf_owner.clone();
                        let path = value.clone();
                        let sub = [if part.dir != usual { middle(&part.dir, 40) } else { String::new() }, part.note.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                        list = list.child(div().id(SharedString::from(format!("part-{value}"))).flex().items_center().gap_2().px_2().py(px(4.)).cursor_pointer()
                            .when_some(down, |d, (u, n)| d.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.ctx_open(e.position, vec![super::ctxmenu::download_item(&u, &n)], cx))))
                            .when(part.on, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                            .child(icon_of(&part.icon, "box", 14., if warn { c("bad") } else if part.on { c("accent") } else { c("dim") }))
                            .child(div().flex_1().min_w_0().flex().flex_col()
                                .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().text_size(crate::scale::tpx(12.)).when(part.on, |d| d.text_color(c("accent"))).child(part.label.clone()))
                                .when(!sub.is_empty(), |d| d.child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().text_size(crate::scale::tpx(10.5)).text_color(if warn { c("bad") } else { c("faint") }).child(sub))))
                            .when(!part.kind.is_empty(), |d| d.child(kind_tag(light, &part.kind, warn)))
                            .when(part.on, |d| d.child(crate::art::icon("check", 12., c("accent"))))
                            .when(!owner.is_empty(), |d| d.child(div().id(SharedString::from(format!("shelf-{value}")))
                                .flex().items_center().justify_center().size(px(26.)).rounded_sm().hover(|s|s.bg(c("panel")))
                                .tooltip(crate::keys::tip(&t(if on {"gpui.mech.hide"} else {"gpui.mech.pin"}),"",light))
                                .child(crate::art::icon(if on {"minus"} else {"plus"},14.,c("accent")))
                                .on_click(cx.listener(move |app,_,_,cx| {
                                    cx.stop_propagation();
                                    if owner != shelf_key(app) { return }
                                    app.local.mech_shelf.entry(owner.clone()).or_default().insert(path.clone(),!on);
                                    app.screens.plots[0].shelf.insert(path.clone(),!on);
                                    app.local.save();
                                    cx.notify();
                                }))))
                            .on_click(cx.listener(move |app, _, _, cx| pick_part(app, value.clone(), cx))));
                    }
                }
            }
            if shown == 0 { list = list.child(div().px_2().py_2().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(t(if all {"gpui.mech.nomatch"} else {"gpui.mech.emptyshelf"}))); }
            // what the search found, or the project in brief
            let summary = if query.is_empty() { String::new() } else { tf("gpui.mech.matches", &[("n", (shown as u64).into()), ("total", (mech_parts(viewer).len() as u64).into())]) };
            let menu = div().id("mech-menu").occlude().w(px(440.)).flex().flex_col()
                .p_1().border_1().border_color(c("line")).bg(c("panel"))
                .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                    app.screens.plots[0].part_search = None; super::popover::shut("mech-picker"); cx.notify();
                })).child(field.clone())
                .when(query.is_empty(), |menu| menu.child(div().id("mech-toggle-all").flex().p_2().cursor_pointer()
                    .text_size(crate::scale::tpx(12.)).text_color(c("accent")).hover(|s|s.bg(c("raise")))
                    .child(t(if all {"gpui.mech.onlyshelf"} else {"gpui.mech.allfiles"}))
                    .on_click(cx.listener(|app,_,_,cx| {
                        let pv = &mut app.screens.plots[0];
                        pv.mech_all = !pv.mech_all;
                        cx.notify();
                    }))))
                .when(!summary.is_empty(), |d| d.child(div().px_2().pt_1().text_size(crate::scale::tpx(10.5)).text_color(c("faint")).child(summary)))
                .child(list);
            div().absolute().left_0().top(crate::scale::tpx(28.)).child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(menu)).with_priority(3)).into_any_element()
        });
        header.identity.picker = Some((cx.entity().downgrade(), Press::MechParts, popup));
    }
    let refresh = command(cx, "mech-refresh", trs("Refresh"), false, "mech-refresh", String::new());
    camera.insert(0, refresh);
    // the part on show downloads as its file (the hub streams `/files/get`; screens/dlbar.rs)
    if let Some((u, n)) = down_of(&viewer["mech"]) {
        let mut down = button(cx, "mech-download", trs("Download"), Press::Download(u, n));
        down.icon = Some("download");
        camera.insert(1, down);
    }
    if !pv.shelf_owner.is_empty() {
        let mut add = button(cx,"mech-add",t("gpui.mech.ask"),Press::MechAdd(pv.shelf_owner.clone()));
        add.icon = Some("plus");
        camera.insert(0,hint(add,t("gpui.mech.ask"),""));
    }
    let head = pane_header(light, header.identity, camera, header.controls);
    match mech_strip(cx, light, viewer, pv) { Some(strip) => div().flex_none().flex().flex_col().child(head).child(strip).into_any_element(), None => head }
}

/// Under Mech's header: what the file on show is and where it sits. The way down from its top-level assembly (each step opens that
/// design: "back to the parent assembly"), the file's kind in words, the files it is built from and the designs that use it (a list that
/// opens each one), and a line about it; a design that does not open says why here, with the file, while the picker stays usable.
fn mech_strip(cx: &mut Context<Backplane>, light: bool, viewer: &Value, pv: &super::plotview::PlotView) -> Option<AnyElement> {
    let mech = &viewer["mech"];
    let rel = string(mech, "rel"); if rel.is_empty() { return None }
    // one file that holds nothing and nothing holds, opened fine: the header already says its name and kind
    if mech["single"] == true && mech["err"].as_str().unwrap_or("").is_empty() && arr(mech, "links").next().is_none() && arr(mech, "usedBy").next().is_none() { return None }
    let c = |n: &str| theme::color(light, n);
    let trail = mech_refs(mech, "trail"); let links = mech_refs(mech, "links"); let used = mech_refs(mech, "usedBy");
    let (kind, role, err, info) = (string(mech, "kind"), string(mech, "role"), string(mech, "err"), string(mech, "info"));
    let mut crumbs = div().id("mech-trail").flex().items_center().gap_1().flex_1().min_w_0().overflow_hidden();
    let n = trail.len();
    for (i, t) in trail.iter().enumerate() {
        let last = i + 1 == n;
        if i > 0 { crumbs = crumbs.child(crate::art::icon("chevron-right", 11., c("faint"))); }
        let value = t.value.clone();
        let el = crate::ui::with_rect(div().id(SharedString::from(format!("mech-crumb-{i}"))), || format!("mech-crumb-{i}")).flex().items_center().gap_1().min_w_0().flex_shrink()
            .child(icon_of(&t.icon, "box", 12., if last { c("accent") } else { c("dim") }))
            .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(t.label.clone()))
            .when(last, |d| d.flex_shrink_0().text_color(c("text")))
            .when(!last, |d| d.text_color(c("dim")).cursor_pointer().hover(|s| s.text_color(c("accent"))).tooltip(crate::keys::tip(&tf("gpui.mech.open.parent", &[("name", t.label.clone().into())]), "", light))
                .on_click(cx.listener(move |app, _, _, cx| pick_part(app, value.clone(), cx))));
        crumbs = crumbs.child(el);
    }
    if !kind.is_empty() { crumbs = crumbs.child(kind_tag(light, &kind, role == "broken")); }
    let count = links.len() + used.len();
    let refs_btn = (count > 0).then(|| {
        let missing = links.iter().filter(|l| l.state == "missing").count();
        let label = if !links.is_empty() { tf("gpui.mech.links", &[("n", (links.len() as u64).into())]) } else { tf("gpui.mech.usedin", &[("n", (used.len() as u64).into())]) };
        let open = pv.mech_refs_open && pv.mech_refs_rel == rel;
        let at = rel.clone();
        crate::ui::with_rect(div().id("mech-refs"), || "mech-refs".into()).relative().flex_none().whitespace_nowrap().flex().items_center().gap_1().px_2().h(crate::scale::tpx(20.)).border_1().border_color(c("line")).cursor_pointer()
            .when(open, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise"))).text_size(crate::scale::tpx(11.))
            .child(crate::art::icon("link", 11., c("dim"))).child(label)
            .when(missing > 0, |d| d.child(div().text_color(c("bad")).child(tf("gpui.mech.missing", &[("n", (missing as u64).into())]))))
            .child(crate::art::icon(if open { "chevron-up" } else { "chevron-down" }, 11., c("dim")))
            .on_click(cx.listener(move |app, _, _, cx| { let pv = &mut app.screens.plots[0]; pv.mech_refs_open = !(pv.mech_refs_open && pv.mech_refs_rel == at); pv.mech_refs_rel = at.clone(); cx.notify(); }))
            // below the button, its right edge on the button's: inside the pane, never over its header
            .when(open, |d| d.child(div().absolute().top(crate::scale::tpx(22.)).right_0().child(deferred(anchored().anchor(Corner::TopRight).snap_to_window_with_margin(px(8.)).child(mech_refs_menu(cx, light, &links, &used))).with_priority(3))))
    });
    // one row: where the file sits, what it is and holds (the line about it after the kind, dim), its linked files on the right
    if !info.is_empty() && err.is_empty() { crumbs = crumbs.child(div().flex_shrink().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_size(crate::scale::tpx(10.5)).text_color(c("faint")).child(info.clone())); }
    let row = div().flex().items_center().gap_2().px_3().py(px(4.)).text_size(crate::scale::tpx(12.)).child(crumbs).children(refs_btn);
    let note = if !err.is_empty() {
        // what happened in words, the reason (file, line) under it, and the ways on: back to the design shown before, the picker, again
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let detail = err.split_once(": ").map_or(err.clone(), |(_, d)| d.to_string());
        let back = mech["back"]["value"].as_str().filter(|v| !v.is_empty()).map(|v| (v.to_string(), string(&mech["back"], "label")));
        // the window below still holds the design shown before: said, so nobody edits it believing the header
        let still = back.as_ref().map(|(_, l)| tf("gpui.mech.broken.still", &[("name", l.clone().into())]));
        let act = |id: &'static str, label: String, primary: bool| crate::ui::compact_action().id(id).px_2().h(crate::scale::tpx(22.)).flex().items_center().border_1().cursor_pointer().text_size(crate::scale::tpx(11.5))
            .when(primary, |d| d.bg(c("accent")).border_color(c("accent")).text_color(c("on-accent"))).when(!primary, |d| d.border_color(c("line")).text_color(c("text")).hover(|s| s.bg(c("panel")))).child(label);
        let mut acts = crate::ui::action_row().gap_2().mt(px(6.));
        if let Some((value, label)) = back {
            acts = acts.child(crate::ui::with_rect(act("mech-back", tf("gpui.mech.broken.back", &[("name", label.into())]), true), || "mech-back".into())
                .on_click(cx.listener(move |app, _, _, cx| pick_part(app, value.clone(), cx))));
        }
        acts = acts.child(act("mech-other", t("gpui.mech.broken.other"), false).on_click(cx.listener(|app, _, w, cx| toggle_parts(app, w, cx))))
            .child(act("mech-retry", t("tools.retry"), false).on_click(cx.listener(|app, _, _, cx| { let _ = app.tx.try_send(Command::Action("mech-refresh".into(), String::new())); cx.notify(); })));
        Some(div().id("mech-error").flex().items_start().gap_2().px_3().py(px(7.)).bg(c("raise")).border_t_1().border_color(c("bad")).text_size(crate::scale::tpx(11.5))
            .child(crate::art::icon("circle-alert", 14., c("bad")))
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(div().text_color(c("text")).child(tf("gpui.mech.broken.head", &[("name", name.into())])))
                .child(div().mt(px(2.)).text_color(c("dim")).font(crate::art::mono_font()).text_size(crate::scale::tpx(10.5)).child(detail))
                .children(still.map(|t| div().mt(px(4.)).text_color(c("warn")).child(t)))
                .child(acts)).into_any_element())
    } else { None };
    Some(div().id("mech-strip").flex_none().flex().flex_col().border_b_1().border_color(c("rule")).child(row).children(note).into_any_element())
}
fn mech_refs_menu(cx: &mut Context<Backplane>, light: bool, links: &[Ref], used: &[Ref]) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut menu = div().id("mech-refs-menu").occlude().mt(px(4.)).w(px(360.)).max_h(px(420.)).overflow_y_scroll().p_1().border_1().border_color(c("line")).bg(c("panel"))
        .on_mouse_down_out(cx.listener(|app, _, _, cx| { app.screens.plots[0].mech_refs_open = false; cx.notify(); }));
    for (head, rows) in [(t("gpui.mech.in.assembly"), links), (t("gpui.mech.used.in"), used)] {
        if rows.is_empty() { continue }
        menu = menu.child(div().px_2().pt(px(6.)).pb(px(3.)).font(crate::art::mono_font()).text_size(crate::scale::tpx(10.)).text_color(c("dim")).child(format!("{} {}", head.to_uppercase(), rows.len())));
        for r in rows {
            let gone = r.state == "missing"; let value = r.value.clone();
            let tag = match r.state.as_str() { "missing" => t("gpui.mech.state.missing"), "stale" => t("gpui.mech.state.stale"), _ => r.kind.clone() };
            menu = menu.child(div().id(SharedString::from(format!("mech-ref-{}", r.value))).flex().items_center().gap_2().px_2().py(px(4.)).text_size(crate::scale::tpx(12.))
                .child(icon_of(if gone { "circle-x" } else { &r.icon }, "box", 13., if gone { c("bad") } else { c("dim") }))
                .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().when(gone, |d| d.text_color(c("faint"))).child(r.label.clone()))
                .when(r.uses > 1, |d| d.child(div().text_color(c("faint")).text_size(crate::scale::tpx(10.5)).child(format!("×{}", r.uses))))
                .when(!tag.is_empty(), |d| d.child(kind_tag(light, &tag, gone || r.state == "stale")))
                .when(!gone, |d| d.cursor_pointer().hover(|s| s.bg(c("raise"))).on_click(cx.listener(move |app, _, _, cx| pick_part(app, value.clone(), cx))))
                .when(gone, |d| d.tooltip(crate::keys::tip(&tf("gpui.mech.gone", &[("path", r.value.clone().into())]), "", light))));
        }
    }
    menu.into_any_element()
}

/// A row's icon by what it opens as.
pub fn file_icon(kind: &str) -> &'static str {
    match kind { "folder" => "folder", "board" => "circuit-board", "schematic" => "cpu", "3d" | "mech" | "cad" => "box", "image" => "image", "pdf" => "file-text", _ => "file" }
}
/// A file the viewer cannot open (listed only) is drawn dim, as the web does.
pub fn file_listed_only(kind: &str) -> bool { !matches!(kind, "folder" | "board" | "schematic" | "3d" | "mech" | "cad" | "image" | "pdf" | "text") }

/// diff.revert.confirm (i18n/en.msg)
/* i18n-ok: drawn through trs */ const REVERT_ASK: &str = "Put the files back as they were when this thread began? Every change shown below is undone, committed ones and new files too. Commits stay in git.";

/// Whether the Diff page has a change to act on. With none ("No changes since this thread began", or a folder that is no repository) there is
/// nothing to commit, push or put back: the buttons are not drawn (Commit then answered with git's "nothing to commit" and a failed push in the thread).
pub fn diff_changed(diff: &Value) -> bool { diff["files"].as_array().map_or(false, |f| !f.is_empty()) }

/// The Diff page's buttons as the harness's controls: (id, label, action, value); none while Diff is not on show.
pub fn diff_controls(diff: &Value) -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    if !diff.is_object() || !diff_changed(diff) { return vec![] }
    /* i18n-ok: the harness's control labels (ctl entries the e2e drivers press) */ let mut v = vec![("git-commit_push", "Commit & push", "git", "commit_push"), ("git-commit_push_pr", "PR", "git", "commit_push_pr"), ("revert-ask", "Revert", "revert", "ask")];
    /* i18n-ok: ctl labels */ if diff["reverting"] == true { v.push(("revert-confirm", "Revert", "revert", "confirm")); v.push(("revert-cancel", "Cancel", "revert-no", "")); }
    v
}

/// The room (px) the pane's controls take in a page's top right corner, left free by the 3D page's own floating tools.
pub const CORNER_ROOM: f32 = 182.0;
/// What the Boards menu's button adds to that room on 3D (its 260 px and the gap after it), so the view buttons wrap before it, never under it.
pub const BOARDS_ROOM: f32 = 266.0;
/// The pane's own controls, at the end of the page's toolbar row: where the page comes from (another machine's thread: "desktop: boards/x.kicad_pcb"),
/// Open in KiCad (while there is a board or schematic) and Close. They were the tab bar's; the rail picks the page now.
/// Explicit two-segment `[ Viewer | KiCad ]` mode switcher so the user always sees both modes and which one is active
/// (instead of a single button whose label flipped from "Open in KiCad" to "View"). Preserves `ui:Edit` and `ui:View` probe IDs.
pub(crate) fn kicad_mode_labels(editing: bool, pending: bool) -> (&'static str, &'static str, &'static str) {
    let kicad = if !editing && pending { "Opening…" } else { "KiCad" }; // i18n-ok: translated via trs() at call site
    let log_kind = if editing { "view" } else if pending { "opening" } else { "edit" };
    ("Viewer", kicad, log_kind) // i18n-ok: translated via trs() at call site
}

fn kicad_mode_switcher(cx: &mut Context<Backplane>, light: bool, editing: bool, pending: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (v_lbl, k_lbl, log_kind) = kicad_mode_labels(editing, pending);
    crate::viewers::kicad_pane::log_edit_label(log_kind);
    let view_seg = crate::ui::with_rect(div().id("kicad-mode-view"), || "ui:View".to_string());
    let edit_seg = crate::ui::with_rect(div().id("kicad-edit"), || "ui:Edit".to_string());
    let view_el = seg_item(light, !editing, false, view_seg)
        .when(editing, |d| d.cursor_pointer().hover(|s| s.bg(c("panel")).text_color(c("text"))))
        .tooltip(crate::keys::tip(&if editing { format!("{}\n{}", trs("Back to Backplane's viewer (KiCad stays open)"), t("viewer.tile.embedded")) } else { trs("View") }, "", light))
        .child(trs(v_lbl))
        .when(editing, |d| d.on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| { this.kicad_view(cx); })));
    let kicad_el = seg_item(light, editing, true, edit_seg)
        .when(!editing, |d| d.cursor_pointer().hover(|s| s.bg(c("panel")).text_color(c("text"))))
        .tooltip(crate::keys::tip(&trs("Edit in the real KiCad, here in the pane"), "", light))
        .child(trs(k_lbl))
        .when(!editing, |d| d.on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| { this.kicad_edit(cx); })));
    seg_track(light, editing).id("kicad-mode-switch")
        .child(view_el)
        .child(kicad_el)
        .into_any_element()
}

fn pane_actions(cx: &mut Context<Backplane>, light: bool, thread: &Value, target: Option<&super::attach::Target>, diff_on: bool, editing: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let viewer = &thread["viewer"];
    let mut row = div().flex().flex_shrink_0().items_center().gap_1().max_w_full();
    if let Some((_, o, hover)) = super::badge::place_text(&thread["mark"], "") {
        let t = super::badge::from_machine(&thread["mark"], &source(viewer, diff_on)); let col = c("dim");
        row = row.child(div().id("viewer-from").min_w_0().max_w(px(200.)).flex().items_center().gap(px(3.)).overflow_hidden().whitespace_nowrap().text_size(crate::scale::tpx(11.)).text_color(col).opacity(o)
            .tooltip(crate::keys::tip(&hover, "", light)).child(crate::art::icon("link", 11., col)).child(div().overflow_hidden().text_ellipsis().child(t)));
    }
    // Open in KiCad / View: the real KiCad in this pane (on the hub's own machine), or back to Backplane's viewer. A window that can hold
    // KiCad has this one button: the person pressed "Open in KiCad" for KiCad inside Backplane and got a separate KiCad app from the
    // button beside it (the editor's own window is its Pop out). The control keeps its id (ui:Edit), which the drivers press.
    // a Gerber set is no board to edit: no Open in KiCad (the embedded GerbView comes with bp.13)
    let gerbers = viewer["gerbers"] == true;
    // an Altium project (the hub says `cad`): its design opens in Altium on the hub's machine, never in a KiCad pane
    if is_altium(viewer) {
        if has_design(viewer) && !gerbers && !diff_on {
            row = row.child(div().id("altium-open").child(btn(cx, light, "altium-open".into(), t("gpui.c.altium.open"), false, kicad_open(viewer))).tooltip(crate::keys::tip(&t("gpui.c.altium.open.tip"), "", light)));
        }
        return row.child(close_button(cx, light)).into_any_element()
    }
    // EDA backend switcher on projects that have both KiCad and tscircuit
    let open_page = viewer["open"].as_str().unwrap_or("");
    if matches!(open_page, "board" | "schematic" | "3d" | "split") { // i18n-ok: rail page kinds
        if let Some(backends) = viewer["edaBackends"].as_array().filter(|a| a.len() > 1) {
            let active = viewer["edaActive"].as_str().unwrap_or("");
            for b in backends.iter().filter_map(Value::as_str) {
                let (id, label) = match b {
                    "kicad" => ("eda-kicad", "KiCad"), // i18n-ok: product name
                    "tscircuit" => ("eda-tscircuit", "tscircuit"), // i18n-ok: product name
                    _ => continue,
                };
                row = row.child(btn(cx, light, id.into(), label.into(), active == b, Command::Action("eda-pick".into(), b.into())));
            }
        }
    }
    // Follow agent: the thread's setting (the hub's), on Backplane's own viewer and over the embedded KiCad (host kicad/follow.rs `pane`)
    let mut has_leading = false;
    if viewer["follow"].is_object() && !diff_on && !gerbers {
        has_leading = true;
        let f = &viewer["follow"]; let on = f["on"] == true;
        let fmode = super::follow::mode();
        let say = if on && fmode == super::follow::Mode::Layer {
            trs("Following layer · view locked")
        } else {
            super::follow::line(f)
        };
        let next_follow = if on { "off" } else { "on" };
        let toggle = tall(div().id("follow-agent").px_2().gap(px(5.)).text_size(crate::scale::tpx(12.)).cursor_pointer().border_1())
            .when(on, |d| d.bg(active_tint_bg(light)).border_color(active_tint_border(light)).text_color(c("accent")).font_weight(FontWeight::MEDIUM))
            .when(!on, |d| d.border_color(gpui::transparent_black()).text_color(c("dim")).hover(|s| s.bg(c("raise")).text_color(c("text"))))
            .child(follow_dot(light, on))
            .child(t("gpui.follow.button"))
            .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("follow".into(), next_follow.into())); cx.notify(); }));
        row = row.child(crate::ui::with_rect(div().id("follow-agent-wrap").child(toggle), || "follow-agent".to_string()).tooltip(crate::keys::tip(&t("gpui.follow.button.tip"), "", light)));
        if on {
            let (mlabel, mtip) = match fmode {
                super::follow::Mode::Zoom => (trs("Zoom"), trs("Follow zooms to each edit. Click to keep your view and only switch layers.")),
                super::follow::Mode::Layer => (trs("Lock view"), trs("Follow keeps your view and only switches layers. Click to zoom to each edit.")),
            };
            let locked = fmode == super::follow::Mode::Layer;
            row = row.child(tall(div().id("follow-mode").px_2().border_1().cursor_pointer().text_size(crate::scale::tpx(11.5))
                .when(locked, |d| d.bg(active_tint_bg(light)).border_color(active_tint_border(light)).text_color(c("accent")).font_weight(FontWeight::MEDIUM))
                .when(!locked, |d| d.border_color(gpui::transparent_black()).text_color(c("dim")).hover(|s| s.bg(c("raise")).text_color(c("text"))))
                .tooltip(crate::keys::tip(&mtip, "", light))
                .child(mlabel)
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    let next = super::follow::toggle_mode();
                    if next == super::follow::Mode::Layer && this.data["thread"]["viewer"]["follow"]["paused"] == true {
                        let _ = this.tx.try_send(Command::Action("follow".into(), "resume".into()));
                    }
                    cx.notify();
                }))));
        }
        if !say.is_empty() {
            let paused = f["paused"] == true && fmode == super::follow::Mode::Zoom;
            row = row.child(div().id("follow-line").min_w_0().max_w(px(240.)).overflow_hidden().text_ellipsis().whitespace_nowrap().text_size(crate::scale::tpx(11.)).text_color(c(if paused { "warn" } else { "dim" })).child(say));
            if paused { row = row.child(btn(cx, light, "follow-resume".into(), t("gpui.follow.resume"), false, Command::Action("follow".into(), "resume".into()))); }
        }
    }
    let offer = kicad_offer(edit_design(viewer, viewer["open"].as_str().unwrap_or("")), gerbers, diff_on, editing, crate::viewers::kicad_pane::can_embed(target.map(|t| t.addr.as_str()), thread));
    if !gerbers && !diff_on && matches!(open_page, "board" | "3d" | "split") && page_document(viewer, open_page).unwrap_or_else(|| has_design(viewer)) { // i18n-ok: rail page kinds
        if has_leading { row = row.child(toolbar_divider(light).mx(px(2.))); }
        has_leading = true;
        row = row.child(btn(cx, light, "studio-png".into(), format!("{} PNG",t("native.image.render")), false, Command::Action("studio-png".into(), String::new()))); // i18n-ok: product name
    }
    if offer == KicadOffer::Pane {
        if has_leading { row = row.child(toolbar_divider(light).mx(px(2.))); }
        has_leading = true;
        let pending = crate::viewers::kicad_pane::edit_pending(crate::screens::attach::raw_id(thread["id"].as_str().unwrap_or("")));
        row = row.child(kicad_mode_switcher(cx, light, editing, pending));
    }
    // a window that cannot hold it (the hub on another machine, another machine's thread): KiCad opens there, and the button says on whose screen
    if offer == KicadOffer::There {
        if has_leading { row = row.child(toolbar_divider(light).mx(px(2.))); }
        has_leading = true;
        row = row.child(btn(cx, light, "kicad-open".into(), kicad_open_label(target.map(|t| t.addr.as_str()), thread["mark"]["name"].as_str()), false, kicad_open(viewer)));
    }
    if has_leading && !super::detach::is_detached() {
        row = row.child(toolbar_divider(light).mx(px(2.)));
    }
    row.child(close_button(cx, light)).into_any_element()
}
fn close_button(cx: &mut Context<Backplane>, light: bool) -> AnyElement {
    viewer_close(cx, light, None).into_any_element()
}

pub(crate) fn browser_header(app: &Backplane, cx: &mut Context<Backplane>, light: bool, tools: Vec<Tool>) -> AnyElement {
    let thread = &app.data["thread"];
    let header = make_header(cx, light, thread, app.screens.attacher.target.as_ref(), "browser", false);
    let leaf = &thread["viewer"]["layout"]["root"];
    let header = if leaf["type"] == "tile" && leaf["kind"] == "browser" {
        super::tile_menu::decorate(cx, light, thread, leaf, false, &app.screens.tile_menu, header)
    } else { header };
    pane_header(light, header.identity, tools, header.controls)
}

fn make_header(cx: &mut Context<Backplane>, light: bool, thread: &Value, target: Option<&super::attach::Target>, page: &str, diff: bool) -> Header {
    let facts = &thread["viewer"]["identity"];
    let identity = Identity::new(page, if facts["page"] == page { facts } else { &Value::Null });
    Header { identity, controls: Controls { tools: header_actions(cx, light, thread, target, diff, page),
        close: viewer_close(cx, light, Some(page)).into_any_element() } }
}

fn header_actions(cx: &Context<Backplane>, light: bool, thread: &Value, target: Option<&super::attach::Target>, diff_on: bool, page: &str) -> Vec<Tool> {
    let viewer = &thread["viewer"];
    let gerbers = viewer["gerbers"] == true;
    let addr = target.map(|t| t.addr.as_str());
    let mut tools = Vec::new();
    let status = |id, label: String, color| {
        content(id, label.clone(), div().text_size(crate::scale::tpx(11.)).text_color(theme::color(light, color))
            .max_w(px(200.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
    };
    if super::badge::place_text(&thread["mark"], "").is_some() {
        tools.push(status("viewer-from", super::badge::from_machine(&thread["mark"], &source(viewer, diff_on)), "dim"));
    }
    // Keep the remote machine attribution, but never offer design actions on a web page.
    if page == "browser" { return tools }
    if is_altium(viewer) {
        if has_design(viewer) && !gerbers && !diff_on {
            tools.push(hint(command(cx, "altium-open", t("gpui.c.altium.open"), false, "kicad-open", shown_key(viewer)), t("gpui.c.altium.open.tip"), ""));
        }
        return tools;
    }
    let open_page = viewer["open"].as_str().unwrap_or("");
    if matches!(open_page, "board" | "schematic" | "3d" | "split") { // i18n-ok: rail page kinds
        if let Some(backends) = viewer["edaBackends"].as_array().filter(|a| a.len() > 1) {
            let active = viewer["edaActive"].as_str().unwrap_or("");
            for b in backends.iter().filter_map(Value::as_str) {
                let (id, label) = match b {
                    "kicad" => ("eda-kicad", "KiCad"), // i18n-ok: product name
                    "tscircuit" => ("eda-tscircuit", "tscircuit"), // i18n-ok: product name
                    _ => continue,
                };
                tools.push(command(cx, id, label.into(), active == b, "eda-pick", b.into()));
            }
        }
    }
    // the rail's rare views, offered here instead of as rows of their own (the hub's `under`): Gerbers on the Board page (lit while the
    // set is on show; pressed again, the board), Simulate on the Schematic page — placed before Follow so page tools stay grouped together.
    let offered = |id: &str| viewer["rail"].as_array().is_some_and(|rows| rows.iter().any(|r| r["id"] == id && r["under"].is_string() && r["state"] != "disabled"));
    if !diff_on && viewer["open"] == "board" && offered("gerbers") {
        let mut tool = button(cx, "rail-gerbers", trs("Gerbers"), Press::Rail(if gerbers { "board" } else { "gerbers" }));
        tool.active = gerbers;
        tools.push(hint(tool, trs("Gerbers"), "G"));
    }
    if viewer["cad"] != "tscircuit" && !diff_on && viewer["open"] == "schematic" && offered("simulation") && crate::viewers::kicad_pane::rail_simulation(viewer, crate::viewers::kicad_pane::can_embed(addr, thread)).is_some() {
        tools.push(hint(button(cx, "rail-simulation", trs("Simulation"), Press::Simulate), trs("Simulation"), "I"));
    }
    let f = &viewer["follow"];
    if f.is_object() && !diff_on && !gerbers {
        let on = f["on"] == true;
        let fmode = super::follow::mode();
        tools.push(hint(command(cx, "follow-agent", t("gpui.follow.button"), on, "follow", if on { "off" } else { "on" }.into()), t("gpui.follow.button.tip"), ""));
        if on {
            let (mlabel, mtip) = match fmode {
                super::follow::Mode::Zoom => (trs("Zoom"), trs("Follow zooms to each edit. Click to keep your view and only switch layers.")),
                super::follow::Mode::Layer => (trs("Lock view"), trs("Follow keeps your view and only switches layers. Click to zoom to each edit.")),
            };
            let mut mbtn = button(cx, "follow-mode", mlabel, Press::FollowMode);
            mbtn.active = fmode == super::follow::Mode::Layer;
            tools.push(hint(mbtn, mtip, ""));
        }
        let say = if on && fmode == super::follow::Mode::Layer {
            trs("Following layer · view locked")
        } else {
            super::follow::line(f)
        };
        if !say.is_empty() {
            let paused = f["paused"] == true && fmode == super::follow::Mode::Zoom;
            tools.push(status("follow-line", say, if paused { "warn" } else { "dim" }));
            if paused { tools.push(command(cx, "follow-resume", t("gpui.follow.resume"), false, "follow", "resume".into())); }
        }
    }
    if !gerbers && !diff_on && matches!(open_page, "board" | "3d" | "split") && page_document(viewer, open_page).unwrap_or_else(|| has_design(viewer)) { // i18n-ok: rail page kinds
        tools.push(hint(button(cx, "studio-png", format!("{} PNG", t("native.image.render")), Press::StudioPng), format!("SexyRendr · {} PNG",t("native.image.render")), "")); // i18n-ok: product name
    }
    match kicad_offer(edit_design(viewer, viewer["open"].as_str().unwrap_or("")), gerbers, diff_on, false, crate::viewers::kicad_pane::can_embed(addr, thread)) {
        KicadOffer::Pane => {
            let pending = crate::viewers::kicad_pane::edit_pending(crate::screens::attach::raw_id(thread["id"].as_str().unwrap_or("")));
            let (_, _, log_kind) = kicad_mode_labels(false, pending);
            crate::viewers::kicad_pane::log_edit_label(log_kind);
            tools.push(hint(button(cx, "kicad-edit", if pending { trs("Opening…") } else { trs("Open in KiCad") }, Press::Edit), trs("Edit in the real KiCad, here in the pane"), ""));
        }
        KicadOffer::There => tools.push(command(cx, "kicad-open", kicad_open_label(addr, thread["mark"]["name"].as_str()), false, "kicad-open", shown_key(viewer))),
        _ => {}
    }
    tools
}

/// The pane's last controls: Pop out (or, in its own window, Dock back: detach.rs) and Close.
pub(crate) fn viewer_close(cx: &mut Context<Backplane>, light: bool, page: Option<&str>) -> AnyElement {
    // in its own window: no Close (it would leave the window blank) and no second Dock back (the window's bar has it)
    if super::detach::is_detached() { return div().into_any_element() }
    div().flex().flex_shrink_0().items_center().gap(px(2.)).child(super::detach::header_button(cx, light)).child(close_only(cx, light, page)).into_any_element()
}
fn close_only(cx: &mut Context<Backplane>, light: bool, page: Option<&str>) -> impl IntoElement {
    let c = |n: &str| theme::color(light, n);
    let button = div().id("viewer-close");
    let button = match page { Some(page) => crate::ui::with_rect(button, || format!("pane-close:{page}")), None => button };
    crate::ui::with_rect(button, || "ui:CloseViewer".to_string()).size(crate::scale::tpx(super::head::BTN_H)).flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(c("raise"))).tooltip(crate::keys::tip(&trs("Close the viewer"), "", light))
        .child(crate::art::icon("x", 14., c("dim"))).on_click(cx.listener(|this, _, _, cx| { this.screens.rail_pending = Some(String::new()); this.screens.rail_at = Some(std::time::Instant::now()); let _ = this.tx.try_send(close()); cx.notify(); }))
}
/// The 3D page's corner: the Boards menu (a project with several boards) before the pane's own controls.
fn with_boards(cx: &mut Context<Backplane>, light: bool, viewer: &Value, pv: &super::plotview::PlotView, actions: AnyElement) -> AnyElement {
    match crate::viewers::boards::picker(cx, light, viewer, &pv.boards) { Some(b) => div().flex().items_center().gap_1().child(b).child(actions).into_any_element(), None => actions }
}
/// A page drawn to its edges with the pane's controls over its top right corner.
fn in_corner(page: AnyElement, actions: AnyElement) -> AnyElement {
    div().relative().size_full().child(page).child(div().absolute().top_1().right_2().flex().justify_end().max_w(px(CORNER_ROOM + 440.)).child(actions)).into_any_element()
}
/// The 3D page before its first picture: the model's own ground (the viewer background setting, raster::Backdrop) with what it waits for and elapsed
/// seconds centred in its middle, so the picture replaces it in place instead of a line of text on the panel's ground.
fn model_loading(clock: &mut super::panestate::LoadingClock, load_key: &str, say: &str) -> AnyElement {
    let secs = clock.track_now(load_key);
    let line = super::panestate::loading_line(say, secs, 0);
    DRAWN.with(|d| { let mut d = d.borrow_mut(); if d.1.is_empty() { d.1 = line.clone(); } });
    super::panestate::view_on_backdrop(crate::viewers::raster::Backdrop::current(), &super::panestate::PaneState::loading(line), None)
}
/// A page in an empty, loading or error state: keeps the header bar at its normal height when `actions` is given, and centres the state in the pane body.
pub(crate) fn main_body<E: ParentElement + Styled>(body: E) -> E {
    crate::ui::with_rect(body, || "tile-body:main".into())
}

fn measured_body(body: AnyElement) -> AnyElement {
    if crate::art::rects_on() { main_body(div().flex_1().min_h_0().flex().flex_col()).child(body).into_any_element() } else { body }
}

fn pane_body_state(light: bool, st: &super::panestate::PaneState, actions: Option<AnyElement>, retry: Option<AnyElement>) -> AnyElement {
    let body = super::panestate::view(light, st, retry);
    match actions {
        Some(a) => div().size_full().flex().flex_col().child(a).child(measured_body(body)).into_any_element(),
        None => body,
    }
}

fn diff_page(cx: &mut Context<Backplane>, reg: &Reg, light: bool, diff: &Value, actions: Header) -> AnyElement {
    let header = pane_header(light, actions.identity, diff_tools(cx, diff), actions.controls);
    diff_body(cx, reg, light, diff, Some(header))
}

pub(super) fn diff_tools(cx: &Context<Backplane>, diff: &Value) -> Vec<Tool> {
    let mut tools = vec![];
    if diff_changed(diff) {
        for (id, label, action, value) in diff_controls(diff).into_iter().take(3) {
            tools.push(command(cx, id, trs(label), id == "revert-ask" && diff["reverting"] == true, action, value.into()));
        }
    }
    tools
}

/// The page's text as the file view's: selectable on the "outside" surface (timeline.rs `doc_down`), a drag over it moved by the window's handler.
fn doc_text<E: InteractiveElement>(cx: &mut Context<Backplane>, el: E) -> E {
    el.on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
        .on_mouse_move(cx.listener(|this, e, _, cx| this.doc_move(e, cx)))
}

/// Whether the Diff page keeps its header, bar and keys in place and scrolls its lines itself (the hub's page with something to show);
/// otherwise the pane scrolls it whole.
pub(super) fn diff_pinned(diff: &Value) -> bool {
    super::diffview::modelled(diff) && (diff_changed(diff) || diff["reverting"] == true || super::diffview::has_rows(diff))
}
pub(super) fn diff_body(cx: &mut Context<Backplane>, reg: &Reg, light: bool, diff: &Value, header: Option<AnyElement>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    // the hub's page model (files/codeview.rs): scopes, one column or two, hunks to stage, comments on their lines (diffview.rs)
    let modelled = super::diffview::modelled(diff);
    let bar = modelled.then(|| super::diffview::bar(cx, light, diff));
    if !diff_changed(diff) && diff["reverting"] != true && !(modelled && super::diffview::has_rows(diff)) {
        let sum = trs(&string(diff, "summary"));
        // the bar stays over "Nothing is staged": the way back to the other scopes
        let header = match (header, bar) { (Some(h), Some(b)) => Some(div().flex().flex_col().child(h).child(b).into_any_element()), (h, b) => h.or(b) };
        return pane_body_state(light, &super::panestate::PaneState::empty(sum, String::new()), header, None);
    }
    let mut col = div().flex().flex_col().text_size(crate::scale::tpx(12.));
    // the hub's page: its bar and keys stay put over the lines, which scroll under them (`diff_pinned`); the older page scrolls whole
    let pinned = modelled.then(|| div().flex_none().flex().flex_col().text_size(crate::scale::tpx(12.)).children(bar).child(super::diffview::keys_hint(light)));
    col = col.child(doc_text(cx, div().px_3().text_color(c("dim")).child(timeline::line_text(reg, light, trs(&string(diff, "summary")), ""))));
    // Revert asks first (Ui.revert): the diff stays on show while the person decides what to discard
    if diff["reverting"] == true {
        col = col.child(div().flex().flex_col().gap_2().px_3().py_2().bg(c("raise")).border_y_1().border_color(c("bad"))
            .child(div().text_color(c("text")).child(trs(REVERT_ASK)))
            .child(crate::ui::action_row().gap_2().child(btn(cx, light, "revert-confirm".into(), trs("Revert"), true, Command::Action("revert".into(), "confirm".into())))
                .child(btn(cx, light, "revert-cancel".into(), trs("Cancel"), false, Command::Action("revert-no".into(), String::new())))));
    }
    let mut budget = MAX_ROWS;
    if modelled {
        let lines = doc_text(cx, div().flex().flex_col()).child(super::diffview::lines(cx, reg, light, diff, &mut budget));
            // every line wraps to the page (one column) or to its column (two): a long line's changed end is never past the edge
        col = col.child(lines.w_full().min_w_0());
        if budget == 0 { col = col.child(div().px_3().py_1().text_color(c("dim")).child(trs("… the rest of the diff is not shown"))); }
        let scroll = main_body(div().id("diff-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&super::diffview::scroll_handle())).child(col); // (the page's keys scroll it: diffview.rs `key`)
        return div().size_full().flex().flex_col().children(header).children(pinned).child(scroll).into_any_element();
    }
    // the file headers and lines select and copy as the file view does, one line a row: the hub's `t` is the line without its +/- (pages.rs `parse`),
    // and the numbers and the sign are drawn beside it, no text of the file, so a copy pasted into an editor is the lines as they are
    let mut files = doc_text(cx, div().flex().flex_col());
    for f in diff_files(diff) {
        if budget == 0 { break; }
        files = files.child(div().flex().gap_2().px_3().py_1().mt_1().bg(c("raise")).border_y_1().border_color(c("line")).child(div().flex_1().truncate().child(timeline::line_text(reg, light, f.name.clone(), ""))).child(div().text_color(c("dim")).child(f.status.clone())).child(super::filesui::editor_button(cx,light,f.name.clone(),f.lines.iter().filter(|l| l.k==1).find_map(|l|l.new.parse().ok()).unwrap_or(1),1,false)));
        for l in &f.lines {
            if budget == 0 { break; } budget -= 1;
            let bg = match l.k { 1 => Some(theme::color(light, "ok")), 2 => Some(theme::color(light, "bad")), _ => None };
            let mut row = div().flex().gap_2().px_3().font(crate::art::mono_font());
            if let Some(mut b) = bg { b.a = 0.14; row = row.bg(b); }
            if l.k == 4 { row = row.text_color(c("accent")); }
            files = files.child(row.child(div().w(crate::scale::tpx(34.)).flex_none().text_color(c("faint")).child(if l.k == 2 { l.old.clone() } else { l.new.clone() })).child(div().w(crate::scale::tpx(10.)).flex_none().child(diff_sign(l.k))).child(div().flex_none().whitespace_nowrap().child(timeline::line_text(reg, light, l.t.clone(), ""))));
        }
    }
    // Only the code scrolls sideways. The summary and revert actions keep
    // the pane width, and every line shares one horizontal offset.
    col = col.child(div().id("diff-lines").min_w_0().overflow_x_scroll().flex()
        .child(files.flex_none().min_w_full()));
    if budget == 0 { col = col.child(div().px_3().py_1().text_color(c("dim")).child(trs("… the rest of the diff is not shown"))); }
    match header { Some(h) => div().flex().flex_col().child(h).child(main_body(col)).into_any_element(), None => col.into_any_element() }
}

/// One plot canvas: the frame it is given (or what the hub says instead) and, when `layers` is on, the hub's layer list beside it.
/// The viewer's boards (`viewer.boards`: label, path from the project's folder, on show).
/// What the pane shows, for its header beside the machine it comes from (`badge::from_machine`): the board on show, a file opened from Files,
/// the folder in Files, the Mech part, else the page's name.
pub fn source(viewer: &Value, diff_on: bool) -> String {
    if diff_on { return trs("Diff") }
    let open = viewer["open"].as_str().unwrap_or("");
    let on = boards(viewer).into_iter().find(|b| b.2).map(|b| b.1);
    // a key is `<n>|<root>|<file>`: a file opened from Files is its path
    let keyed = || string(viewer, "key").splitn(3, '|').nth(2).filter(|f| !f.is_empty() && !f.contains('|')).map(|f| f.rsplit('/').next().unwrap_or(f).to_string());
    let named = match open {
        "board" | "schematic" | "3d" => on.or_else(keyed),
        "files" => Some(crumbs(&viewer["files"]).iter().skip(1).map(|c| c.label.as_str()).collect::<Vec<_>>().join("/")).filter(|p| !p.is_empty()),
        "image" | "pdf" | "text" => Some(string(&viewer["file"], "name")).filter(|n| !n.is_empty()),
        "mech" => Some(string(&viewer["mech"], "rel")).filter(|n| !n.is_empty()),
        _ => None,
    };
    named.unwrap_or_else(|| tabs(viewer).into_iter().find(|t| t.on).map_or_else(|| open.to_string(), |t| trs(&t.label)))
}
pub fn boards(viewer: &Value) -> Vec<(String, String, bool)> {
    viewer["boards"].as_array().into_iter().flatten().map(|b| (string(b, "label"), string(b, "value"), b["on"].as_bool().unwrap_or(false))).collect()
}
/// A page whose plot has not come yet, laid out as it will be (its toolbar, the Boards/Layers/Fit row, the drawing's background) with what it waits for and
/// elapsed seconds centred in the middle: the plot then fills it in place, with no row arriving after it and nothing moving down.
fn plot_loading(cx: &mut Context<Backplane>, light: bool, slot: usize, viewer: &Value, pv: &mut super::plotview::PlotView, layers: bool, actions: Option<Header>, say: &str, load_key: &str, editing: bool, clock: Option<&mut super::panestate::LoadingClock>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut col = div().size_full().flex().flex_col();
    // (as plot_pane lays it out: one bar, Boards/Layers/Fit then the pane's controls; the history bar goes under it, histbar::under)
    let ghost = |label: &str| tall(div().px_2().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(trs(label)));
    let boards = if layers && slot == 0 { crate::viewers::boards::pane_tool(cx, light, viewer, &pv.boards) } else { None };
    if let Some(a) = actions {
        let mut tools: Vec<_> = boards.into_iter().collect();
        if layers { tools.extend([content("layers-loading", trs("Layers"), ghost("Layers")), content("fit-loading", trs("Fit"), ghost("Fit"))]); }
        col = col.child(pane_header(light, a.identity, tools, a.controls));
    }
    if editing {
        if slot == 0 { DRAWN.with(|d| d.borrow_mut().1 = say.to_string()); }
        return col.child(div().flex_1().min_h_0().bg(c("view")).flex().items_center().justify_center().text_color(c("faint")).child(say.to_string())).into_any_element();
    }
    let secs = match clock { Some(clk) => clk.track_now(load_key), None => pv.loading.track_now(load_key) };
    // waited past any plot's time: its watch never went out (Windows QA F2, 0.17). Said, with Retry (the presenter's "retry" sends the page's
    // watch again, forced), never a count that runs on; the main page counts again from its press
    if let Some(st) = super::panestate::stalled(secs) {
        if slot == 0 { DRAWN.with(|d| d.borrow_mut().1 = st.line.clone()); }
        let ready = super::panestate::retry_ready(pv.last_retry, std::time::Instant::now());
        let key = load_key.to_string();
        let retry = super::panestate::retry_btn(cx, light, format!("plot-stalled-retry-{slot}"), ready, move |this, cx| {
            let now = std::time::Instant::now();
            if !super::panestate::retry_ready(this.screens.plots[0].last_retry, now) { return }
            if this.tx.try_send(Command::Action("view".into(), "retry".into())).is_ok() {
                eprintln!("GPUI_LOG {}", serde_json::json!({"plot_stalled_retry": key}));
                this.screens.plots[0].last_retry = Some(now);
                this.screens.plots[0].loading.restart(&key);
                cx.notify();
            }
        });
        return col.child(measured_body(super::panestate::view(light, &st, Some(retry)))).into_any_element();
    }
    let line = super::panestate::loading_line(say, secs, 0);
    if slot == 0 { DRAWN.with(|d| d.borrow_mut().1 = line.clone()); }
    col.child(measured_body(super::panestate::view(light, &super::panestate::PaneState::loading(line), None))).into_any_element()
}
/// Called from the warm-handoff `if editing` branch with `origin/main`'s exact signature; passes `editing = true` explicitly down to `plot_pane_inner`.
fn plot_pane(cx: &mut Context<Backplane>, light: bool, slot: usize, open: &str, viewer: &Value, frame: Option<&super::plot::Frame>, pv: &mut super::plotview::PlotView, layers: bool, sheets: &[super::plot::Sheet], refs: &[(String, Vec<String>)], actions: Option<Header>) -> AnyElement {
    plot_pane_inner(cx, light, slot, open, viewer, frame, pv, layers, sheets, refs, actions, true, None, None, None, None)
}
pub(super) fn plot_pane_inner(cx: &mut Context<Backplane>, light: bool, slot: usize, open: &str, viewer: &Value, frame: Option<&super::plot::Frame>, pv: &mut super::plotview::PlotView, layers: bool, sheets: &[super::plot::Sheet], refs: &[(String, Vec<String>)], actions: Option<Header>, editing: bool, clock: Option<&mut super::panestate::LoadingClock>, retrying: Option<&std::collections::HashMap<String, std::time::Instant>>, last_retry: Option<std::time::Instant>, reg: Option<&Reg>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let gerbers = viewer["gerbers"] == true;
    let say = super::panestate::loading_for(open, gerbers);
    // the design history bar stays under a board or schematic while a version loads or cannot be shown (screens::histbar)
    let empty_msg = string(viewer, "empty");
    let hb = slot == 0 && layers && matches!(open, "board" | "schematic") && !gerbers; let vkey = string(viewer, "key");
    if !empty_msg.is_empty() && !editing {
        let st = super::panestate::PaneState::empty(trs(&empty_msg), trs(&string(viewer, "emptyNext")));
        if gerbers && viewer["gerbersVsBoard"] == true {
            let toggle = command(cx, "gerbers-vs-board", trs("vs board"), true, "view", "gerbers".into());
            return div().size_full().flex().flex_col().children(actions.map(|a| pane_header(light, a.identity, vec![toggle], a.controls))).child(super::panestate::view(light, &st, None)).into_any_element();
        }
        return pane_body_state(light, &st, actions.map(|a| pane_header(light, a.identity, vec![], a.controls)), None);
    }
    let load_key = format!("plot:{slot}:{open}:{vkey}");
    let Some(frame) = frame else { let el = plot_loading(cx, light, slot, viewer, pv, layers, actions, &say, &load_key, editing, clock); return super::histbar::under(cx, light, pv, &vkey, hb, el) };
    // the frame must be the source this viewer asks for: another project's board stays off the screen until its own plot arrives
    let mut want = string(viewer, "key");
    // a comparison on show is its own source: `diff\n<old>\n<live>` after the key; another page puts it away
    if let Some(cmp) = pv.compare.clone() { if cmp.base == want { want = format!("{want}{}", super::histbar::shown(&cmp)); } else { pv.compare = None; } }
    // (another version of the same file, or toggling Net-Color on the same board, keeps the last frame on the canvas until the new one arrives: no Loading blink)
    let same_board_mode = match (frame.key.strip_prefix("0|").or_else(|| frame.key.strip_prefix("5|")), want.strip_prefix("0|").or_else(|| want.strip_prefix("5|"))) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    if !want.is_empty() && !frame.key.is_empty() && frame.key != want && !same_board_mode && !super::histbar::same_file(&vkey, &frame.key, &want) { let el = plot_loading(cx, light, slot, viewer, pv, layers, actions, &say, &load_key, editing, clock); return super::histbar::under(cx, light, pv, &vkey, hb, el) }
    if !frame.none.is_empty() {
        if editing {
            let row = if actions.is_some() { bar(light) } else { div().flex().items_center().gap_2().px_3().py_2() };
            let el = row.child(div().flex_1().min_w_0().text_color(theme::color(light, "dim")).child(trs(&super::histbar::none_words(&frame.none)))).children(actions.map(|a| div().flex().items_center().child(a.controls.close))).into_any_element();
            return super::histbar::under(cx, light, pv, &vkey, hb, el);
        }
        let rk = if frame.key.is_empty() { want.clone() } else { frame.key.clone() };
        let now = std::time::Instant::now();
        // After a successful Retry enqueue, show "Trying again…" (elapsed after 1 s, bounded at 15 s) without clearing the error; only a frame for this exact source key clears it.
        if retrying.and_then(|r| r.get(&rk)).is_some_and(|since| !super::panestate::retry_expired(*since, now)) {
            let el = plot_loading(cx, light, slot, viewer, pv, layers, actions, &trs("Trying again…"), &format!("retry:{slot}:{rk}"), false, clock);
            return super::histbar::under(cx, light, pv, &vkey, hb, el);
        }
        let st = super::panestate::classify_none(&frame.none, frame.retryable, open, gerbers);
        let ready = super::panestate::retry_ready(last_retry.or(pv.last_retry), now);
        if st.retry && !ready {
            // Re-render once after the 1 s cooldown expires via the existing LoadingClock (no extra timer).
            match clock { Some(clk) => { clk.track_now("retry:cooldown"); } None => { pv.loading.track_now("retry:cooldown"); } }
        }
        // Retry re-sends the revision-specific watch with force:true when a history/comparison source is on screen, else the presenter's "retry" action.
        let retry = st.retry.then(|| {
            let rk = rk.clone();
            super::panestate::retry_btn(cx, light, format!("plot-retry-{slot}"), ready, move |this, cx| {
                let now = std::time::Instant::now();
                if !super::panestate::retry_ready(this.screens.plots[0].last_retry, now) { return }
                let sent = if slot == 0 {
                    super::histbar::retry_watch(this).unwrap_or_else(|| this.tx.try_send(Command::Action("view".into(), "retry".into())).is_ok())
                } else {
                    this.tx.try_send(Command::Action("view".into(), "retry".into())).is_ok()
                };
                if sent {
                    this.screens.plots[0].last_retry = Some(now);
                    this.screens.plot.retrying.insert(rk.clone(), now);
                    cx.notify();
                }
            })
        });
        let el = pane_body_state(light, &st, actions.map(|a| pane_header(light, a.identity, vec![], a.controls)), retry);
        // Empty Board/Schematic has nothing to compare or step through: hide the history bar (keep it on errors or missing history versions).
        let show_hb = hb && (st.kind != super::panestate::Kind::Empty || frame.none.starts_with("@bp.file-missing:"));
        return super::histbar::under(cx, light, pv, &vkey, show_hb, el);
    }
    if pv.focus.is_none() { pv.focus = Some(cx.focus_handle()); }
    let (w, h) = pv.bounds.map_or((480., 600.), |b| (f32::from(b.size.width), f32::from(b.size.height)));
    let view = super::plotview::ensure_view(pv, frame, w, h);
    // the probe the hub keeps for this board, lit on this source too (after a page switch, a reopening, a new frame)
    if !pv.markup.open {super::plotview::probe_sync(cx, slot, pv, &frame.key, viewer["probe"].as_str().unwrap_or(""));}
    let mut col = div().size_full().flex().flex_col();
    // the page's bar first (Boards, Layers, Fit, a schematic's Sheets, then the pane's controls at its end), what the page notes under it
    // (the design history bar is under the canvas, screens::histbar)
    let mut tools: Vec<Tool> = Vec::new();
    let note = string(viewer, "note");
    let note = (!note.is_empty()).then(|| div().px_3().py_1().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs(&note)));
    // Layers: the menu lists the layers this plot has; the hub's masks decide what the canvas draws
    let mut present = std::collections::BTreeMap::new();
    for ch in &frame.chunks {
        present.entry(ch.layer).or_insert_with(|| crate::viewers::ae_theme::layer_swatch_rgb(light, &frame.key, ch.layer, ch.color));
    }
    let strip = crate::viewers::layers::strip(viewer, &present);
    let net_color = viewer["netColor"] == true || crate::viewers::layers::is_net_color(&frame.key);
    let show_net_toggle = crate::viewers::layers::supports_net_color(&frame.key, gerbers);
    pv.present = strip.present;
    // Sheets: a schematic of several sheets opens a menu of them under the button (screens::sheets: the tree indented by depth, a search
    // field for a long list); a press shows that sheet, the root first
    if actions.is_some() && sheets.len() > 1 && open == "schematic" && layers {
        let here = super::sheets::current(sheets, &frame.key);
        let menu = if pv.sheets_open {
            let menu = super::sheets::menu(cx, light, 0, sheets, &mut pv.sheets, here);
            Some(div().absolute().left_0().top(crate::scale::tpx(super::head::BTN_H)).child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(menu)).with_priority(3)).into_any_element())
        } else { None };
        tools.push(picker(cx, "sheets-btn", tf("gpui.c.sheets.count", &[("n", sheets.len().into())]), pv.sheets_open, menu,
            Press::Sheets));
    }
    if layers {
        let mut leading = Vec::new();
        if slot == 0 { leading.extend(crate::viewers::boards::pane_tool(cx, light, viewer, &pv.boards)); }
        if !strip.rows.is_empty() {
            let mut layers = button(cx, "layers-btn", trs(&strip.head), Press::Layers);
            layers.icon = Some("layers");
            layers.active = pv.layers_open || strip.mode > 0;
            leading.push(hint(layers, trs("Layers: others as they are, dimmed, hidden"), &pv.layers_key));
        }
        leading.push(hint(button(cx, format!("plot-fit-{slot}"), trs("Fit"), Press::Fit(slot)), t("viewer.fit"), ""));
        tools.splice(0..0, leading);
        // a Gerber set: "vs board" (its copper, drills and outline against the board's: kicad/gerber/compare.rs), then where it is and how old (the plot's note)
        if viewer["gerbers"] == true {
            let on = viewer["gerbersVsBoard"] == true;
            tools.push(hint(command(cx, "gerbers-vs-board", trs("vs board"), on, "view", if on { "gerbers" } else { "gerbers\tboard" }.into()), trs("Mark where these Gerbers differ from the board: red on the board only, green in the Gerbers only"), ""));
            // the set in KiCad's own GerbView, where this runtime has it in process (embed-gerbview): Edit on the Board page, then the set
            let files: Vec<String> = viewer["gerberFiles"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(str::to_string)).collect()).unwrap_or_default();
            if !files.is_empty() && crate::viewers::kicad_pane::GERBVIEW.load(std::sync::atomic::Ordering::Relaxed) {
                tools.push(hint(button(cx, "gerbers-gerbview", trs("Open in GerbView"), Press::GerbView(files)), trs("Open these Gerbers in KiCad's GerbView, here in the pane"), ""));
            }
            // the marks told apart without colour too: the board's solid, the Gerbers' striped
            if on { tools.push(content("gerbers-legend", format!("{} · {}", trs("board only"), trs("Gerbers only")), div().id("gerbers-legend").flex_shrink_0().flex().items_center().gap_1().text_size(crate::scale::tpx(11.)).text_color(c("dim"))
                .child(div().size(px(9.)).bg(rgb(0xe5484d))).child(trs("board only"))
                .child(div().ml_1().w(px(9.)).h(px(9.)).flex().flex_col().justify_between().children((0..3).map(|_| div().h(px(2.)).bg(rgb(0x30a46c))))).child(trs("Gerbers only")))); }
            if frame.warn {
                let label = t("viewer.gerbers.older.board");
                tools.push(content("gerbers-warning", label.clone(), div().text_size(crate::scale::tpx(11.)).text_color(c("warn")).child(label)));
            }
        }
    }
    match actions {
        // one line on the header's band while it fits; in a pane too narrow for it (a panel docked at the side) the pane's controls go to a line of their own, no word cut
        Some(a) => {
            let identity = if viewer["gerbers"] == true { a.identity.with_set_note(&frame.note) } else { a.identity };
            col = col.child(pane_header(light, identity, tools, a.controls));
        }

        None => {}
    }
    col = col.children(note);
    if viewer["cad"] == "tscircuit" && frame.warn && !frame.note.is_empty() {
        col = col.child(div().px_3().py_2().bg(c("panel")).text_color(c("warn"))
            .text_size(crate::scale::tpx(12.)).child(frame.note.clone()));
    }
    if !gerbers && matches!(open,"board"|"schematic") && !editing {
        col=col.child(super::redline::toolbar(cx,slot,pv,light,&frame.key,crate::viewers::layers::masks(viewer)));
    }
    let mut area = div().relative().flex().flex_col().flex_1().min_h_0().child(super::plotview::canvas_el(cx, slot, pv.focus.clone(), light, gerbers, frame, view, crate::viewers::layers::masks(viewer)));
    if layers { if let Some(p) = crate::viewers::layers::panel_el(cx, slot, light, &strip, pv.layers_open, show_net_toggle, net_color, pv.layers_cap.unwrap_or(0.), &pv.layers_scroll) { area = area.child(p); } }
    if slot == 0 && crate::viewers::layers::is_net_color(&frame.key) { area = area.child(crate::viewers::layers::net_legend_el()); }
    // the card of the piece last tapped (Insp.card): what it is, then key = value rows; a tap on nothing, or Close, puts it away
    // a probed part placed on another sheet of the design: where it is, and a press to open that sheet (0.14's probe-away)
    if open == "schematic" {
        let r = viewer["probe"].as_str().and_then(super::plot::card).or_else(|| pv.card.clone()).and_then(|c| c.rows.iter().find(|x| x.0 == "ref" || x.0 == "symbol").map(|x| x.1.clone())).unwrap_or_default();
        if let Some(i) = super::plot::sheet_of(sheets, refs, &frame.key, &r) {
            let (say, file) = (if i == 0 { tf("gpui.c.probe.on.top", &[("ref", r.as_str().into())]) } else { tf("gpui.c.probe.on.sheet", &[("ref", r.as_str().into()), ("sheet", sheets[i].name.as_str().into())]) }, if i == 0 { String::new() } else { sheets[i].file.clone() });
            area = area.child(div().id(SharedString::from(format!("probe-away-{slot}"))).absolute().top_2().left_2().flex().items_center().gap_2().px_2().py_1().text_size(crate::scale::tpx(12.)).bg(c("panel")).border_1().border_color(c("accent")).occlude()
                .child(say)
                .child(div().id(SharedString::from(format!("probe-away-open-{slot}"))).px_2().border_1().border_color(c("line")).bg(c("raise")).cursor_pointer().hover(|s| s.bg(c("panel"))).child(trs("Open it"))
                    .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("view-sheet".into(), file.clone())); cx.notify(); }))));
        }
    }
    // Legacy Split's panes (slots 1 and 2) show the probe chip in their top bar; standalone (slot 0) and docked tiles (slot >= 3) show the bottom-left inspector card.
    if let Some(card) = pv.card.clone().filter(|_| !pv.markup.open && shows_pick_card(slot)) {
        area = area.child(pick_card_overlay(cx, reg, light, &slot.to_string(), Some(slot), &card));
    }
    col = col.child(area.when(slot == 0 && !editing, |d| main_body(d)));
    if hb { col = col.child(super::histbar::bar_el(cx, light, pv, &vkey)); }
    col.into_any_element()
}

/// Whether plot canvas `slot` renders its own floating bottom-left part/net inspector card.
/// Standalone pages (slot 0) and docked/tiled side-by-side panes (slot >= 3) show it; legacy Split panes (1, 2) use `split_bar`.
pub(super) fn shows_pick_card(slot: usize) -> bool { slot == 0 || slot >= 3 }

/// Resolve the part/net inspector card to overlay on a 3D board view (preferring a richer 2D card matching the probed ref when available).
pub(super) fn solid_probe_card(viewer: &Value, mounted_cards: impl IntoIterator<Item = super::plot::Card>) -> Option<super::plot::Card> {
    fn card_ref(c: &super::plot::Card) -> Option<&str> {
        c.rows.iter().find(|r| r.0 == "ref" || r.0 == "symbol").map(|r| r.1.as_str())
    }
    let base = super::plotview::probed_card(viewer)?;
    let want_ref = card_ref(&base).map(str::to_owned);
    let mut best = base;
    for cand in mounted_cards {
        if want_ref.as_deref().is_some() && card_ref(&cand) == want_ref.as_deref() && cand.rows.len() > best.rows.len() {
            best = cand;
        }
    }
    Some(best)
}

/// Shared bottom-left part/net inspector overlay for 2D board/schematic panes and 3D board panes. With the window's text registry (`reg`) its words
/// select and copy as a document's do; each row has a copy button under the pointer, the head one copies the whole card, and a part with a
/// datasheet or a part number gets Datasheet and Search part, opened in the system browser (issue #2581).
pub(super) fn pick_card_overlay(cx: &mut Context<Backplane>, reg: Option<&Reg>, light: bool, id_suffix: &str, slot: Option<usize>, card: &super::plot::Card) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    let words = probe_words(card);
    let full = std::iter::once(trs(&card.title)).chain(card.rows.iter().map(|(k, v)| format!("{}: {v}", trs(k)))).collect::<Vec<_>>().join("\n");
    let text = |s: String| -> AnyElement { match reg { Some(r) => timeline::line_text(r, light, s, ""), None => div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(s).into_any_element() } };
    let mut name = div().id(SharedString::from(format!("pick-name-{id_suffix}"))).flex_1().min_w_0().overflow_hidden().text_size(crate::scale::tpx(12.)).font_weight(FontWeight::BOLD).child(text(words.join(" · ")));
    if let Some(s) = slot {
        name = name.cursor_pointer().tooltip(crate::keys::tip(&trs("Bring it into view"), "", light))
            // a drag over the words selects them; only a press and release in place brings the part into view
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                if let ClickEvent::Mouse(m) = e { let d = m.up.position - m.down.position; if f32::from(d.x).abs() > 4. || f32::from(d.y).abs() > 4. { return } }
                super::plotview::bring_into_view(this, s); cx.notify();
            }));
    }
    let mut box_ = div().id(SharedString::from(format!("pick-card-{id_suffix}"))).absolute().left_2().bottom_2().max_w(px(300.)).flex().flex_col().gap(px(2.)).px_2().py_1().text_size(crate::scale::tpx(11.)).border_1().border_color(c("accent")).bg(c("panel")).occlude()
        .child(div().flex().items_center().gap_1().child(name)
            .child(super::copyable::button(light, format!("pick-copy-{id_suffix}"), full.clone(), super::copyable::Opts { word: false, always: true }, cx))
            /* i18n-ok: Esc is a key name */ .child(div().id(SharedString::from(format!("pick-close-{id_suffix}"))).flex_none().p(px(2.)).cursor_pointer().hover(|s| s.bg(c("raise"))).tooltip(crate::keys::tip(&trs("Clear"), "Esc", light)).child(crate::art::icon("x", 12., c("dim")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    for pv in this.screens.plots.mounted() { pv.card = None; pv.picked = None; pv.lit.clear(); }
                    super::plotview::keep_probe(this, None);
                    cx.notify();
                }))));
    for (k, v) in card_rows(card) {
        let shown = div().flex_1().min_w_0().child(text(v.clone()));
        box_ = box_.child(div().flex().gap_2().child(div().w(crate::scale::tpx(64.)).flex_none().whitespace_nowrap().overflow_hidden().text_color(c("dim")).child(trs(&k)))
            .child(div().flex_1().min_w_0().child(super::copyable::value(light, format!("pick-{k}-{id_suffix}"), shown, v, false, cx))));
    }
    let links = card_links(card);
    if !links.is_empty() {
        let mut row = div().flex().gap_1().pt(px(2.));
        for (i, (label, url)) in links.into_iter().enumerate() {
            let tip = url.clone();
            row = row.child(div().id(SharedString::from(format!("pick-link-{i}-{id_suffix}"))).flex().items_center().gap_1().px_1().border_1().border_color(c("line")).bg(c("raise")).cursor_pointer().hover(|s| s.bg(c("panel")))
                .tooltip(crate::keys::tip(&tip, "", light))
                .child(crate::art::icon(if label == CARD_DATASHEET { "file-text" } else { "search" }, 11., c("dim"))).child(trs(label))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| { cx.stop_propagation(); cx.open_url(&url) }));
        }
        box_ = box_.child(row);
    }
    match reg { Some(_) => doc_text(cx, box_), None => box_ }
}
/* i18n-ok: drawn through trs */ const CARD_DATASHEET: &str = "Datasheet";
/* i18n-ok: drawn through trs */ const CARD_SEARCH: &str = "Search part";
/// A part's card's links (issue #2581): its datasheet when the hub gave a web address for it, and a search for its LCSC number, else its part
/// number (the BOM's Search on Web).
pub fn card_links(card: &super::plot::Card) -> Vec<(&'static str, String)> {
    let get = |k: &str| card.rows.iter().find(|r| r.0 == k).map(|r| r.1.trim().to_string()).filter(|v| !v.is_empty());
    let mut v = vec![];
    if let Some(d) = get("datasheet").filter(|d| (d.starts_with("https://") || d.starts_with("http://")) && !d.contains(char::is_whitespace)) { v.push((CARD_DATASHEET, d)); }
    let search = match get("lcsc") {
        Some(l) => Some(format!("https://www.lcsc.com/search?q={}", super::mgmt_bom::url_encode_query(&l))),
        None => get("mpn").and_then(|m| super::mgmt_bom::web_search_url(&m, "")),
    };
    if let Some(u) = search { v.push((CARD_SEARCH, u)); }
    v
}

/// Board or schematic: the plot the hub sent for this file.
fn plot_page(cx: &mut Context<Backplane>, reg: Option<&Reg>, light: bool, open: &str, viewer: &Value, plot: &super::plot::Store, pv: &mut super::plotview::PlotView, actions: Header) -> AnyElement {
    let last_retry = pv.last_retry;
    plot_pane_inner(cx, light, 0, open, viewer, plot.frame.as_ref(), pv, true, &plot.sheets, &plot.sheet_refs, Some(actions), false, None, Some(&plot.retrying), last_retry, reg)
}

/// Split's panes by the words 0.14 kept (split.hide): "sch" the schematic, "pcb" the board, "3d" its 3D model.
/* i18n-ok: drawn through trs (split_head, split_bar) */ pub const SPLIT_PANES: [(&str, &str); 3] = [("sch", "Schematic"), ("pcb", "Board"), ("3d", "3D")];
/// Whether pane `p` shows with the panes `hide` names put away.
pub fn split_shows(hide: &str, p: &str) -> bool { !hide.split_whitespace().any(|w| w == p) }
/// 0.14's Split.flip on a desktop: pane `p` put away or brought back, each on its own; the last pane shown stays (a press on it changes nothing).
pub fn split_flip(hide: &str, p: &str) -> String {
    if !SPLIT_PANES.iter().any(|(k, _)| *k == p) { return hide.to_string() }
    let mut on: Vec<&str> = SPLIT_PANES.iter().map(|x| x.0).filter(|q| split_shows(hide, q)).collect();
    if on.contains(&p) { if on.len() == 1 { return hide.to_string() } on.retain(|q| *q != p) } else { on.push(p) }
    SPLIT_PANES.iter().map(|x| x.0).filter(|q| !on.contains(q)).collect::<Vec<_>>().join(" ")
}
/// A divider's share for its first pane: the saved one (0: the default, 0.14's 1.15 : 1 for the schematic, halves for the board and 3D), kept so each pane
/// keeps 140 px for its head and some drawing (project-splitters.js `splitLimits`).
pub fn split_share(saved: f32, main: bool, extent: f32) -> f32 {
    let d = if main { 1.15 / 2.15 } else { 0.5 };
    let r = if saved > 0. && saved < 1. { saved } else { d };
    let min = if extent > 1. { (140. / extent).min(0.45) } else { 0.1 };
    r.clamp(min, 1. - min)
}
/// The share a drag to `at` (window px along the divider's axis) makes of a group starting at `origin` and `extent` long.
pub fn share_at(at: f32, origin: f32, extent: f32) -> f32 { if extent <= 1. { 0.5 } else { split_share(((at - origin) / extent).clamp(0.01, 0.99), true, extent) } }
/// The thickness of a divider (px): the 2 px line and room to take it.
const SPLIT_EDGE: f32 = 7.0;

/// This device's Split choices (local.rs), read once and kept here as the pane width is; and the two groups' bounds last painted
/// (0 the schematic beside the rest, 1 the board beside the 3D), for the dividers' drags and the panes' arrangement.
#[derive(Clone, Default)]
struct SplitPrefs { hide: String, main: f32, side: f32 }
static SPLIT: std::sync::Mutex<Option<SplitPrefs>> = std::sync::Mutex::new(None);
static SPLIT_BOX: std::sync::Mutex<[Option<Bounds<Pixels>>; 2]> = std::sync::Mutex::new([None, None]);
fn split_prefs() -> SplitPrefs {
    let mut g = SPLIT.lock().unwrap();
    g.get_or_insert_with(|| { let l = crate::local::Local::load(); SplitPrefs { hide: l.split_hide, main: l.split_main, side: l.split_side } }).clone()
}
pub(super) fn toggle_split(this: &mut Backplane, pane: &str, cx: &mut Context<Backplane>) {
    split_set(this, |p| p.hide = split_flip(&p.hide, pane), true, cx);
}

fn split_set(this: &mut Backplane, f: impl FnOnce(&mut SplitPrefs), save: bool, cx: &mut Context<Backplane>) {
    let mut p = split_prefs(); f(&mut p);
    this.local.split_hide = p.hide.clone(); this.local.split_main = p.main; this.local.split_side = p.side;
    *SPLIT.lock().unwrap() = Some(p);
    if save { this.local.save(); } else { save_soon(cx); }
    this.ui_epoch += 1; cx.notify();
}
/// The panes Split shows on this device (for the cross-probe and the harness).
pub fn split_visible() -> Vec<&'static str> { let h = split_prefs().hide; SPLIT_PANES.iter().map(|x| x.0).filter(|p| split_shows(&h, p)).collect() }
fn split_box(i: usize) -> Option<Bounds<Pixels>> { SPLIT_BOX.lock().unwrap()[i] }
/// An invisible layer that keeps a group's painted bounds.
fn box_probe(i: usize) -> AnyElement {
    // (a new size draws the window again: the viewer is a cached part (part.rs), and the arrangement and the shares are read from these bounds)
    canvas(move |b, window, _| { let mut g = SPLIT_BOX.lock().unwrap(); if g[i].map_or(true, |o| o.size != b.size) { g[i] = Some(b); window.refresh(); } else { g[i] = Some(b); } }, |_, _, _, _| {}).absolute().top_0().left_0().size_full().into_any_element()
}
struct SplitMain;
struct SplitSide;
/// A divider between two panes: drag to resize, double click for the default; `row` when the panes sit side by side (a vertical line).
fn split_edge(cx: &mut Context<Backplane>, light: bool, main: bool, row: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (line, grip) = (c("line"), c("faint"));
    let id = if main { "split-resize-main" } else { "split-resize-side" };
    let mut d = div().id(id).flex_none().relative().bg(c("panel")).group(id);
    d = if row { d.w(px(SPLIT_EDGE)).h_full().cursor_col_resize() } else { d.h(px(SPLIT_EDGE)).w_full().cursor_row_resize() };
    let hl = theme::color(light, "accent");
    let mark = |d: Div| if row { d.absolute().top_0().bottom_0().left(px(SPLIT_EDGE / 2. - 1.)).w(px(2.)) } else { d.absolute().left_0().right_0().top(px(SPLIT_EDGE / 2. - 1.)).h(px(2.)) };
    let knob = |d: Div| if row { d.absolute().top(relative(0.5)).mt(px(-14.)).left(px(SPLIT_EDGE / 2. - 2.)).w(px(4.)).h(px(28.)) } else { d.absolute().left(relative(0.5)).ml(px(-14.)).top(px(SPLIT_EDGE / 2. - 2.)).h(px(4.)).w(px(28.)) };
    d = d.child(mark(div()).bg(line).group_hover(id, move |s| s.bg(hl))).child(knob(div()).rounded(px(2.)).bg(grip).opacity(0.7).group_hover(id, move |s| s.bg(hl).opacity(1.)));
    let reset = cx.listener(move |this, e: &ClickEvent, _, cx| { if e.click_count() >= 2 { split_set(this, |p| if main { p.main = 0. } else { p.side = 0. }, true, cx); } });
    let moved = move |this: &mut Backplane, pos: Point<Pixels>, cx: &mut Context<Backplane>| {
        let Some(b) = split_box(if main { 0 } else { 1 }) else { return };
        let (at, o, e) = if row { (pos.x, b.origin.x, b.size.width) } else { (pos.y, b.origin.y, b.size.height) };
        let r = share_at(f32::from(at), f32::from(o), f32::from(e));
        split_set(this, |p| if main { p.main = r } else { p.side = r }, false, cx);
    };
    let d = if main { d.on_drag(SplitMain, |_, _, _, cx| cx.new(|_| Ghost)).on_drag_move(cx.listener(move |this, e: &DragMoveEvent<SplitMain>, _, cx| moved(this, e.event.position, cx))) }
        else { d.on_drag(SplitSide, |_, _, _, cx| cx.new(|_| Ghost)).on_drag_move(cx.listener(move |this, e: &DragMoveEvent<SplitSide>, _, cx| moved(this, e.event.position, cx))) };
    crate::ui::with_rect(d.on_click(reset), || id.to_owned()).into_any_element()
}
/// A pane's head (0.14's combo-head): its name, and × to put it away.
fn split_head(cx: &mut Context<Backplane>, light: bool, pane: &'static str, name: &'static str, more: Option<AnyElement>) -> Div {
    let c = |n: &str| theme::color(light, n);
    div().flex_none().h(crate::scale::tpx(26.)).flex().items_center().gap_2().pl_2().pr_1().bg(c("panel")).border_b_1().border_color(c("line"))
        .child(div().flex_none().text_size(crate::scale::tpx(10.)).text_color(c("dim")).child(trs(name).to_uppercase())).children(more).child(div().flex_1())
        .child(div().id(SharedString::from(format!("split-hide-{pane}"))).p(px(3.)).cursor_pointer().hover(|s| s.bg(c("raise"))).tooltip(crate::keys::tip(&tf("gpui.c.split.hide", &[("name", trs(name).into())]), "", light))
            .child(crate::art::icon("x", 13., c("dim"))).on_click(cx.listener(move |this, _, _, cx| split_set(this, |p| p.hide = split_flip(&p.hide, pane), true, cx))))
}
/// The schematic pane's Sheets menu: the sheet on show, and the design's sheets under it while open (screens::sheets); a press shows that sheet in the pane.
fn split_sheets(cx: &mut Context<Backplane>, light: bool, sheets: &[super::plot::Sheet], key: &str, pv: &mut super::plotview::PlotView) -> Option<AnyElement> {
    if sheets.len() < 2 { return None }
    let c = |n: &str| theme::color(light, n);
    let open = pv.sheets_open;
    let here = super::sheets::current(sheets, key);
    let cur = if here == 0 { trs("Top sheet") } else { sheets[here].name.clone() };
    let btn = div().id("split-sheets").flex().items_center().gap_1().px_1().text_size(crate::scale::tpx(11.)).cursor_pointer().border_1().border_color(c(if open { "accent" } else { "line" })).hover(|s| s.bg(c("raise")))
        .child(div().max_w(px(220.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(cur)).child(crate::art::icon("chevron-down", 11., c("dim")))
        .on_click(cx.listener(|this, _, window, cx| super::sheets::toggle(this, 1, window, cx)));
    let mut wrap = div().relative().child(btn);
    if open {
        let menu = super::sheets::menu(cx, light, 1, sheets, &mut pv.sheets, here);
        wrap = wrap.child(div().absolute().left_0().top(crate::scale::tpx(20.)).child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(menu)).with_priority(3)));
    }
    Some(wrap.into_any_element())
}
/// The bar's pane toggles (lit while shown) and the probed piece as a chip (0.14's combo-picks and probe-chip): a tap on a part or net in any pane names it here
/// instead of a card over the drawing; × or Escape clears it in every pane.
fn split_bar(cx: &mut Context<Backplane>, light: bool, hide: &str, probed: Option<&super::plot::Card>, boards: Option<Tool>, actions: Header) -> AnyElement {
    let mut tools: Vec<_> = boards.into_iter().collect();
    for (pane, name) in SPLIT_PANES.iter() {
        let (pane, name, on) = (*pane, *name, split_shows(hide, pane));
        // (0.14's combo-pick: outlined in the accent while shown, dim while put away)
        let mut pick = button(cx, format!("split-pick-{pane}"), trs(name), Press::Split(pane));
        pick.active = on;
        tools.push(hint(pick, tf(if on { "gpui.c.split.hide" } else { "gpui.c.split.show" }, &[("name", trs(name).into())]), ""));
    }
    if let Some(card) = probed {
        let words = probe_words(card);
        let full = std::iter::once(trs(&card.title)).chain(card.rows.iter().map(|(k, v)| format!("{}: {v}", trs(k)))).collect::<Vec<_>>().join("\n");
        let mut chip = button(cx, "split-probe", words.join(" · "), Press::FocusProbe);
        chip.active = true;
        tools.push(hint(chip, full, ""));
        tools.push(hint(button(cx, "split-probe-clear", trs("Clear"), Press::ClearProbe), trs("Clear"), &t("native.key.esc")));
    }
    pane_header(light, actions.identity, tools, actions.controls)
}
/// The card's rows beyond its head: what kind of piece (the info's title), the part's numbers (MPN, LCSC) and its footprint, layer and type,
/// at most four besides the numbers (the ref, value and net are the head; the datasheet is a link under them).
pub fn card_rows(card: &super::plot::Card) -> Vec<(String, String)> {
    let get = |k: &str| card.rows.iter().find(|r| r.0 == k).map(|r| r.1.trim().to_string()).filter(|v| !v.is_empty());
    let mut v = vec![];
    if card.rows.iter().any(|r| r.0 == "ref" && !r.1.is_empty()) { v.push(("piece".to_string(), card.title.clone())); }
    /* i18n-ok: row labels, drawn through trs */ let numbers: Vec<(String, String)> = [("mpn", "MPN"), ("lcsc", "LCSC")].iter().filter_map(|(k, l)| get(k).map(|x| (l.to_string(), x))).collect();
    let n = numbers.len();
    v.extend(numbers);
    for k in ["footprint", "layer", "type", "shape"] { if let Some(x) = get(k) { v.push((k.to_string(), x)); } }
    v.truncate(4 + n); v
}
/// What the probe chip says: the part's reference (else what was tapped), its value and its net, as 0.14's Probe.label named a probe by its ref or net.
pub fn probe_words(card: &super::plot::Card) -> Vec<String> {
    let get = |k: &str| card.rows.iter().find(|r| r.0 == k).map(|r| r.1.trim().to_string()).filter(|v| !v.is_empty());
    let mut words = vec![get("ref").or_else(|| get("symbol").map(|r| format!("{r} {}", trs(&card.title)))).unwrap_or_else(|| trs(&card.title))];
    for k in ["value", "net"] { if let Some(v) = get(k) { if !words.contains(&v) { words.push(v) } } }
    words
}
/// Split (0.14's combined view): the schematic beside the board and its 3D model (stacked the other way on a pane taller than wide), each under a head that
/// names it and puts it away, the bar's toggles bring each back, and the dividers between them resize them (kept on this device). Every pane is a page of
/// `viewer.panes` (key, camera), all watched at once; a tap in the schematic or the board lights the part or net in both.
fn split_page(cx: &mut Context<Backplane>, light: bool, studio: Option<AnyElement>, fallback: bool, viewer: &Value, plot: &super::plot::Store, pvs: [&mut super::plotview::PlotView; 2], clock: &mut super::panestate::LoadingClock, last_retry: Option<std::time::Instant>, solid: Option<&Entity<crate::viewers::solid::SolidPage>>, have: &str, boards: Option<Tool>, actions: Header) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let panes: Vec<&Value> = viewer["panes"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    if panes.len() < 3 {
        let secs = clock.track_now("split:open");
        return pane_body_state(light, &super::panestate::PaneState::loading(super::panestate::loading_line(&trs("Opening…"), secs, 0)), Some(pane_header(light, actions.identity, vec![], actions.controls)), None);
    }
    let prefs = split_prefs();
    let (s_on, b_on, t_on) = (split_shows(&prefs.hide, "sch"), split_shows(&prefs.hide, "pcb"), split_shows(&prefs.hide, "3d"));
    let probed = pvs.iter().find_map(|p| p.card.clone());
    let bar = split_bar(cx, light, &prefs.hide, probed.as_ref(), boards, actions);
    // landscape (the pane wider than tall): the schematic on the left, the board over the 3D on the right; portrait: the schematic on top, the board beside the 3D
    let wide = split_box(0).map_or(true, |b| b.size.width >= b.size.height);
    let [sch_pv, brd_pv] = pvs;
    let pane = |id: &str, head: Div, body: AnyElement| crate::ui::with_rect(div().flex().flex_col().min_w_0().min_h_0().child(head).child(crate::ui::with_rect(div().relative().flex_1().min_h_0().min_w_0().child(body), || format!("tile-body:{id}"))), || format!("tile:{id}"));
    // the schematic pane's sheets (0.14's combo-sheets): the sheet on show in its head, the hierarchy in a menu under it
    let sheets_el = split_sheets(cx, light, &plot.sheets, &string(panes[0], "key"), sch_pv);
    let sch = s_on.then(|| { /* i18n-ok: split_head draws the name through trs */ let h = split_head(cx, light, "sch", "Schematic", sheets_el); let b = plot_pane_inner(cx, light, 1, "schematic", panes[0], plot.frame_for(&string(panes[0], "key")), sch_pv, false, &plot.sheets, &plot.sheet_refs, None, false, Some(&mut *clock), Some(&plot.retrying), last_retry, None); pane("sch", h, b) });
    let brd = b_on.then(|| { /* i18n-ok: split_head draws the name through trs */ let h = split_head(cx, light, "pcb", "Board", None); let b = plot_pane_inner(cx, light, 2, "board", panes[1], plot.frame_for(&string(panes[1], "key")), brd_pv, false, &[], &[], None, false, Some(&mut *clock), Some(&plot.retrying), last_retry, None); pane("pcb", h, b) });
    let d3 = t_on.then(|| {
        let want3 = string(panes[2], "key");
        let empty3 = string(panes[2], "empty");
        if let Some(s) = solid {
            if studio.is_none() && empty3.is_empty() && !want3.is_empty() && s.read(cx).shown_key() != want3 { s.update(cx, |p, cx| p.want(&want3, cx)); }
            if !s.read(cx).inline_controls { s.update(cx, |p, cx| { p.inline_controls = true; cx.notify(); }); }
        }
        let have = solid.map(|s| s.read(cx).shown_key().to_string()).unwrap_or_else(|| have.to_string());
        let model: AnyElement = if let Some(el)=studio { el } else if !empty3.is_empty() {
            let st = super::panestate::PaneState::empty(trs(&empty3), trs(&string(panes[2], "emptyNext")));
            super::panestate::view_on_backdrop(crate::viewers::raster::Backdrop::current(), &st, None)
        } else {
            match solid { Some(s) if solid_ready(&want3, &have) && !have.is_empty() => div().size_full().child(s.clone()).into_any_element(), _ => model_loading(clock, &format!("split-3d:{want3}"), &super::panestate::loading_for("3d", false)) }
        };
        let more = fallback.then(|| crate::viewers::studio::retry(cx)); let h = split_head(cx, light, "3d", "3D", more); pane("3d", h, model)
    });
    // the side group: the board and the 3D, one beside (or over) the other with the divider between them
    let side_row = !wide;
    let sized = |d: Div, share: f32, row: bool| if row { d.flex_none().h_full().w(relative(share)) } else { d.flex_none().w_full().h(relative(share)) };
    let fill = |d: Div, row: bool| if row { d.flex_1().h_full() } else { d.flex_1().w_full() };
    let side_extent = split_box(1).map_or(0., |b| f32::from(if side_row { b.size.width } else { b.size.height }));
    let side: Option<Div> = match (brd, d3) {
        (Some(b), Some(t)) => { let e = split_edge(cx, light, false, side_row); Some(div().relative().flex().when(!side_row, |d| d.flex_col()).child(box_probe(1)).child(sized(b, split_share(prefs.side, false, side_extent), side_row)).child(e).child(fill(t, side_row))) }
        (Some(x), None) | (None, Some(x)) => Some(div().relative().flex().flex_col().child(fill(x, false))),
        (None, None) => None,
    };
    let main_row = wide;
    let main_extent = split_box(0).map_or(0., |b| f32::from(if main_row { b.size.width } else { b.size.height }));
    let body = div().id("split-panes").relative().flex_1().min_h_0().flex().when(!main_row, |d| d.flex_col()).bg(c("view")).child(box_probe(0));
    let body = match (sch, side) {
        (Some(s), Some(sd)) => { let e = split_edge(cx, light, true, main_row); body.child(sized(s, split_share(prefs.main, true, main_extent), main_row)).child(e).child(fill(sd, main_row).min_w_0().min_h_0()) }
        (Some(x), None) => body.child(fill(x, main_row)),
        (None, Some(x)) => body.child(fill(x, main_row).min_w_0().min_h_0()),
        (None, None) => body,
    };
    // a divider's drag ends where the pointer is let go: the shares are written to this device's file then (not on every move)
    let body = body.on_drop(cx.listener(|this, _: &SplitMain, _, cx| split_set(this, |_| {}, true, cx))).on_drop(cx.listener(|this, _: &SplitSide, _, cx| split_set(this, |_| {}, true, cx)));
    div().size_full().flex().flex_col().child(bar).child(body).into_any_element()
}

fn review_page(cx: &mut Context<Backplane>, reg: &Reg, parsed: &mut timeline::ParseCache, light: bool, review: &Value, clock: &mut super::panestate::LoadingClock, actions: Header, shared: Option<AnyElement>) -> AnyElement {
    let bar = pane_header(light, actions.identity, review_tools(cx, review), actions.controls);
    review_body(cx, reg, parsed, "pane", light, review, Some(clock), Some(bar), shared)
}

pub(super) fn review_tools(cx: &Context<Backplane>, review: &Value) -> Vec<Tool> {
    arr(review, "tabs").enumerate().map(|(i, t)| command(cx, format!("rv-{i}"), trs(&string(t, "label")), t["on"] == true, "rv-page", string(t, "page"))).collect()
}

pub(super) fn review_body(cx: &mut Context<Backplane>, reg: &Reg, parsed: &mut timeline::ParseCache, slot: &str, light: bool, review: &Value, clock: Option<&mut super::panestate::LoadingClock>, bar: Option<AnyElement>, shared: Option<AnyElement>) -> AnyElement {
    let standalone = bar.is_some();
    let c = |n: &str| theme::color(light, n);
    let mut col = div().flex().flex_col().gap_2().p_3();
    if let Some(title) = review["empty"]["title"].as_str() {
        let title = trs(title);
        if standalone { DRAWN.with(|d| d.borrow_mut().1 = title.clone()); }
        let state = super::panestate::PaneState::empty(title, trs(&string(&review["empty"], "next")));
        return pane_body_state(light, &state, bar, None);
    }
    if let Some(panel) = shared { return match bar { Some(h) => div().size_full().flex().flex_col().child(h).child(measured_body(panel)).into_any_element(), None => panel } }
    let title = string(review, "title");
    let page = arr(review, "tabs").find(|t| t["on"] == true).map(|t| string(t, "page")).unwrap_or_default();
    if !title.is_empty() { col = col.child(div().flex().items_center().gap_2().child(doc_text(cx, div().flex_1().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(15.))).child(timeline::line_text(reg, light, trs(&title), "")))
        .children(matches!(page.as_str(), "bom" | "checks" | "release").then(|| btn(cx, light, "rv-run".into(), trs("Refresh"), false, Command::Action("rv-run".into(), String::new()))))); }
    // the Checks page: why the gate fails, and the checklist's boxes (a press ticks one: rv-tick <index>)
    if review["checks"].is_object() {
        let line = string(&review["checks"], "line"); let gate = string(&review["checks"], "gate");
        if !line.is_empty() { col = col.child(doc_text(cx, div().text_color(c("dim"))).child(timeline::line_text(reg, light, trs(&line), ""))); }
        if !gate.is_empty() { col = col.child(doc_text(cx, div().text_color(c("bad"))).child(timeline::line_text(reg, light, trs(&gate), ""))); }
        for t in arr(&review["checks"], "tasks") {
            let (done, idx) = (t["done"] == true, t["index"].as_u64().unwrap_or(0));
            col = col.child(div().id(SharedString::from(format!("rv-task-{idx}"))).flex().gap_2().items_center().cursor_pointer().hover(|s| s.bg(c("raise")))
                .child(div().w(crate::scale::tpx(24.)).font(crate::art::mono_font()).text_color(c(if done { "ok" } else { "dim" })).child(if done { "[x]" } else { "[ ]" })).child(div().flex_1().child(string(t, "text")))
                .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("rv-tick".into(), idx.to_string())); cx.notify(); })));
        }
    }
    let blocks: Vec<Value> = review["blocks"].as_array().cloned().unwrap_or_default();
    if blocks.is_empty() && !review["checks"].is_object() {
        let st = if review["busy"] == true {
            let secs = clock.map_or(0, |c| c.track_now(&format!("review:{page}")));
            super::panestate::PaneState::loading(super::panestate::loading_line(&trs("Working…"), secs, 0))
        } else {
            super::panestate::PaneState::empty(trs(&string(review, "note")), String::new())
        };
        // Keep the title + Refresh header row above the centred empty/busy state.
        return div().size_full().flex().flex_col().children(bar).child(if standalone { main_body(col) } else { col }).child(div().flex_1().min_h(px(160.)).flex().flex_col().child(super::panestate::view(light, &st, None))).into_any_element();
    }
    if blocks.is_empty() { col = col.child(div().text_color(c("dim")).child(if review["busy"] == true { trs("Working…") } else { trs(&string(review, "note")) })); }
    else {
        let parsed = parsed.doc(&format!("doc:review:{slot}:{page}"), &blocks);
        let mut body = div().flex().flex_col().gap_3()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
            .on_mouse_move(cx.listener(|this, e, _, cx| this.doc_move(e, cx)));
        for el in timeline::blocks(cx, reg, light, &parsed, "review") { body = body.child(el); }
        col = col.child(body);
    }
    if review["release"].is_object() {
        col = col.child(doc_text(cx, div().text_color(c("dim"))).child(timeline::line_text(reg, light, trs(&string(&review["release"], "note")), "")));
        let nodes = review["release"]["blocks"].as_array().map(Vec::as_slice).unwrap_or_default();
        let parsed = parsed.doc(&format!("doc:release:{slot}:{page}"), nodes);
        let rel = div().flex().flex_col().gap_3()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
            .on_mouse_move(cx.listener(|this, e, _, cx| this.doc_move(e, cx)))
            .children(timeline::blocks(cx, reg, light, &parsed, "release"));
        col = col.child(rel);
    }
    div().flex().flex_col().children(bar).child(if standalone { main_body(col) } else { col }).into_any_element()
}

thread_local! { static BOARDS_ASKED: std::cell::RefCell<std::collections::HashSet<String>> = std::cell::RefCell::new(Default::default()); }
/// `view-boards` for this thread, once in this window's life (a project with one board never has a menu, so it is not asked again).
fn ask_boards_once(cx: &mut Context<Backplane>, thread: &str) {
    if thread.is_empty() || !BOARDS_ASKED.with(|a| a.borrow_mut().insert(thread.to_string())) { return }
    cx.spawn(async move |this, cx| { let _ = this.update(cx, |app, _| { let _ = app.tx.try_send(Command::Action("view-boards".into(), String::new())); }); }).detach();
}
/// The page the pane shows and whether it is a press the hub has not answered yet: a rail press shuts the pane, or opens it laid out as that page, at once;
/// None while nothing is open.
pub(crate) fn pane_page(thread: &Value, local: bool) -> Option<(String, bool)> {
    let viewer = &thread["viewer"]; let diff_on = thread["diff"].is_object();
    let open = viewer["open"].as_str().unwrap_or("");
    let press = pressed(&if diff_on { "diff".to_string() } else { active_kind(viewer, None) });
    if press.as_deref() == Some("") && !diff_on { return None }
    // a press from one open page to another (not the editor's own switch, which KiCad makes at once): the pressed page, loading, until the hub shows it
    if hub_open(thread) && !local { if let Some(k) = press.as_ref().filter(|k| !k.is_empty()) { return Some((k.clone(), true)) } }
    if hub_open(thread) { return Some((open.to_string(), false)) }
    press.filter(|k| !k.is_empty()).map(|k| (k, true))
}
/// Whether page `open` draws the embedded editor when one is held for its design: Board, Schematic or 3D, no Gerber set (Backplane's own
/// page, Edit on or not) and no Diff over it. `page` mounts the editor by it and ui.rs tells the pane by it whether the page holds it.
pub fn editor_page(open: &str, viewer: &Value, diff_on: bool) -> bool { matches!(open, "board" | "schematic" | "3d") && viewer["gerbers"] != true && !diff_on }
/// Whether the pane draws the embedded editor for `thread` this frame (its editor held: KicadPane::in_page): the page up, as `page` draws
/// it (a rail press the hub has not answered yet included), and `editor_page` for it. False with the viewer shut (#1199).
pub fn holds_editor(thread: &Value) -> bool { pane_page(thread, editor_local(thread)).is_some_and(|(open, _)| editor_page(&open, &thread["viewer"], thread["diff"].is_object())) }
/// With an editor held: whether KiCad itself is the hub's page now (its Board, Schematic or 3D), whose frames switch at once (`page`'s
/// `local`, `pane_page`): the one rule `page` and `holds_editor` read.
fn editor_local(thread: &Value) -> bool { thread["diff"].is_null() && matches!(thread["viewer"]["open"].as_str(), Some("board" | "schematic" | "3d")) && thread["viewer"]["gerbers"] != true }
/// The design page a rail press asked for that the editor's page follows (Board, Schematic, 3D), until the hub's picture answers it. Read
/// against the hub's own page: read against the page drawn (the press's own kind while the hub has not answered), `pressed` took the
/// press as answered at its first frame, and the next frame had the viewer shut again until the hub's picture came (#1199: on macOS
/// KiCad's frame shown, hidden 24 ms later and shown again; e2e-macos 44266050557).
pub fn editor_press(viewer: &Value) -> Option<String> {
    // against the hub's rail kind, as pane_page reads it (the Gerbers page is the Board page drawing a set: a Board press from it is not answered)
    pressed(&active_kind(viewer, None)).filter(|k| matches!(k.as_str(), "board" | "schematic" | "3d")) // i18n-ok: rail page kinds
}
pub(super) fn solidcraft_full_tool(cx: &Context<Backplane>, full: bool) -> Tool {
    let label = if full { trs("Exit full screen") } else { trs("Full screen") };
    let tip = t(if full {
        "gpui.c.solidcraft.exit.full.tip"
    } else {
        "gpui.c.solidcraft.full.tip"
    });
    let mut tool = button(cx, "solidcraft-full", label, Press::SolidCraftFull);
    tool.active = full;
    hint(tool, tip, "")
}

/// The panel (None while nothing is open). 520 px wide, between the thread and the rail.
pub fn page(cx: &mut Context<Backplane>, reg: &Reg, parsed: &mut timeline::ParseCache, light: bool, files_ui: &super::filesui::FilesUi, media: &super::media_copy::State, images: &super::images::Images, target: Option<&super::attach::Target>, thread: &Value, plot: &super::plot::Store, pv: &mut super::plotview::PlotView, split_pv: Option<[&mut super::plotview::PlotView; 2]>, studio: Option<AnyElement>, fallback: bool, solid: Option<&Entity<crate::viewers::solid::SolidPage>>, browser: Option<&Entity<crate::viewers::browser::BrowserPage>>, editor: Option<&Entity<crate::viewers::kicad_pane::KicadPane>>, solidcraft: Option<&Entity<crate::viewers::solidcraft_pane::SolidCraftPane>>, update: Option<AnyElement>, review_panel: Option<AnyElement>, checks: &super::mgmt_checks::State, tile_menu: &super::tile_menu::State) -> AnyElement {
    let shared_scroll = review_panel.is_some();
    // KiCad itself in the pane (its Board, Schematic or 3D): its frames switch at once, and it stays until the hub moves the pane (kicad_pane.rs)
    let local = editor.is_some() && editor_local(thread);
    let Some((open, early)) = pane_page(thread, local) else { pv.loading.clear(); super::diffview::shown(false); DRAWN.with(|d| *d.borrow_mut() = Default::default()); return Empty.into_any_element() };
    /* i18n-ok: an e2e script's read, never drawn */ DRAWN.with(|d| *d.borrow_mut() = (format!("{open}{}", if early { " pressed" } else { "" }), String::new()));
    let open = open.as_str();
    // a drawing page shown without the project's boards (the window reconnected, or the page was restored as it was left): read them once
    if matches!(open, "board" | "schematic" | "3d" | "split") && !early && !thread["viewer"]["boards"].is_array() { ask_boards_once(cx, &string(thread, "id")); }
    let viewer = &thread["viewer"];
    let diff_on = thread["diff"].is_object();
    super::diffview::shown(diff_on && !early);
    // no tab bar: the rail picks the page. The pane's own controls (where it comes from, Open in KiCad, Close) end the page's toolbar row,
    // or float in the top right corner of a page drawn to its edges (3D, Split, Browser)
    // the Gerbers page is the Board page drawing a Gerber set (viewer.gerbers): Backplane's own, never KiCad's, Edit on or not (lane K's
    // rerun 9: the rail lit Gerbers while the pane kept KiCad's PCB editor and never asked for the set's plot)
    let editing = editor.is_some() && editor_page(open, viewer, diff_on);
    let page_key = if !early && diff_on { "diff" } else if !early && open == "board" && viewer["gerbers"] == true { "gerbers" } else { open };
    let migrated = matches!(page_key, "board" | "schematic" | "gerbers" | "split" | "diff" | "review" | "files" | "browser" | "mech" | "3d");
    let acts = |cx: &mut Context<Backplane>| {
        let controls = pane_actions(cx, light, thread, target, diff_on, editing);
        if editing || early || migrated { controls }
        else { super::tile_menu::corner(cx, light, thread, tile_menu, controls) }
    };
    let header = |cx: &mut Context<Backplane>| {
        let h = make_header(cx, light, thread, target, page_key, diff_on);
        let leaf = &viewer["layout"]["root"];
        if leaf["type"] == "tile" && (leaf["kind"] == page_key || (page_key == "gerbers" && leaf["overlay"]["kind"] == "gerbers")) {
            super::tile_menu::decorate(cx, light, thread, leaf, editing, tile_menu, h)
        } else { h }
    };
    let body: AnyElement = if editing {
        // the real KiCad, its rail page's editor over the pane (viewers/kicad_pane.rs); the pane's controls in its own row above it, never over KiCad's toolbar
        let pressed_open = editor_press(viewer);
        let e = editor.unwrap().clone();
        if e.read(cx).needs_sync_open(open, pressed_open.as_deref()) {
            let ho = open.to_string();
            e.update(cx, |p, cx| p.sync_hub_open(&ho, pressed_open.as_deref(), cx));
        }
        if e.read(cx).needs_theme_sync(light) { e.update(cx, |p, cx| p.set_light(light, cx)); }
        let a = acts(cx);
        let (popped, full) = (KICAD_POPPED.load(std::sync::atomic::Ordering::Relaxed), KICAD_FULL.load(std::sync::atomic::Ordering::Relaxed));
        let (screen, shell) = (KICAD_SCREEN.load(std::sync::atomic::Ordering::Relaxed), SHELL.load(std::sync::atomic::Ordering::Relaxed));
        let this_plain = SHELL_PLAIN.load(std::sync::atomic::Ordering::Relaxed);
        let strip = crate::viewers::kicad_pane::strip(cx, light, &e, checks, false, full, screen, |this: &mut Backplane, a, _, cx| this.kicad_strip_act(a, cx));
        let e_frame = e.read(cx).tab();
        // Keep KiCad alive while the saved plot takes over the pane. Unsaved
        // graphics have no watched plot geometry yet.
        let frame_key=viewer["key"].as_str().unwrap_or("");
        // KiCad's own tab strip may override the rail. Request that drawing
        // on demand and never paint a held board under a schematic header.
        let target_kind = match e_frame.as_str() {
            "SCH" => Some("schematic"), "PCB" => Some("board"), _ => None,
        };
        let markup_frame=plot.frame_for(frame_key).or_else(||plot.frame.as_ref().filter(|f|f.key==frame_key))
            .filter(|f| !popped && target_kind==Some(open) && f.none.is_empty() &&
                matches!((open, f.key.split('|').next()), ("board",Some("0"|"5")) | ("schematic",Some("1"))));
        if let Some(f)=markup_frame {
            let pending=e.read(cx).markup_request;
            if let Some((kind,at))=pending {
                e.update(cx, |pane,_|pane.markup_request=None);
                if kind==open && at.elapsed().as_secs()<30 { super::redline::open_saved(pv,&f.key,cx); }
            }
        }
        let launch=if let Some(kind)=target_kind.filter(|k|!popped && *k!=open) {
            let pane=e.clone();
            Some(div().id("markup-switch").px_2().py_1().cursor_pointer().text_color(theme::color(light,"text"))
                .child(trs("✎  Mark up")).on_click(cx.listener(move |app,_,_,cx|{
                    if app.tx.try_send(view_kind(kind)).is_ok() {
                        pane.update(cx, |p,_|p.markup_request=Some((kind,std::time::Instant::now())));
                    }
                })).into_any_element())
        } else {
            markup_frame.filter(|_| !pv.markup.open || !pv.markup.matches(frame_key))
                .map(|f|super::redline::toolbar(cx,0,pv,light,&f.key,crate::viewers::layers::masks(viewer)))
        };
        let markup_open=markup_frame.is_some() && pv.markup.open;
        e.update(cx,|pane,_|pane.markup_overlay(markup_open));
        let body = if popped {
            // the editor is in its own window: the pane says so and offers it back
            div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap_2().text_color(theme::color(light, "faint")).child(trs("KiCad is open in its own window."))
                .child(div().id("kicad-popin").px_3().py_1().border_1().border_color(theme::color(light, "line")).bg(theme::color(light, "raise")).text_color(theme::color(light, "text")).cursor_pointer().hover(|s| s.bg(theme::color(light, "panel"))).child(trs("Pop back in"))
                    .on_click(cx.listener(|this, _, _, cx| { let h = this.screens.kicad_window; this.kicad_popin(cx); if let Some(h) = h { let _ = h.update(cx, |_, w, _| w.remove_window()); } })))
                .into_any_element()
        } else if let Some(f)=markup_frame.filter(|_|pv.markup.open) {
            let overlay=plot_pane_inner(cx,light,0,open,viewer,Some(f),pv,true,&plot.sheets,&plot.sheet_refs,None,false,None,None,None,None);
            div().flex_1().min_h_0().relative().child(div().absolute().inset_0().child(e))
                .child(div().id("markup-editor").absolute().inset_0().occlude().flex().flex_col().bg(theme::color(light,"bg"))
                    .child(div().px_2().text_size(crate::scale::tpx(11.)).text_color(theme::color(light,"faint")).child(trs("Marking the saved design · Save in KiCad to include edits")))
                    .child(div().flex_1().min_h_0().child(overlay))).into_any_element()
        } else if e.read(cx).handoff() && matches!(open, "board" | "schematic") {
            // a warm first Edit: the viewer's picture under the pane until KiCad's frame is up and painted (KicadPane::handoff), never a frame of
            // background; the picture takes no input (occluded: a click in those ms is the pane's, then KiCad's once its frame is mapped over it)
            let under = plot_pane(cx, light, 0, open, viewer, plot.frame.as_ref(), pv, false, &plot.sheets, &plot.sheet_refs, None);
            div().flex_1().min_h_0().relative().child(div().absolute().inset_0().child(under)).child(div().id("kicad-handoff").absolute().inset_0().occlude().child(e)).into_any_element()
        } else { div().flex_1().min_h_0().child(e).into_any_element() };
        // the Boards menu (a project with several boards) stays where the viewer's bar has it; a pick moves KiCad to that board (boards::edit_due)
        let boards = crate::viewers::boards::picker(cx, light, viewer, &pv.boards);
        div().size_full().flex().flex_col().when(!screen, |d| d.child(bar(light).child(super::pane_header::embedded_title(&e_frame, &viewer["identity"], light)).children(boards).child(a))).children(update).when(!popped && (!shell || this_plain), |d| d.child(strip)).children(launch.filter(|_| !shell || markup_open)).child(body).into_any_element()
    }
    else if early {
        let k = open;
        let lk = format!("early:{k}");
        match k {
            "board" | "schematic" | "gerbers" => { let a = header(cx); plot_loading(cx, light, 0, &Value::Null, pv, true, Some(a), &super::panestate::loading_for(k, k == "gerbers"), &lk, false, None) },
            "3d" => { let h = header(cx); div().size_full().flex().flex_col().child(pane_header(light, h.identity, vec![], h.controls)).child(model_loading(&mut pv.loading, &lk, &super::panestate::loading_for(k, false))).into_any_element() }
            "mech" => {
                let h = header(cx);
                let mut tools = Vec::new();
                if solidcraft.is_some_and(|sc| !sc.read(cx).popped && sc.read(cx).has_window()) {
                    tools.push(solidcraft_full_tool(cx, SOLIDCRAFT_FULL.load(std::sync::atomic::Ordering::Relaxed)));
                }
                let body = match solidcraft {
                    Some(sc) if sc.read(cx).popped => crate::viewers::solidcraft_pane::popped_placeholder(cx, light),
                    Some(sc) => div().flex_1().min_h_0().child(sc.clone()).into_any_element(),
                    None => model_loading(&mut pv.loading, &lk, &super::panestate::loading_for_mech(mech_native(thread))),
                };
                div().size_full().flex().flex_col().child(mech_header(cx, light, viewer, pv, h, tools)).child(body).into_any_element()
            },
            _ => {
                let secs = pv.loading.track_now(&lk);
                let a = if migrated { let h = header(cx); pane_header(light, h.identity, vec![], h.controls) } else { bar(light).child(div().flex_1()).child(acts(cx)).into_any_element() };
                pane_body_state(light, &super::panestate::PaneState::loading(super::panestate::loading_line(&trs("Opening…"), secs, 0)), Some(a), None)
            }
        }
    }
    else if diff_on { let a = header(cx); diff_page(cx, reg, light, &thread["diff"], a) }
        else if open == "files" && viewer["files"].is_object() && files_ui.video.is_some() { let a = acts(cx); super::filesui::video::page(cx, light, files_ui.video.as_ref().unwrap(), images, target, &files_ui.video_box, media, a) }
        else if open == "files" && viewer["files"].is_object() { let a = header(cx); super::filesui::files_page(cx, light, &viewer["files"], files_ui, a) }
        else if matches!(open, "image" | "pdf" | "text") && viewer["file"].is_object() { let a = acts(cx); super::filesui::preview_page(cx, reg, parsed, light, open, viewer, files_ui, media, images, target, a) }
        else if open == "review" && viewer["review"].is_object() { let a = header(cx); review_page(cx, reg, parsed, light, &viewer["review"], &mut pv.loading, a, review_panel) }
        else if matches!(open, "board" | "schematic") { let a = header(cx); plot_page(cx, Some(reg), light, open, viewer, plot, pv, a) }
        else if open == "split" { let have = solid.map(|s| s.read(cx).shown_key().to_string()).unwrap_or_default(); let a = header(cx); let b = crate::viewers::boards::pane_tool(cx, light, viewer, &pv.boards); let lr = pv.last_retry; split_page(cx, light, studio, fallback, viewer, plot, split_pv.unwrap(), &mut pv.loading, lr, solid, &have, b, a) }
        else if open == "mech" && !mech_native(thread) {
            let h = header(cx);
            let mut tools = vec![mech_view_tool(cx, false)];
            // SolidCraft's window buttons only with its window (none on the not-installed or could-not-start screens)
            if let Some(sc) = solidcraft.filter(|sc| sc.read(cx).has_window()) {
                let popped = sc.read(cx).popped;
                if !popped {
                    tools.push(solidcraft_full_tool(cx, SOLIDCRAFT_FULL.load(std::sync::atomic::Ordering::Relaxed)));
                }
                let c = |n: &str| theme::color(light, n);
                let (id, label, probe) = if popped {
                    ("solidcraft-pop", trs("Bring back"), "solidcraft:bring_back")
                } else {
                    ("solidcraft-pop", trs("Pop out"), "solidcraft:detach")
                };
                let btn_el = crate::ui::with_rect(
                    tall(div().id(id)).px_2().text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text"))).child(label.clone()),
                    move || probe.to_string(),
                ).on_click(cx.listener(move |this, _, _, cx| {
                    if popped {
                        let w = this.screens.solidcraft_window;
                        this.solidcraft_bring_back(cx);
                        if let Some(w) = w { let _ = w.update(cx, |_, win, _| win.remove_window()); }
                    } else {
                        this.solidcraft_popout(cx);
                    }
                }));
                tools.push(content(id, label, btn_el));
            }
            let bar = mech_header(cx, light, viewer, pv, h, tools);
            let local = crate::viewers::solidcraft_pane::can_embed(target.map(|t| t.addr.as_str()), thread);
            let body: AnyElement = if let Some(sc) = solidcraft {
                if sc.read(cx).popped {
                    crate::viewers::solidcraft_pane::popped_placeholder(cx, light)
                } else {
                    div().flex_1().min_h_0().child(sc.clone()).into_any_element()
                }
            } else if !local {
                super::panestate::view(light, &super::panestate::PaneState::empty(trs("SolidCraft embeds only on the local machine."), String::new()), None)
            } else {
                let mech = &viewer["mech"];
                let say = [string(mech, "say"), string(mech, "empty")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
                if say == "Loading…" {
                    let secs = pv.loading.track_now("mech:list");
                    super::panestate::view(light, &super::panestate::PaneState::loading(super::panestate::loading_line(&trs("Loading…"), secs, 0)), None)
                } else if !say.is_empty() {
                    // no CAD file in the project: what to do about it, and no SolidCraft started for an empty window
                    super::panestate::view(light, &super::panestate::mech_empty(&say, &string(mech, "note")), None)
                } else {
                    super::panestate::view(light, &super::panestate::PaneState::loading(trs("Opening SolidCraft…")), None)
                }
            };
            div().size_full().flex().flex_col().child(bar).child(measured_body(body)).into_any_element()
        }
        else if matches!(open, "3d" | "mech") { // Mech here: Backplane's own viewer (mech_native), the part's model as the 3D page draws it
            if let Some(model) = studio {
                let h = header(cx);
                let tools = crate::viewers::boards::pane_tool(cx, light, viewer, &pv.boards).into_iter().collect();
                div().size_full().flex().flex_col().child(pane_header(light, h.identity, tools, h.controls)).child(measured_body(model)).into_any_element()
            } else {
            let key_empty = string(viewer, "key").is_empty();
            let want = string(viewer, "key");
            // what the page HOLDS, not what was queued for it: a big model's decode, a frame that fails or is replaced in the worker's slot
            if let Some(s) = solid { if !want.is_empty() && s.read(cx).shown_key() != want { s.update(cx, |p, cx| p.want(&want, cx)); } }
            let have = solid.map(|s| s.read(cx).shown_key().to_string()).unwrap_or_default();
            let ready = matches!(solid, Some(_s) if solid_ready(&want, &have));
            if let Some(s) = solid {
                if s.read(cx).inline_controls { s.update(cx, |p, cx| { p.inline_controls = false; cx.notify(); }); }
            }
            let model: AnyElement = if open == "mech" && key_empty {
                let mech = &viewer["mech"];
                let say = [string(mech, "say"), string(mech, "empty")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
                let note = string(mech, "note");
                if say == "Loading…" {
                    let secs = pv.loading.track_now("mech:list");
                    super::panestate::view(light, &super::panestate::PaneState::loading(super::panestate::loading_line(&trs("Loading…"), secs, 0)), None)
                } else {
                    super::panestate::view(light, &super::panestate::mech_empty(&say, &note), None)
                }
            } else { match solid { Some(s) if ready => div().flex_1().min_h_0().child(s.clone()).into_any_element(), _ => model_loading(&mut pv.loading, &format!("{open}:{want}"), &if open == "mech" { super::panestate::loading_for_mech(true) } else { super::panestate::loading_for(open, false) }) } };
            let h = header(cx);
            let mut tools = Vec::new();
            if let Some(page) = solid.filter(|_| ready) {
                for tool in crate::viewers::solid::solid_tools().into_iter().chain(page.read(cx).probe_tool()) {
                    tools.push(button(cx, tool.id, tool.label, Press::Camera(page.downgrade(), tool.action)));
                }
            }
            let bar = if open == "mech" { tools.insert(0, mech_view_tool(cx, true)); mech_header(cx, light, viewer, pv, h, tools) } else {
                if let Some(board) = crate::viewers::boards::pane_tool(cx, light, viewer, &pv.boards) { tools.insert(0, board); }
                pane_header(light, h.identity, tools, h.controls)
            };
            let probe_card = (open == "3d" && ready).then(|| solid_probe_card(viewer, pv.card.clone())).flatten();
            let model = if let Some(card) = probe_card {
                div().relative().flex_1().min_h_0().flex().flex_col().child(model).child(pick_card_overlay(cx, Some(reg), light, "3d", None, &card)).into_any_element()
            } else {
                model
            };
            div().size_full().flex().flex_col().child(bar).children((fallback && open=="3d").then(||crate::viewers::studio::retry(cx))).child(measured_body(model)).into_any_element()
            }
        }
        else if open == "browser" { match browser { Some(b) => div().size_full().child(b.clone()).into_any_element(), None => { let h = header(cx); pane_body_state(light, &super::panestate::PaneState::empty(trs("The browser page needs a connected hub."), String::new()), Some(pane_header(light, h.identity, vec![], h.controls)), None) } } }
        else { let a = if migrated { let h = header(cx); pane_header(light, h.identity, vec![], h.controls) } else { bar(light).child(div().flex_1()).child(acts(cx)).into_any_element() }; let secs = pv.loading.track_now(&format!("open:{open}")); pane_body_state(light, &super::panestate::PaneState::loading(super::panestate::loading_line(&trs("Opening…"), secs, 0)), Some(a), None) };
    if editing { pv.loading.clear(); }
    let container = crate::ui::with_rect(div().id("viewer-body").size_full(), || format!("tile-page:{page_key}"));
    let container = if !editing && viewer["layout"]["root"]["type"] == "tile" {
        container.relative().child(tile_menu.bounds_probe(thread["id"].as_str().unwrap_or_default(),viewer["layout"]["root"]["id"].as_str().unwrap_or_default()))
    } else { container };
    // The shared Review panel scrolls its own body. Canvas and Browser pages fill the available height.
    if shared_scroll && open == "review" && !diff_on && !editing { return container.relative().child(div().absolute().inset_0().flex().flex_col().child(body)).into_any_element(); }
    if matches!(open, "files" | "image" | "pdf" | "text" | "3d" | "mech" | "browser") && !diff_on && !editing { container.child(body).into_any_element() } else if diff_on && diff_pinned(&thread["diff"]) { container.child(body).into_any_element() } // (its lines scroll under its bar: `diff_body`)
    else { container.overflow_y_scroll().child(body).into_any_element() }
}
/// The pane around the page on show: its width, the left edge's drag and border; `page` (the page itself, `page()`, drawn as a part of the
/// window by ui.rs) fills the rest, so the pane's frame is known without building the page.
/// Backplane's own editor interface is drawn round the page this frame (screens/shell.rs).
pub static SHELL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// ... with a KiCad that keeps its own menus (not the fork, or the hub will not): the Classic row stays over it.
pub static SHELL_PLAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn pane(cx: &mut Context<Backplane>, light: bool, thread: &Value, page: AnyElement) -> Option<AnyElement> {
    let (open, _) = pane_page(thread, false)?;
    if SHELL.load(std::sync::atomic::Ordering::Relaxed) { return Some(div().flex_1().min_w_0().h_full().relative().flex().flex_col().when(crate::art::rects_on(), |d| d.child(crate::art::probe_rect("tile:main".into()))).child(page).into_any_element()) }
    let c = |n: &str| theme::color(light, n);
    let open = open.as_str();
    // a Split holds three pages at once, so it takes the room of a desktop: its pane is at least that wide, whatever this device chose for the others
    // a panel docked at the design's side (BOM, Checks, Fab...) takes its room from the thread first, so the design is not squeezed to a strip
    let width = pane_px(open, PANE_PANEL.load(std::sync::atomic::Ordering::Relaxed) as f32);
    let sc_full = SOLIDCRAFT_FULL.load(std::sync::atomic::Ordering::Relaxed)
        && (open == "mech" || (is_tiled(&thread["viewer"]) && crate::viewers::solidcraft_pane::mech_tile(&thread["viewer"]).is_some()));
    // the embedded editor's full size: the pane takes the room of the sidebar and the thread (ui.rs folds them for it)
    if (KICAD_FULL.load(std::sync::atomic::Ordering::Relaxed) && matches!(open, "board" | "schematic" | "3d")) || sc_full {
        let hide_border = KICAD_SCREEN.load(std::sync::atomic::Ordering::Relaxed) || sc_full;
        return Some(div().flex_1().min_w_0().h_full().relative().when(!hide_border, |d| d.border_l_1()).border_color(c("rule")).flex().flex_col().when(crate::art::rects_on(), |d| d.child(crate::art::probe_rect("tile:main".into()))).child(page).into_any_element())
    }
    // The pane gives way to the thread: it shrinks (down to its least) before the composer row is squeezed, so Attach and Send stay reachable
    let least = PANE_LEAST.load(std::sync::atomic::Ordering::Relaxed) as f32;
    let most = PANE_MOST.load(std::sync::atomic::Ordering::Relaxed) as f32;
    let mut wrap = div().w(px(width)).min_w(px(least)).h_full().flex_shrink().relative().border_l_1().border_color(c("rule")).flex().flex_col();
    wrap = match pane_max_px(most, least) {
        Some(cap) => wrap.max_w(px(cap)),
        None => wrap.max_w(relative(1.)),
    };
    Some(wrap.when(crate::art::rects_on(), |d| d.child(crate::art::probe_rect("tile:main".into()))).child(resize_handle(cx)).child(page).into_any_element())
}

pub const MECH_DEFAULT_PX: f32 = 1040.0;

pub fn pane_base_for(open: &str, saved: u32, share: f32, most: f32) -> f32 {
    let base = if saved > 0 { saved as f32 } else { share };
    match open {
        "split" => base.max(960.),
        "mech" if saved == 0 => {
            let cap = if most > 0. { most.max(share) } else { MECH_DEFAULT_PX };
            base.max(MECH_DEFAULT_PX).min(cap)
        }
        _ => base,
    }
}

pub fn pane_max_px(most: f32, least: f32) -> Option<f32> {
    (most > 0.).then(|| most.max(least))
}

/// The pane's own width on a page: this device's, and for a Split at least a desktop's.
fn pane_base(open: &str) -> f32 {
    use std::sync::atomic::Ordering::Relaxed;
    let _ = pane_width();
    let saved = PANE_W.load(Relaxed);
    let share = PANE_SHARE.load(Relaxed) as f32;
    let most = PANE_MOST.load(Relaxed) as f32;
    pane_base_for(open, saved, share, most)
}
/// The pane's width on a page with a panel `panel` wide docked at its side (0: none): `with_panel` of this frame's room.
pub fn pane_px(open: &str, panel: f32) -> f32 { with_panel(pane_base(open), panel, PANE_MOST.load(std::sync::atomic::Ordering::Relaxed) as f32) }
/// The pane's width with a panel `panel` wide docked at the design's side: the pane grows by what the design lacks of a fair width (PANE_FAIR)
/// beside the panel, up to `most` (what the thread's least leaves), so the thread gives way before the design does. Never narrower than `base`.
pub fn with_panel(base: f32, panel: f32, most: f32) -> f32 {
    if panel <= 0. { return base }
    (base + (PANE_FAIR + panel - base).max(0.)).min(most.max(base))
}
/// The most the pane may take this frame: the window less the sidebar as drawn, the rail and the thread's least (set by ui.rs before the window is drawn).
static PANE_MOST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn set_most(px: f32) { PANE_MOST.store(px.max(0.).round() as u32, std::sync::atomic::Ordering::Relaxed); }
/// The width of the panel docked at the design's side this frame (screens/mgmt.rs `side_room`, set by ui.rs), 0 with none.
static PANE_PANEL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn set_panel(px: f32) { PANE_PANEL.store(px.max(0.).round() as u32, std::sync::atomic::Ordering::Relaxed); }
/// The embedded editor this frame (set by ui.rs before the window is drawn, as the pane's least is): drawn at full size (only while one
/// is open), and drawn in a window of its own (the pane then says so).
pub static KICAD_FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static SOLIDCRAFT_FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Which viewer the Mech page uses in this window: 0 as the hub's `viewer.mech` setting says (`thread.mechView`, SolidCraft unless "backplane"),
/// 1 Backplane's own (the 3D page, view only), 2 SolidCraft. Set by the pane's "View in Backplane" / "Open in SolidCraft" and SolidCraft's
/// not-installed screen; a window restart goes back to the setting.
pub static MECH_VIEW: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Whether the Mech page shows the part in Backplane's own 3D viewer instead of SolidCraft.
pub fn mech_native(thread: &Value) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let setting = thread["mechView"].as_str().unwrap_or("");
    // the setting changed (Settings › CAD, or the not-installed screen's "Always"): it wins over this window's last choice
    let code = match setting { "" => 0, "backplane" => 2, _ => 1 };
    let was = MECH_SETTING.swap(code, Relaxed);
    if code != 0 && was != 0 && was != code { MECH_VIEW.store(0, Relaxed); }
    let chosen = MECH_VIEW.load(Relaxed);
    if chosen == 0 && setting != "backplane" && thread["mark"].is_object() && crate::viewers::solidcraft_pane::runtime_not_installed() {
        return true;
    }
    mech_native_of(chosen, setting)
}
/// The `viewer.mech` setting last seen (0 not yet, 1 SolidCraft, 2 Backplane).
static MECH_SETTING: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub fn mech_native_of(chosen: u8, setting: &str) -> bool { match chosen { 1 => true, 2 => false, _ => setting == "backplane" } }
/// This window's choice from now on; the part's model is asked for at once when it moves to Backplane's viewer.
pub fn set_mech_native(this: &mut Backplane, native: bool) {
    MECH_VIEW.store(if native { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
    WATCHED.lock().unwrap().clear();
    follow(&this.tx, &this.data["thread"]);
}
/// The Mech header's switch between the two viewers: "View in Backplane" while SolidCraft shows the part (the way "Open in KiCad" goes the other
/// way for a board), "Open in SolidCraft" back.
pub(super) fn mech_view_tool(cx: &Context<Backplane>, native: bool) -> Tool {
    let (id, label, tip) = if native { ("mech-view-solidcraft", trs("Open in SolidCraft"), trs("View and edit this part in SolidCraft")) }
        else { ("mech-view-native", trs("View in Backplane"), trs("Show this part in Backplane's own 3D viewer (view only)")) };
    hint(button(cx, id, label, Press::MechView(!native)), tip, "")
}
/// The embedded editor is the whole window this frame (ui.rs): the pane draws only the editor's strip and the editor.
pub static KICAD_SCREEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static KICAD_POPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The least the pane may shrink to on this frame (`fit`'s third answer, set by ui.rs before the window is drawn).
static PANE_LEAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(crate::local::VIEWER_PX.0);
pub fn set_least(px: f32) { PANE_LEAST.store(px.max(0.).round() as u32, std::sync::atomic::Ordering::Relaxed); }
/// The viewer's width when it was not dragged (`fit`'s fourth answer, set by ui.rs before the window is drawn).
static PANE_SHARE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(crate::local::VIEWER_PX_DEFAULT);
pub fn set_share(px: f32) { PANE_SHARE.store(px.max(0.).round() as u32, std::sync::atomic::Ordering::Relaxed); }
/// The rail's width and the folded sidebar's strip; the thread's least, the viewer's least and a fair viewer (0.14's core/panes.bend:
/// Panes.thread, Panes.least, Panes.fair).
pub const RAIL_W: f32 = 72.0;
pub const STRIP_W: f32 = 44.0;
pub const THREAD_LEAST: f32 = 360.0;
pub const VIEWER_LEAST: f32 = 320.0;
pub const PANE_FAIR: f32 = 480.0;
/// How a window `window_w` wide is shared, as 0.14 did (core/panes.bend), so the rail and the viewer's × never leave the window: the thread
/// keeps THREAD_LEAST and the viewer takes its share of the rest (11/21 of the room beside the sidebar) or its dragged width; opening the
/// viewer where the open sidebar would leave it less than a fair viewer folds the sidebar to its strip for as long as the window is that
/// narrow (`force`: the person unfolded it anyway; then the viewer gives way, down to nothing). Answers (the sidebar drawn open, the thread
/// column's least, the viewer pane's least, the viewer's undragged width).
pub fn fit(window_w: f32, side_w: f32, side_open: bool, force: bool, viewer: bool) -> (bool, f32, f32, f32) {
    let room = window_w - side_w - RAIL_W - THREAD_LEAST;
    let shown = side_open && (force || if viewer { room >= PANE_FAIR } else { room >= 0. });
    let side = if shown { side_w } else { STRIP_W };
    let avail = (window_w - side - RAIL_W).max(0.);
    let thread = THREAD_LEAST.min(avail);
    let least = if viewer { (avail - thread).clamp(0., VIEWER_LEAST) } else { 0. };
    (shown, thread, least, ((window_w - side).max(0.) * 11. / 21.).round())
}
impl Backplane {
    /// Fold or unfold the sidebar as it is shown (Ctrl+B, the fold chevron, the strip's chevron): folding clears `side_force`, unfolding a
    /// sidebar the window folded for want of room shows it anyway (until the window is wide enough again).
    pub(crate) fn side_flip(&mut self, cx: &mut Context<Self>) {
        if self.screens.side_shown { self.screens.side_force = false; if self.sidebar_open { self.sidebar_toggle(cx); } }
        else if !self.sidebar_open { self.screens.side_force = false; self.sidebar_toggle(cx); }
        else { self.screens.side_force = true; self.ui_epoch += 1; cx.notify(); }
    }
}
/// The pane's width: this device's choice (the left edge's drag), else the default; read once from the local file, then kept here.
static PANE_W: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
pub fn pane_width() -> u32 {
    use std::sync::atomic::Ordering::Relaxed;
    if PANE_W.load(Relaxed) == u32::MAX { PANE_W.store(crate::local::Local::load().viewer_px, Relaxed); }
    match PANE_W.load(Relaxed) { 0 => PANE_SHARE.load(Relaxed), w => w }
}
/// The width a drag to window x `x` makes (the pane runs from there to the rail on the right), kept in range and leaving the thread at least
/// THREAD_LEAST wide beside the sidebar (0.14: Panes.room).
pub fn width_for(window_w: f32, x: f32, rail: f32, sidebar: f32) -> u32 {
    let most = ((window_w - rail - sidebar - THREAD_LEAST) as i64).max(crate::local::VIEWER_PX.0 as i64).min(crate::local::VIEWER_PX.1 as i64);
    ((window_w - rail - x).round() as i64).clamp(crate::local::VIEWER_PX.0 as i64, most) as u32
}
struct ResizeDrag;
struct Ghost;
impl Render for Ghost { fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() } }
/// A width from the edge's drag: on screen at once; written to this device's file once the drag rests (300 ms), not on every move (a file write per
/// pointer move made the drag stutter).
static PANE_SAVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn set_pane(this: &mut Backplane, w: u32, cx: &mut Context<Backplane>) {
    use std::sync::atomic::Ordering::Relaxed;
    if PANE_W.load(Relaxed) == w && this.local.viewer_px == w { return }
    PANE_W.store(w, Relaxed);
    this.local.viewer_px = w; this.ui_epoch += 1; cx.notify();
    save_soon(cx);
}
/// This device's file written once a drag rests (300 ms), wherever the pointer is let go.
fn save_soon(cx: &mut Context<Backplane>) {
    use std::sync::atomic::Ordering::Relaxed;
    if !PANE_SAVE.swap(true, Relaxed) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
            PANE_SAVE.store(false, Relaxed);
            let _ = this.update(cx, |this, _| this.local.save());
        }).detach();
    }
}
/// The pane's left edge: drag to resize, double click for the default (the web's split).
fn resize_handle(cx: &mut Context<Backplane>) -> AnyElement {
    div().id("viewer-resize").absolute().left(px(-3.)).top_0().h_full().w(px(7.)).cursor_col_resize().hover(|d| d.bg(rgba(0x80808040)))
        .on_drag(ResizeDrag, |_, _, _, cx| cx.new(|_| Ghost))
        .on_drag_move(cx.listener(|this, e: &DragMoveEvent<ResizeDrag>, window, cx| {
            let side = if this.screens.side_shown { this.local.sidebar_px as f32 } else { STRIP_W };
            let w = width_for(f32::from(window.viewport_size().width), f32::from(e.event.position.x), RAIL_W, side);
            set_pane(this, w, cx);
        }))
        .on_click(cx.listener(|this, e: &ClickEvent, _, cx| { if e.click_count() >= 2 { set_pane(this, 0, cx); } }))
        .into_any_element()
}

/// The sidebar's width a drag of its right edge asks for, in a window `window_w` wide: 200 to 480 px, and never so wide that the thread keeps less
/// than THREAD_LEAST beside a fair viewer (else `fit` would fold the sidebar the moment the viewer opens).
pub const SIDE_DRAG: (f32, f32) = (200., 480.);
pub fn clamp_side(width: f32, window_w: f32) -> f32 {
    let most = (window_w - RAIL_W - THREAD_LEAST - PANE_FAIR).min(SIDE_DRAG.1).max(SIDE_DRAG.0);
    width.round().clamp(SIDE_DRAG.0, most)
}
struct SideDrag;
fn set_side(this: &mut Backplane, w: u32, cx: &mut Context<Backplane>) {
    if this.local.sidebar_px == w { return }
    this.local.sidebar_px = w; this.ui_epoch += 1; cx.notify();
    save_soon(cx);
}
/// The open sidebar's right edge: a 6 px strip over its border (the thread's side of it too), drag to resize, double click for the default width.
/// Kept on this device as the Settings' Sidebar width is (local.rs `sidebar_px`); folding and unfolding keep it.
pub(crate) fn side_handle(cx: &mut Context<Backplane>) -> AnyElement {
    /* i18n-ok: a ui: id the drivers press */ div().flex_none().w_0().h_full().relative().child(crate::ui::with_rect(div().id("sidebar-resize"), || "ui:Sidebar edge".to_string()).absolute().left(px(-3.)).top_0().h_full().w(px(6.)).cursor_col_resize().hover(|d| d.bg(rgba(0x80808040)))
        .on_drag(SideDrag, |_, _, _, cx| cx.new(|_| Ghost))
        .on_drag_move(cx.listener(|this, e: &DragMoveEvent<SideDrag>, window, cx| {
            let w = clamp_side(f32::from(e.event.position.x), f32::from(window.viewport_size().width));
            set_side(this, w as u32, cx);
        }))
        .on_click(cx.listener(|this, e: &ClickEvent, _, cx| { if e.click_count() >= 2 { set_side(this, crate::local::Local::default().sidebar_px, cx); } })))
        .into_any_element()
}

/// Desktop Mech uses embedded SolidCraft rather than `kicad.watch` solid frames.
/// The watch a Mech part needs in Backplane's own viewer (mech_native; SolidCraft opens the file itself). Board, Schematic and 3D are watched by the
/// commands of the action that opened them; a Mech part comes in after a `mech.list` reply, which carries no command, so the window asks for its
/// model itself when the viewer's key moves. `key` is "<kind>|<root>|<path>" (kind 2 is 3D).
pub fn watch_for(open: &str, key: &str, last: &str) -> Option<Value> {
    if open != "mech" || key.is_empty() || key == last { return None }
    let mut p = key.splitn(3, '|');
    let (k, root, path) = (p.next()?, p.next()?, p.next()?);
    let kind = match k { "0" => "board", "1" => "schematic", "2" => "3d", _ => return None };
    Some(serde_json::json!({"kind": kind, "root": root, "path": path, "tree": ""}))
}
static WATCHED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub fn follow(tx: &tokio::sync::mpsc::Sender<Command>, thread: &Value) {
    let open = thread["viewer"]["open"].as_str().unwrap_or("");
    let key = thread["viewer"]["key"].as_str().unwrap_or("");
    let mut last = WATCHED.lock().unwrap();
    if open != "mech" || !mech_native(thread) { if !last.is_empty() { last.clear(); } return }
    if let Some(p) = watch_for(open, key, &last) {
        if tx.try_send(Command::Rpc("kicad.watch".into(), super::settings::Secret(p), "watch")).is_ok() { *last = key.to_string(); }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hub_distinguishes_a_dock_from_legacy_split() {
        use super::is_tiled;
        use serde_json::json;
        assert!(is_tiled(&json!({"tiled":true})));
        assert!(!is_tiled(&json!({"tiled":false,"splitLimits":{}})));
        assert!(is_tiled(&json!({"splitLimits":{}})));
        assert!(!is_tiled(&json!({"open":"split","layout":{"root":{"type":"split"}}})));
    }
    /// An agent's show names every kind with its full path and a token; a hub that advertises tokens gets all three back unchanged in `view-show`, any
    /// other hub (an older one) gets plain `view` exactly as before.
    #[test] fn an_agents_show_round_trips_kind_path_and_token_or_falls_back_to_plain_view() {
        use crate::hub::Command; use serde_json::json;
        let new_hub = json!({"showToken": true}); let old_hub = json!({"open": "board"});
        let shows = [("board", "/p/a.kicad_pcb"), ("pcb", "/p/a.kicad_pcb"), ("schematic", "/p/sub/b.kicad_sch"), ("3d", "/p/a.kicad_pcb"), ("gerbers", "/p/mfg/rev1"), ("split", "/p/a.kicad_pcb"),
            ("mech", "/p/mech/case.step"), ("3d", "/p/mech/case.step"), ("files", "/p/docs"), ("browser", ""), ("", "/p/a.kicad_sch")];
        for (i, (k, p)) in shows.iter().enumerate() {
            let tok = format!("show-{i}");
            let c = super::show_command(&new_hub, k, p, &tok).unwrap_or_else(|| panic!("{k} {p}: no page"));
            assert!(matches!(&c, Command::Action(a, v) if a == "view-show" && *v == format!("{k}\t{p}\t{tok}")), "{k} {p}: {c:?}");
            // an older hub: plain `view`, as before; a hub that says nothing of tokens, or a push with none
            let o = super::show_command(&old_hub, k, p, &tok).unwrap();
            assert!(matches!(&o, Command::Action(a, _) if a == "view"), "{k} {p}: {o:?}");
            let none = super::show_command(&new_hub, k, p, "").unwrap();
            assert!(matches!(&none, Command::Action(a, _) if a == "view"));
        }
        assert!(matches!(super::show_command(&old_hub, "mech", "/p/mech/case.step", "t"), Some(Command::Action(a, v)) if a == "view" && v == "mech\t/p/mech/case.step"));
        assert!(super::show_command(&new_hub, "teapot", "", "t").is_none(), "a kind with no page is ignored");
    }
    /// An agent's `viewer_show` reaches the hub as `view-show` (idempotent: focus or retarget, never close or toggle); a rail press stays `view`.
    #[test] fn a_rail_press_stays_view() {
        use crate::hub::Command;
        assert!(matches!(super::view_kind("files"), Command::Action(a, v) if a == "view" && v == "files"));
    }
    /// #1347: Open in KiCad is offered only on Board, Schematic and 3D, and there only while the page's document is in the project (the
    /// hub's `has`; absent: as before). Files, Review, Mech, Browser and Split never: the pane is not drawn there, and the press did nothing.
    #[test] fn edit_is_offered_only_on_a_design_page_whose_document_exists() {
        use serde_json::json;
        let tabs = json!([{"value": "board"}, {"value": "schematic"}]);
        let v = |has: serde_json::Value| { let mut v = json!({"choices": tabs}); if !has.is_null() { v["has"] = has; } v };
        let pages = ["board", "3d", "schematic", "files", "review", "mech", "browser", "split"];
        let offer = |v: &serde_json::Value| pages.iter().map(|p| super::edit_design(v, p)).collect::<Vec<_>>();
        //                                                        board  3d     sch    files  review mech   browser split
        assert_eq!(offer(&v(json!({"board": false, "schematic": true}))), [false, false, true, false, false, false, false, false], "schematic only");
        assert_eq!(offer(&v(json!({"board": true, "schematic": false}))), [true, true, false, false, false, false, false, false], "board only");
        assert_eq!(offer(&v(json!({"board": true, "schematic": true}))), [true, true, true, false, false, false, false, false], "both");
        assert_eq!(offer(&v(serde_json::Value::Null)), [true, true, true, false, false, false, false, false], "has absent: the design pages as before");
        assert_eq!(super::page_document(&v(serde_json::Value::Null), "board"), None);
        assert!(!super::edit_design(&json!({"choices": [{"value": "mech"}]}), "board"), "no board or schematic among the pages: none, as before");
    }
    /// #1347: an Edit asked for from a page with no editor of its own (a context menu, the boards menu, a script, a kept Edit) goes to the
    /// design page whose document the project has; neither: nothing (said, no KiCad); a design page: here.
    #[test] fn an_edit_from_a_page_without_an_editor_goes_to_a_design_page_the_project_has() {
        use serde_json::json;
        use super::{edit_go, EditGo};
        let v = |has: serde_json::Value| json!({"has": has});
        for page in ["files", "review", "mech", "browser", "split", ""] {
            assert_eq!(edit_go(&v(json!({"board": false, "schematic": true})), page), EditGo::To("schematic"), "{page}: schematic only");
            assert_eq!(edit_go(&v(json!({"board": true, "schematic": false})), page), EditGo::To("board"), "{page}: board only");
            assert_eq!(edit_go(&v(json!({"board": true, "schematic": true})), page), EditGo::To("board"), "{page}: both, the board");
            assert_eq!(edit_go(&v(json!({"board": false, "schematic": false})), page), EditGo::Nothing, "{page}: neither");
            assert_eq!(edit_go(&json!({}), page), EditGo::To("board"), "{page}: has absent, the board as before");
        }
        for page in ["board", "schematic", "3d"] { assert_eq!(edit_go(&v(json!({"board": false, "schematic": false})), page), EditGo::Here, "{page}"); }
    }
    /// #1199: whether the page holds the embedded editor, the one rule `page` mounts it by and the pane hides KiCad's frame by (macOS).
    #[test] fn the_page_holds_the_editor_only_while_it_draws_it() {
        use serde_json::json;
        let t = |v: serde_json::Value| json!({"id": "t1", "viewer": v});
        assert!(super::holds_editor(&t(json!({"open": "board"}))), "the Board page draws the editor");
        assert!(super::holds_editor(&t(json!({"open": "schematic"}))) && super::holds_editor(&t(json!({"open": "3d"}))));
        // KiCad's GerbView in the pane (Open in GerbView: the Board page, Edit on, the pane's override GERBVIEW) is still the Board page
        assert!(super::holds_editor(&t(json!({"open": "board", "gerbers": false, "gerberFiles": ["a.gbr"]}))), "GerbView in the pane");
        assert!(!super::holds_editor(&t(json!({"open": ""}))), "the viewer closed (X, the rail, a key, the hub): no editor");
        assert!(!super::holds_editor(&json!({"id": "t1"})), "no viewer at all");
        for k in ["files", "mech", "browser", "split", "review"] { assert!(!super::holds_editor(&t(json!({"open": k}))), "{k}: Backplane's own page"); }
        assert!(!super::holds_editor(&t(json!({"open": "board", "gerbers": true}))), "the Gerbers page is Backplane's own");
        // a Board press from the Gerbers page: the Board page (the editor's) until the hub shows it; not answered by the Gerbers page's own "board"
        let gerbers = t(json!({"open": "board", "gerbers": true}));
        let _ = super::rail_command(&gerbers["viewer"], false, None, "board");
        assert_eq!(super::editor_press(&gerbers["viewer"]).as_deref(), Some("board"), "the press waits for the hub");
        // meanwhile page() draws the board loading over the Gerbers picture (editor_page: gerbers), not the editor: so does holds_editor
        assert!(!super::holds_editor(&gerbers), "not yet the editor's page");
        assert!(super::holds_editor(&t(json!({"open": "board"}))), "the hub shows the Board page: the editor's");
        super::forget_press();
        assert!(!super::holds_editor(&json!({"id": "t1", "viewer": {"open": "board"}, "diff": {"files": []}})), "a Diff over the page");
        // a press on Board with the viewer shut: the page holds the editor from the press, every frame until the hub answers, though the
        // editor's page reads the press each frame (it took the press as answered at its first frame, and the next had the viewer shut)
        let shut = t(json!({"open": ""}));
        let _ = super::rail_command(&shut["viewer"], false, None, "board");
        for _ in 0..3 { assert!(super::holds_editor(&shut), "the press holds the page"); assert_eq!(super::editor_press(&shut["viewer"]).as_deref(), Some("board")); }
        // the hub's picture shows the Board page: the press is answered
        assert_eq!(super::editor_press(&json!({"open": "board"})), None);
        assert!(!super::holds_editor(&shut), "answered, the shut picture is the viewer shut");
        // `page` mounts the editor by the same rule
        assert!(super::editor_page("board", &json!({}), false) && !super::editor_page("board", &json!({}), true) && !super::editor_page("files", &json!({}), false));
    }
    /// The pane's words in Japanese: whose machine KiCad opens on, a Split pane's toggle, a probed part on another sheet.
    #[test] fn the_panes_words_read_in_japanese() {
        crate::i18n::with_lang("ja", || {
            assert_eq!(kicad_open_label(Some("desktop.tail9e0cf2.ts.net:8451"), None), "desktopのKiCadで開く"); assert_eq!(kicad_open_label(None, None), "KiCadで開く");
            assert_eq!(crate::i18n::tf("gpui.c.split.hide", &[("name", crate::i18n::trs("Schematic").into())]), "回路図を隠す");
            assert_eq!(crate::i18n::tf("gpui.c.probe.on.sheet", &[("ref", "C39".into()), ("sheet", "power".into())]), "C39はシートpowerにあります");
            assert_eq!(crate::i18n::trs(REVERT_ASK).chars().next(), Some('フ'));
        });
    }
    #[test] fn a_narrow_window_keeps_the_rail_as_0_14_shared_the_panes() {
        let (side, rail) = (264., RAIL_W);
        for w in [700., 800., 900., 1100., 1176., 1280., 1600., 1920.] { for viewer in [false, true] { for force in [false, true] {
            let (shown, thread, pane, _) = fit(w, side, true, force, viewer);
            let used = if shown { side } else { STRIP_W } + rail + thread + pane;
            assert!(used <= w + 0.5, "{w} viewer={viewer} force={force}: {used} > {w}");
            assert_eq!(thread, THREAD_LEAST, "{w}: the thread keeps its least");
            if viewer && !force { assert!(pane > 0., "{w}: the viewer keeps some room"); }
        } } }
        assert_eq!(fit(1920., side, true, false, true), (true, THREAD_LEAST, VIEWER_LEAST, 867.), "wide: sidebar open, the viewer's share");
        // a panel at the design's side: the pane grows until the design has a fair width beside it, the thread giving way down to its least
        assert_eq!(with_panel(596., 0., 705.), 596., "no panel: the pane's own width");
        assert_eq!(with_panel(596., 400., 705.), 705., "a 1400 px window: the thread gives all it can (the panel then gives the rest, mgmt::fit)");
        assert_eq!(with_panel(700., 400., 905.), 880., "room enough: the design gets its fair 480 beside a 400 px panel");
        assert_eq!(with_panel(900., 400., 1200.), 900., "a wide pane holds both as it is");
        assert_eq!(with_panel(596., 400., 500.), 596., "never narrower than without the panel");
        assert_eq!(fit(1280., side, true, false, true).0, true, "a fair viewer still fits beside the open sidebar");
        assert_eq!(fit(1100., side, true, false, true), (false, THREAD_LEAST, VIEWER_LEAST, 553.), "less than a fair viewer: the sidebar folds to its strip");
        assert_eq!(fit(1100., side, true, false, false).0, true, "no viewer: nothing folds");
        assert_eq!(fit(700., side, true, false, true), (false, THREAD_LEAST, 224., 344.), "then the viewer gives way");
        assert_eq!(fit(900., side, true, true, true), (true, THREAD_LEAST, 204., 333.), "unfolded anyway: the viewer gives way, the rail stays");
        assert_eq!(fit(900., side, false, false, true).0, false, "folded stays folded");
        assert_eq!(width_for(1600., 400., 72., 264.), 904, "a drag may leave the thread its least (0.14's room), no more");
    }

    use super::*;
    use core::prelude::v1::test;
    fn j(s: &str) -> Value { serde_json::from_str(s).unwrap() }
    #[test] fn the_pane_is_up_at_the_press_and_down_at_the_press_that_shuts_it() {
        let shut = j(r#"{"viewer":{"open":""}}"#); let board = j(r#"{"viewer":{"open":"board","choices":[{"label":"Board","value":"board","on":true}]}}"#);
        assert!(!is_open(&shut));
        let _ = rail_command(&shut["viewer"], false, None, "board");
        assert!(is_open(&shut), "pressed: up before the hub answers");
        assert!(is_open(&board), "answered");
        let _ = rail_command(&board["viewer"], false, None, "board");
        assert!(!is_open(&board), "a press that shuts it: down before the hub answers");
        assert!(!is_open(&shut));
    }
    #[test] fn a_press_shows_its_page_until_the_hub_has_answered() {
        assert!(matches!(rail_command(&j(r#"{"open":""}"#), false, None, "board"), Command::Action(a, k) if a == "view" && k == "board"));
        assert_eq!(pressed(""), Some("board".to_string()), "pressed, not answered: the pane opens as Board at once");
        assert_eq!(pressed("board"), None, "the hub shows it: the press is done");
        let _ = rail_command(&j(r#"{"open":"board","choices":[{"label":"Board","value":"board","on":true}]}"#), false, None, "board");
        assert_eq!(pressed("board"), Some(String::new()), "a press on the lit kind shuts at once");
        assert_eq!(pressed(""), None);
        let _ = rail_command(&j(r#"{"open":""}"#), false, None, "files");
        assert_eq!(pressed("image"), None, "a file opened from Files answers a Files press");
    }
    #[test] fn a_press_from_one_page_to_another_shows_the_pressed_page_loading_until_the_hub_shows_it() {
        let th = |o: &str| j(&format!(r#"{{"viewer":{{"open":"{o}","choices":[{{"label":"Board","value":"board","on":{}}},{{"label":"Schematic","value":"schematic","on":{}}},{{"label":"3D","value":"3d","on":{}}}]}}}}"#, o == "board", o == "schematic", o == "3d"));
        let board = th("board");
        let _ = rail_command(&board["viewer"], false, None, "schematic");
        assert_eq!(pane_page(&board, false), Some(("schematic".into(), true)), "the Schematic tab lit: its page loading at once, not the board until the hub answers");
        // rapid switches: only the last press counts, so the earlier page's arrival never hides the 3D tab's loading
        let _ = rail_command(&board["viewer"], false, Some("schematic"), "3d");
        assert_eq!(pane_page(&th("schematic"), false), Some(("3d".into(), true)), "Schematic came first: 3D still loading");
        assert_eq!(pane_page(&th("3d"), false), Some(("3d".into(), false)), "3D shown: the press is done");
        // KiCad in the pane switches its own frames: the pane is left to it
        let _ = rail_command(&board["viewer"], false, None, "schematic");
        assert_eq!(pane_page(&board, true), Some(("board".into(), false)));
        // the hub refused: nothing is coming, the shown page is back
        forget_press();
        assert_eq!(pane_page(&board, false), Some(("board".into(), false)));
    }
    #[test] fn split_panes_are_put_away_and_brought_back_one_at_a_time_and_the_last_one_stays() {
        assert!(split_shows("", "sch") && split_shows("", "pcb") && split_shows("", "3d"));
        assert_eq!(split_flip("", "pcb"), "pcb");
        assert_eq!(split_flip("pcb", "3d"), "pcb 3d");
        assert_eq!(split_flip("pcb 3d", "sch"), "pcb 3d", "the last pane shown stays");
        assert_eq!(split_flip("pcb 3d", "pcb"), "3d");
        assert_eq!(split_flip("3d", "3d"), "");
        assert_eq!(split_flip("pcb", "nope"), "pcb");
        assert!(!split_shows("sch 3d", "3d") && split_shows("sch 3d", "pcb"));
    }
    #[test] fn a_split_divider_keeps_each_pane_room_for_its_head() {
        assert!((split_share(0., true, 1000.) - 1.15 / 2.15).abs() < 1e-6, "the schematic's default share is 0.14's");
        assert_eq!(split_share(0., false, 1000.), 0.5);
        assert_eq!(split_share(0.05, true, 1000.), 0.14, "140 px of 1000 at least");
        assert_eq!(split_share(0.99, false, 1000.), 0.86);
        assert_eq!(split_share(0.3, true, 200.), 0.45, "a small pane: never less than 45 percent each way");
        assert!((share_at(600., 100., 1000.) - 0.5).abs() < 1e-6);
    }
    #[test] fn a_part_on_another_sheet_is_found_by_its_reference() {
        let sheets = super::super::plot::sheet_rows("0\t0\tRoot\t/p/top.kicad_sch\n1\t1\tPower\t/p/power.kicad_sch");
        let refs = super::super::plot::sheet_refs("/p/top.kicad_sch\tJ1\n/p/power.kicad_sch\tC39\tU2");
        assert_eq!(super::super::plot::sheet_of(&sheets, &refs, "1|/p|", "C39"), Some(1));
        assert_eq!(super::super::plot::sheet_of(&sheets, &refs, "1|/p|/p/power.kicad_sch", "C39"), None, "on show: nothing to say");
        assert_eq!(super::super::plot::sheet_of(&sheets, &refs, "1|/p|/p/power.kicad_sch", "J1"), Some(0));
        assert_eq!(super::super::plot::sheet_of(&sheets, &refs, "1|/p|", "J1"), None);
        assert_eq!(super::super::plot::sheet_of(&sheets, &refs, "1|/p|", "Q9"), None);
    }
    #[test] fn the_probe_card_is_a_head_and_at_most_four_rows() {
        let c = super::super::plot::card("pad 1;net=GND;type=smd;shape=custom;ref=H9;value=M2 standoff;footprint=SMTSO;layer=F.Cu").unwrap();
        let r = card_rows(&c);
        assert_eq!(r.len(), 4); assert_eq!(r[0], ("piece".to_string(), "pad 1".to_string())); assert_eq!(r[1].0, "footprint");
        assert!(card_links(&c).is_empty(), "a part with no numbers and no datasheet has no links");
    }
    /// Issue #2581: a part's numbers are rows of their own (to copy), and its datasheet and a search for it are links.
    #[test] fn a_parts_card_shows_its_numbers_and_links() {
        let c = super::super::plot::card("pad 1;net=GND;type=smd;shape=custom;ref=R6;value=220k;footprint=R_0402;mpn=RC0402 FR;lcsc=C25768;datasheet=https://example.com/r.pdf?x=1;layer=F.Cu").unwrap();
        let r = card_rows(&c);
        assert_eq!(r.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["piece", "MPN", "LCSC", "footprint", "layer", "type"]);
        assert_eq!(r[1].1, "RC0402 FR");
        assert_eq!(card_links(&c), [(CARD_DATASHEET, "https://example.com/r.pdf?x=1".to_string()), (CARD_SEARCH, "https://www.lcsc.com/search?q=C25768".to_string())]);
        // no LCSC number: the part number is searched; a datasheet that is not a web address is no link
        let c = super::super::plot::card("symbol;ref=U1;value=LDO;mpn=AP2112K-3.3;datasheet=file:///x.pdf").unwrap();
        assert_eq!(card_links(&c), [(CARD_SEARCH, "https://www.google.com/search?q=AP2112K-3.3".to_string())]);
    }
    #[test] fn the_probe_chip_names_a_part_by_its_reference() {
        let c = super::super::plot::card("fp_poly;ref=C5;value=47uF 100V;net=GND").unwrap();
        assert_eq!(probe_words(&c), vec!["C5", "47uF 100V", "GND"]);
        let p = super::super::plot::card("pin 3;name=EN;type=input;symbol=U2;net=/EN").unwrap();
        assert_eq!(probe_words(&p), vec!["U2 pin 3", "/EN"], "a pin names its part");
        let n = super::super::plot::card("track;net=/NRST").unwrap();
        assert_eq!(probe_words(&n), vec!["track", "/NRST"]);
    }
    #[test] fn open_in_kicad_names_the_machine_when_the_hub_is_another() {
        assert_eq!(kicad_open_label(Some("127.0.0.1:3797"), None), "Open in KiCad"); assert_eq!(kicad_open_label(None, None), "Open in KiCad"); assert_eq!(kicad_open_label(Some("127.0.0.1:3797"), Some("desktop")), "Open in KiCad on desktop"); assert_eq!(kicad_open_label(None, Some("")), "Open in KiCad");
        assert_eq!(kicad_open_label(Some("desktop.tail9e0cf2.ts.net:8451"), None), "Open in KiCad on desktop");
    }
    #[test] fn open_in_kicad_is_one_button_the_pane_where_the_window_can_hold_kicad() {
        use super::{kicad_offer as o, KicadOffer::*};
        // this computer's hub: Open in KiCad is the editor in the pane (and View while it is), never a separate KiCad app beside it
        assert_eq!(o(true, false, false, false, true), Pane); assert_eq!(o(true, false, false, true, true), Pane);
        assert_eq!(o(true, false, true, false, true), None, "a diff is no document to edit");
        // a hub on another machine, or another machine's thread: KiCad opens there
        assert_eq!(o(true, false, false, false, false), There); assert_eq!(o(true, false, true, false, false), There); assert_eq!(o(true, false, false, true, false), None);
        // nothing KiCad on show, or a Gerber set
        for holds in [true, false] { assert_eq!(o(false, false, false, false, holds), None); assert_eq!(o(true, true, false, false, holds), None); }
    }
    #[test] fn open_in_kicad_is_offered_with_a_board_or_a_schematic() {
        assert!(has_design(&serde_json::json!({"choices":[{"label":"Board","value":"board"},{"label":"Files","value":"files"}]})));
        assert!(has_design(&serde_json::json!({"choices":[{"label":"Schematic","value":"schematic"}]})));
        assert!(!has_design(&serde_json::json!({"choices":[{"label":"Files","value":"files"}]}))); assert!(!has_design(&serde_json::json!({})));
    }
    #[test] fn a_pane_names_what_it_shows() {
        let j = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        assert_eq!(source(&j(r#"{"open":"board","key":"0|/p|","boards":[{"label":"boards/a","value":"boards/a.kicad_pcb","on":false},{"label":"boards/x","value":"boards/x.kicad_pcb","on":true}]}"#), false), "boards/x.kicad_pcb");
        assert_eq!(source(&j(r#"{"open":"board","key":"0|/p|/p/hw/y.kicad_pcb"}"#), false), "y.kicad_pcb", "a board opened from Files");
        assert_eq!(source(&j(r#"{"open":"schematic","key":"1|/p|","choices":[{"label":"Schematic","value":"schematic","on":true}]}"#), false), "Schematic", "the project's own: the page's name");
        assert_eq!(source(&j(r#"{"open":"files","files":{"trail":[{"label":"Project"},{"label":"boards"},{"label":"x"}]}}"#), false), "boards/x");
        assert_eq!(source(&j(r#"{"open":"files","files":{"trail":[{"label":"Project"}]},"choices":[{"label":"Files","value":"files","on":true}]}"#), false), "Files");
        assert_eq!(source(&j(r#"{"open":"image","file":{"name":"shot.png"}}"#), false), "shot.png");
        assert_eq!(source(&j(r#"{"open":"board"}"#), true), "Diff");
        assert!(matches!(kicad_open(&serde_json::json!({})), Command::Action(a, v) if a == "kicad-open" && v.is_empty()));
        assert!(matches!(kicad_open(&serde_json::json!({"key":"0|/p|/p/b.kicad_pcb"})), Command::Action(_, v) if v == "0|/p|/p/b.kicad_pcb"));
        assert_eq!(shown_key(&serde_json::json!({"key":"split|/p|","panes":[{"key":"1|/p|/p/a.kicad_sch"},{"key":"0|/p|"}]})), "1|/p|/p/a.kicad_sch");
    }
    #[test] fn tabs_files_and_diff_parse_from_the_hubs_rows() {
        let v = j(r#"{"open":"files","choices":[{"label":"Board","value":"board","on":false},{"label":"Files","value":"files","on":true}],
            "files":{"trail":[{"label":"project","action":"fm-cd","value":""}],"rows":[{"label":"src","action":"fm-cd","value":"src","detail":"","kind":"folder","icon":"folder"},{"label":"a.rs","action":"fm-open","value":"a.rs","detail":"1 KB","kind":"text","icon":"file"}],"ready":true}}"#);
        assert_eq!(tabs(&v).iter().map(|t| (t.value.as_str(), t.on)).collect::<Vec<_>>(), [("board", false), ("files", true)]);
        assert_eq!(crumbs(&v["files"])[0].action, "fm-cd");
        let r = file_rows(&v["files"]); assert_eq!((r[0].kind.as_str(), r[1].detail.as_str()), ("folder", "1 KB"));
        let d = diff_files(&j(r#"{"summary":"1 file","files":[{"name":"a.rs","status":"M","lines":[{"k":4,"t":"@@ -1 +1 @@","o":"","n":""},{"k":2,"t":"old","o":"1","n":""},{"k":1,"t":"new","o":"","n":"1"}]}]}"#));
        assert_eq!(d[0].lines.len(), 3); assert_eq!((diff_sign(d[0].lines[1].k), diff_sign(d[0].lines[2].k), diff_sign(4)), ("-", "+", " "));
    }
    // a diff copied from the Diff page pastes into an editor as the lines themselves: one a row, no +/- gutter, no line numbers
    // the sidebar's edge drags from 200 to 480 px, and never takes the room a fair viewer needs beside the thread (else opening it folds the sidebar)
    #[test] fn the_sidebar_edge_drags_within_its_range_and_leaves_the_thread_and_a_viewer_room() {
        assert_eq!((clamp_side(369.4, 1400.), clamp_side(120., 1400.), clamp_side(900., 1400.)), (369., 200., 480.));
        assert_eq!(clamp_side(450., 1200.), 288., "1200 - rail 72 - thread 360 - fair viewer 480");
        assert_eq!(clamp_side(450., 800.), 200., "a narrow window: the least, the fold of `fit` decides the rest");
        for (w, x) in [(1400., 480.), (1200., 288.)] { assert!(fit(w, clamp_side(x, w), true, false, true).0, "the viewer opens beside it at {w}"); }
        assert!(crate::local::SIDEBAR_PX.1 as f32 >= SIDE_DRAG.1 && (crate::local::SIDEBAR_PX.0 as f32) <= SIDE_DRAG.0, "a dragged width survives the file's own clamp");
        assert_eq!(crate::local::Local::default().sidebar_px, 264, "double click: the default as it was");
    }
    #[test] fn a_diffs_lines_copy_without_their_gutter_one_a_row() {
        let d = diff_files(&j(r#"{"summary":"1 file, +2 −1","files":[{"name":"notes.txt","status":"modified","lines":[{"k":4,"t":"@@ -1,2 +1,3 @@","o":"","n":""},{"k":0,"t":"alpha line one","o":"1","n":"1"},{"k":2,"t":"beta line two","o":"2","n":""},{"k":1,"t":"beta line 2","o":"","n":"2"},{"k":1,"t":"","o":"","n":"3"},{"k":1,"t":"gamma line three","o":"","n":"4"}]}]}"#));
        let reg: Reg = Default::default(); reg.borrow_mut().begin_outside();
        // as diff_body registers them: the file's name, then each line's text (the numbers and the sign are drawn beside, no block of their own)
        let _ = timeline::line_text(&reg, false, d[0].name.clone(), "");
        for l in &d[0].lines { let _ = timeline::line_text(&reg, false, l.t.clone(), ""); }
        let r = reg.borrow(); let all = r.span(false).unwrap();
        assert_eq!(super::super::select::extract(&r.texts(), &all), "notes.txt\n@@ -1,2 +1,3 @@\nalpha line one\nbeta line two\nbeta line 2\n\ngamma line three");
        let three = super::super::select::Selection { anchor: super::super::select::Pos { block: 3, off: 0 }, head: super::super::select::Pos { block: 6, off: 5 } };
        assert_eq!(super::super::select::extract(&r.texts(), &three), "beta line two\nbeta line 2\n\ngamma", "a drag over lines: their text, an empty line kept");
    }
    #[test] fn file_rows_take_the_icon_of_what_they_open_as_and_listed_only_ones_are_dim() {
        assert_eq!((file_icon("board"), file_icon("schematic"), file_icon("folder"), file_icon("pdf"), file_icon("text"), file_icon("")), ("circuit-board", "cpu", "folder", "file-text", "file", "file"));
        assert!(file_listed_only("") && file_listed_only("other") && !file_listed_only("text") && !file_listed_only("board") && !file_listed_only("folder"));
    }
    #[test] fn a_rail_press_on_the_lit_kind_shuts_the_viewer_and_any_other_opens_it() {
        let shut = |c: Command| matches!(c, Command::Action(a, v) if a == "view" && v.is_empty());
        let opens = |c: Command, k: &str| matches!(c, Command::Action(a, v) if a == "view" && v == k);
        let board = j(r#"{"open":"board","choices":[{"label":"Board","value":"board","on":true},{"label":"Files","value":"files","on":false}]}"#);
        assert!(shut(rail_command(&board, false, None, "board")), "Board on show, Board pressed: the viewer shuts");
        assert!(opens(rail_command(&board, false, None, "schematic"), "schematic"), "another kind opens");
        assert!(opens(rail_command(&board, true, None, "board"), "board"), "Diff covers the board: Board shows it again");
        let closed = j(r#"{"open":"","choices":[{"label":"Board","value":"board","on":false}]}"#);
        assert!(opens(rail_command(&closed, false, None, "board"), "board") && opens(rail_command(&Value::Null, false, None, "board"), "board"), "nothing open: it opens");
        // pressed and not answered yet: the rail already shows it lit, so a second press shuts it; a press after Close opens again
        assert!(shut(rail_command(&closed, false, Some("board"), "board")));
        assert!(opens(rail_command(&board, false, Some(""), "board"), "board"), "Close pressed, the hub not caught up: Board opens");
        // pages with no tab (Split, Browser) and a file opened from Files are lit and shut as well
        assert!(shut(rail_command(&j(r#"{"open":"split","choices":[{"label":"Board","value":"board","on":false}]}"#), false, None, "split")));
        assert!(shut(rail_command(&j(r#"{"open":"browser"}"#), false, None, "browser")));
        assert!(shut(rail_command(&j(r#"{"open":"image","choices":[{"label":"Files","value":"files","on":true}]}"#), false, None, "files")));
        assert_eq!(active_kind(&j(r#"{"open":"pdf"}"#), None), "files");
    }
    #[test] fn opening_and_closing_are_the_idempotent_view_action() {
        for c in [view_kind("board"), view_kind("board"), view_kind("schematic")] { match c { Command::Action(a, v) => { assert_eq!(a, "view"); assert!(v == "board" || v == "schematic"); } c => panic!("{c:?}") } }
        match close() { Command::Action(a, v) => assert_eq!((a.as_str(), v.as_str()), ("view", "")), c => panic!("{c:?}") }
    }
    #[test] fn the_3d_page_is_put_away_when_no_page_draws_it() {
        let t = |v: &str| j(v);
        assert!(shows_solid(&t(r#"{"viewer":{"open":"3d"}}"#)) && shows_solid(&t(r#"{"viewer":{"open":"split"}}"#)));
        assert!(!shows_solid(&t(r#"{"viewer":{"open":"mech"}}"#)), "desktop mech uses embedded SolidCraft");
        assert!(shows_solid(&t(r#"{"viewer":{"open":"mech"},"mechView":"backplane"}"#)), "unless Backplane's own viewer is the one set");
        assert!(!shows_solid(&t(r#"{"viewer":{"open":"board"}}"#)), "another page");
        assert!(!shows_solid(&t(r#"{"viewer":{"open":""}}"#)) && !shows_solid(&Value::Null), "the pane closed, or no thread");
        assert!(!shows_solid(&t(r#"{"viewer":{"open":"3d"},"diff":{}}"#)), "a diff drawn over it");
    }
    #[test] fn the_3d_page_waits_for_its_own_frame() {
        assert!(solid_ready("2|/a|", "2|/a|")); assert!(!solid_ready("2|/b|", "2|/a|"), "another project's model stays off the screen");
        assert!(!solid_ready("2|/a|mech/new.step", "2|/a|mech/old.step"), "a new part waits for its frame"); assert!(solid_ready("", ""));
        // a frame accepted but not decoded yet: the page still holds nothing (or the old key), so it is not ready
        assert!(!solid_ready("2|/a|", "")); assert!(!solid_ready("2|/b|", "2|/a|"));
    }
    #[test] fn hiding_and_pinning_models_does_not_change_the_catalog() {
        let v = serde_json::json!({"mech":{"parts":[{"value":"head","role":"assembly"},{"value":"bolt","role":"part"},{"value":"frame","onShelf":true}]}});
        let mut prefs = std::collections::BTreeMap::new();
        assert_eq!(shelf_parts(&v,&prefs,false).len(),2);
        prefs.insert("head".into(),false);
        prefs.insert("bolt".into(),true);
        assert_eq!(shelf_parts(&v,&prefs,false)[0].0.value,"bolt");
        assert_eq!(shelf_parts(&v,&prefs,true).len(),3);
        assert_eq!(mech_parts(&v).len(),3);
    }
    #[test] fn search_disambiguates_duplicate_part_names_among_four_hundred() {
        let parts: Vec<_> = (0..400).map(|i| serde_json::json!({"value":format!("mech/set-{i}/part.step"),"label":"part.step"})).collect();
        let viewer = serde_json::json!({"mech":{"parts":parts}});
        assert_eq!(matching_parts(&viewer, "PART.step").len(), 400);
        assert_eq!(matching_parts(&viewer, "set-399/")[0].value, "mech/set-399/part.step");
    }
    #[test] fn mech_controls_keep_part_paths_and_the_refresh_action() {
        let viewer = serde_json::json!({"mech":{"parts":[{"label":"Shell","value":"mech/body.step","on":true}]}});
        let tools = mech_controls(&viewer);
        assert_eq!(tools.len(), 2);
        let expected = [("mech-part-0", "Shell".to_owned(), true, "mech-part", "mech/body.step"),
            ("mech-refresh", trs("Refresh"), false, "mech-refresh", "")];
        for (tool, (id, label, active, action, value)) in tools.iter().zip(expected) {
            assert_eq!((&*tool.id, &tool.label, tool.active, tool.enabled), (id, &label, active, true));
            assert!(matches!(&tool.action, Command::Action(a, v) if a == action && v == value));
        }
    }
    #[test] fn the_mech_part_on_show_and_each_chip_download_as_the_hub_says() {
        let v = j(r#"{"mech":{"down":"/files/get?thread=t&path=mech%2Fa.step","downName":"a.step","parts":[{"label":"a","value":"mech/a.step","down":"/files/get?thread=t&path=mech%2Fa.step","downName":"a.step"},{"label":"b","value":"mech/b.step"}]}}"#);
        assert_eq!(down_of(&v["mech"]), Some(("/files/get?thread=t&path=mech%2Fa.step".into(), "a.step".into())));
        assert_eq!(arr(&v["mech"], "parts").map(down_of).collect::<Vec<_>>(), [Some(("/files/get?thread=t&path=mech%2Fa.step".into(), "a.step".into())), None]);
        assert_eq!(down_of(&Value::Null), None);
    }
    #[test] fn the_mech_picker_groups_as_the_hub_orders_and_folds_exports_until_asked() {
        let v = j(r#"{"mech":{"parts":[
            {"label":"robot","value":"mech/robot.sc","group":"Assemblies","kind":"Assembly","role":"assembly"},
            {"label":"arm","value":"mech/arm.sc","group":"Sub-assemblies","kind":"Sub-assembly","role":"subassembly","on":true},
            {"label":"plate","value":"mech/plate.sc","group":"Parts","kind":"Part","role":"part"},
            {"label":"plate","value":"mech/plate.step","group":"Exports","kind":"Export","role":"export","folded":true},
            {"label":"robot","value":"build/v1/robot.sc","group":"Build outputs","kind":"Build","role":"variant","folded":true}]}}"#);
        let none = std::collections::HashSet::new();
        let rows = pick_rows(&v, "", &none);
        let heads: Vec<(String, usize, bool)> = rows.iter().filter_map(|r| match r { PickRow::Head { label, count, shut, .. } => Some((label.clone(), *count, *shut)), _ => None }).collect();
        assert_eq!(heads, [("Assemblies".into(), 1, false), ("Sub-assemblies".into(), 1, false), ("Parts".into(), 1, false), ("Exports".into(), 1, true), ("Build outputs".into(), 1, true)]);
        assert_eq!(rows.iter().filter(|r| matches!(r, PickRow::Item(_))).count(), 3, "exports and build outputs are out of the way");
        let opened: std::collections::HashSet<String> = ["Exports".to_string()].into();
        assert_eq!(pick_rows(&v, "", &opened).iter().filter(|r| matches!(r, PickRow::Item(_))).count(), 4, "a heading opens its group");
        let found = pick_rows(&v, "robot", &none);
        assert_eq!(found.iter().filter_map(|r| match r { PickRow::Item(p) => Some(p.value.as_str()), _ => None }).collect::<Vec<_>>(), ["mech/robot.sc"], "a search finds the designs first");
        assert!(matches!(found.last(), Some(PickRow::Head { count: 1, shut: true, .. })), "the matching build output waits under its folded heading");
        assert_eq!(pick_rows(&v, "sub-assembly", &none).len(), 2, "a kind's word finds its files");
        let many: Vec<Value> = (0..PICK_GROUP_MAX + 5).map(|i| serde_json::json!({"label":format!("p{i}"),"value":format!("mech/p{i}.sc"),"group":"Parts"})).collect();
        let rows = pick_rows(&serde_json::json!({"mech":{"parts":many}}), "", &none);
        assert_eq!(rows.last(), Some(&PickRow::More(5)));
    }
    #[test] fn long_paths_are_cut_in_the_middle_keeping_the_name() {
        assert_eq!(middle("mech/a.sc", 40), "mech/a.sc");
        let m = middle("build/amr_robot/fixed_k_side_anchor_trial/sub/very/deep/part_name.sc", 32);
        assert!(m.ends_with("/part_name.sc") && m.starts_with("build/") && m.contains('…') && m.chars().count() <= 32, "{m}");
    }
    #[test] fn mech_parts_parse_from_the_pages_choices() {
        let v = j(r#"{"mech":{"parts":[{"label":"bracket","value":"mech/bracket.step","on":true},{"label":"lid","value":"mech/lid.step","on":false}],"say":"","rel":"mech/bracket.step"}}"#);
        let p = mech_parts(&v); assert_eq!((p.len(), p[0].value.as_str(), p[0].on, p[1].on), (2, "mech/bracket.step", true, false)); assert!(mech_parts(&Value::Null).is_empty());
    }
    #[test] fn the_pressed_kind_shows_at_once_then_the_hubs_mark_does() {
        let v = j(r#"{"choices":[{"label":"Board","value":"board","on":false},{"label":"Files","value":"files","on":true}]}"#);
        assert_eq!(active_kind(&v, None), "files"); assert_eq!(active_kind(&v, Some("board")), "board"); assert_eq!(active_kind(&Value::Null, None), "");
    }
    #[test] fn a_mech_part_is_watched_once_when_its_key_moves() {
        let key = "2|/p|/p/mech/board.step";
        assert_eq!(watch_for("mech", key, "").unwrap(), serde_json::json!({"kind": "3d", "root": "/p", "path": "/p/mech/board.step", "tree": ""}));
        assert!(watch_for("mech", key, key).is_none(), "asked once");
        assert!(watch_for("mech", "", "").is_none() && watch_for("board", key, "").is_none() && watch_for("gerbers", "0|/p|/p/mfg/b/gerber", "").is_none(), "no key, or a page the presenter watches");
    }
    #[test] fn the_mech_page_follows_the_setting_until_the_window_chooses() {
        assert!(!mech_native_of(0, "") && !mech_native_of(0, "solidcraft") && mech_native_of(0, "backplane"), "the setting, SolidCraft by default");
        assert!(mech_native_of(1, "solidcraft") && !mech_native_of(2, "backplane"), "View in Backplane / Open in SolidCraft win over it");
    }
    #[test] fn a_drag_makes_the_pane_as_wide_as_the_room_right_of_the_pointer_within_its_range() {
        assert_eq!(width_for(1600.0, 900.0, 71.0, 264.0), 629); assert_eq!(width_for(1600.0, 1500.0, 71.0, 264.0), crate::local::VIEWER_PX.0);
        assert_eq!(width_for(1600.0, 0.0, 71.0, 264.0), 905, "the thread keeps 360 (0.14)"); assert_eq!(width_for(1600.0, 0.0, 71.0, 0.0), 1169);
        assert_eq!(width_for(2560.0, 0.0, RAIL_W, 264.0), 1864, "wide screens can drag past 1400 px");
        assert_eq!(width_for(3840.0, 0.0, RAIL_W, STRIP_W), 3200, "4K screens clamp at VIEWER_PX.1 (3200)");
    }

    #[test] fn solidcraft_mech_defaults_wider_and_pane_has_no_narrow_62pct_cap() {
        // 1920px window: most = 1920 - 264 - 72 - 360 = 1224, share = 867 -> undragged mech expands to 1040
        assert_eq!(pane_base_for("mech", 0, 867.0, 1224.0), MECH_DEFAULT_PX);
        // 1440px window: most = 1440 - 264 - 72 - 360 = 744, share = 616 -> undragged mech fills available room up to most
        assert_eq!(pane_base_for("mech", 0, 616.0, 744.0), 744.0);
        // 2560px window: share = 1202 > 1040 -> keeps the wider share
        assert_eq!(pane_base_for("mech", 0, 1202.0, 1864.0), 1202.0);
        // Narrow 700px window where most < share -> does not shrink below share or blow past share
        assert_eq!(pane_base_for("mech", 0, 344.0, 224.0), 344.0);
        // User-dragged width always wins (both narrower and much wider than 62%)
        assert_eq!(pane_base_for("mech", 500, 867.0, 1224.0), 500.0);
        assert_eq!(pane_base_for("mech", 1800, 1202.0, 1864.0), 1800.0);
        // Non-mech pages preserve existing behavior
        assert_eq!(pane_base_for("board", 0, 616.0, 744.0), 616.0);
        assert_eq!(pane_base_for("split", 0, 616.0, 744.0), 960.0);
        // pane_max_px caps to PANE_MOST (never 0.62) and respects PANE_LEAST
        assert_eq!(pane_max_px(1224.0, 320.0), Some(1224.0));
        assert_eq!(pane_max_px(200.0, 320.0), Some(320.0));
        assert_eq!(pane_max_px(0.0, 320.0), None);
    }
    #[test] fn the_panel_is_open_for_a_page_or_a_diff_only() {
        assert!(is_open(&j(r#"{"viewer":{"open":"board"}}"#))); assert!(is_open(&j(r#"{"diff":{"summary":"","files":[]}}"#)));
        assert!(!is_open(&j(r#"{"viewer":{"open":""},"diff":null}"#))); assert!(!is_open(&Value::Null));
    }

    #[test] fn a_viewer_show_opens_the_page_its_kind_or_file_names() {
        assert_eq!(shown("board", ""), Some(("board".into(), None)));
        assert_eq!(shown("gerbers", ""), Some(("gerbers".into(), None)));
        assert_eq!(shown("mech", "/p/mech/a.step"), Some(("mech".into(), Some("/p/mech/a.step".into()))));
        assert_eq!(shown("3d", "/p/mech/a.glb").map(|x| x.0), Some("mech".into()), "a model shown as 3D is Mech's part");
        for ext in [".sc", ".solidcraft", ".iges", ".stl", ".3mf", ".obj", ".stp"] {
            assert_eq!(shown("", &format!("/p/mech/part{ext}")).map(|x| x.0), Some("mech".into()), "{ext}");
        }
        assert_eq!(shown("", "/p/x.kicad_sch").map(|x| x.0), Some("schematic".into()));
        assert_eq!(shown("nonsense", "/p/readme.txt"), None);
    }

    #[test] fn kicad_mode_switcher_labels_show_both_modes_and_keep_log_kind() {
        assert_eq!(kicad_mode_labels(false, false), ("Viewer", "KiCad", "edit"));
        assert_eq!(kicad_mode_labels(false, true), ("Viewer", "Opening…", "opening"));
        assert_eq!(kicad_mode_labels(true, false), ("Viewer", "KiCad", "view"));
        assert_eq!(kicad_mode_labels(true, true), ("Viewer", "KiCad", "view"));
    }
    #[test] fn pick_card_shows_in_docked_tiles_and_3d_prefers_richer_card() {
        assert!(shows_pick_card(0), "standalone board/schematic shows inspector card");
        assert!(!shows_pick_card(1) && !shows_pick_card(2), "legacy split uses top bar chip");
        assert!(shows_pick_card(3) && shows_pick_card(7), "docked side-by-side tiles show inspector card");

        let viewer = j(r#"{"probe":"footprint R6;ref=R6"}"#);
        let bare = solid_probe_card(&viewer, std::iter::empty()).expect("3D click yields card");
        assert_eq!(probe_words(&bare), vec!["R6"]);

        let rich = super::super::plot::card("pad 1;ref=R6;value=220kR;net=VBAT;footprint=R_0402").unwrap();
        let got = solid_probe_card(&viewer, [rich]).expect("richer mounted card wins for matching ref");
        assert!(got.rows.iter().any(|(k, v)| k == "value" && v == "220kR"));
        assert!(solid_probe_card(&j("{}"), std::iter::empty()).is_none());
    }
}
