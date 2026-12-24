//! The floating terminal: the open thread's shell (the hub's `term.open`, in the thread's worktree or project folder) in a panel over the page.
//! Ctrl+J or a bare backtick shows it and gives it the keyboard; pressed again with the keyboard in it they put it away, and with the keyboard
//! elsewhere they bring the keyboard back to it. Shift+Esc in it puts it away and the message box has the keyboard again; outside it, Shift+Esc
//! gives the keyboard back to it. Ctrl+Shift+C copies what the mouse selected, Ctrl+Shift+V pastes; a double click selects a word, a triple
//! click a row (a drag after them goes by words or rows), Shift+click extends, a right click offers Copy and Paste, and on Linux a selection is
//! the PRIMARY selection and a middle click pastes it. Every other key is the shell's (keys.rs mutes
//! the client's shortcuts in the `Terminal` context, so Ctrl+C, Ctrl+K, Esc and a backtick reach the program).
//! The screen is drawn by the hub's own emulator (host/src/term/vt.rs, shared by path): the hub sends every byte the shell prints as a `term`
//! frame, and a snapshot (`term.snap`) when this client has no screen for it yet (a shell started before, or a reconnect).
//! Bounded: at most MAX_SCREENS screens are kept (the oldest other one goes), each the emulator's grid and 2048-row scrollback.
use crate::{hub::Command, i18n::{t, tf, trs}, screens::settings::Secret, theme, vt::{self, Vt}, Backplane};
use gpui::{actions, prelude::*, *};
use serde_json::json;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{cell::Cell, collections::HashMap, rc::Rc};

actions!(term, [Copy, Paste]);

pub const MAX_SCREENS: usize = 24;
/// A chat terminal's card shows this many rows until it is expanded.
pub const CARD_ROWS: usize = 8;
/// Default grid dimensions for an inline sign-in terminal embedded inside a Settings/Machines row.
pub const SIGNIN_COLS: u16 = 80;
pub const SIGNIN_ROWS: u16 = 16;
/// One term.input request carries at most this many bytes (the hub takes up to 256 KB); a long paste goes as several.
const MAX_INPUT: usize = 65536;
pub const FONT_PX: f32 = 13.;
pub const LINE_PX: f32 = 17.;
const PAD: f32 = 10.;
const HEAD: f32 = 28.;

/// A screen this client holds: the panel's shells and the chat terminals' cards share them (a popped-out card is the same screen).
/// `state` is the hub's word for it (running, done N, exited N, stopped; "" before the hub said), `focus` a card's keyboard.
struct Screen { vt: Vt, pid: i32, used: u64, state: String, focus: Option<FocusHandle>, open: bool, home: (u16, u16), title: String, scroll: usize }
/// A selection by the mouse: (absolute row, column) at each end; rows count from the top of the scrollback.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sel { pub a: (usize, usize), pub b: (usize, usize) }
impl Sel {
    /// The two ends in reading order.
    pub fn span(&self) -> ((usize, usize), (usize, usize)) { if self.a <= self.b { (self.a, self.b) } else { (self.b, self.a) } }
}
/// What a drag extends by: cells after a click, words after a double click, rows after a triple.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Unit { #[default] Cell, Word, Row }

const MACHINE_TAG: u64 = 1 << 55;
fn remote_key<'a>(link: &str, reply: &'a serde_json::Value) -> Option<&'a str> {
    let key = reply["key"].as_str()?;
    let (owner, session) = key.split_once('~')?;
    (reply["on"] == link && owner == link && !owner.is_empty()
        && session.strip_prefix("rterm:").is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))).then_some(key)
}

struct SigninConn {
    link: String,
    provider: String,
    ready: bool,
    status: String,
    tag: u64,
    in_flight: bool,
}

pub struct Term {
    remote: Option<String>,
    remote_status: String,
    remote_name: String,
    remote_ready: bool,
    remote_tag: u64,
    pending: HashMap<u64, String>,
    signin_conns: HashMap<String, SigninConn>,
    signin_pending: HashMap<u64, String>,
    pub open: bool,
    /// Where the editor interface has it docked (screens/shell.rs), in the window; None: it floats.
    pub place: Option<(f32, f32, f32, f32)>,
    /// The thread whose shell is on show ("" before the first).
    pub key: String,
    screens: HashMap<String, Screen>,
    /// The panel's keyboard (None only in tests).
    pub focus: Option<FocusHandle>,
    /// The grid's cols x rows as last told to the hub.
    pub size: (u16, u16),
    cell: (f32, f32),
    grid: Rc<Cell<Bounds<Pixels>>>,
    pub sel: Option<Sel>,
    dragging: bool,
    /// What the drag extends by, and what the double or triple click selected (the drag keeps it; the bare cell on a blank).
    unit: Unit, origin: Option<Sel>,
    /// Rows scrolled back into the scrollback (0: the live screen).
    pub scroll: usize,
    tick: u64,
    /// The harness's `keys` step, typed on the next frame.
    pub script: Option<String>,
    /// A card asked for the keyboard (a click by the harness; focused on the next frame).
    pub focus_card: Option<String>,
    /// A card popped out by the harness: the panel takes the keyboard on the next frame.
    pub focus_panel: bool,
    /// The card that has the keyboard this frame (worked out before the rows are drawn).
    pub card_focused: Option<String>,
    /// Run in terminal: the command to type into this shell once it is ready (its prompt drawn), and when it was asked for.
    pub prefill: Option<(String, String, std::time::Instant)>,
}

/// How long Run in terminal waits for a shell that never turns on bracketed paste (a plain `sh`) before it types the command anyway.
pub const PREFILL_WAIT: std::time::Duration = std::time::Duration::from_millis(900);
/// The bytes that type `cmd` at a shell's prompt without running it. A shell that takes bracketed paste (?2004: bash, zsh, fish) gets it as
/// one paste, its lines kept and none run. Else it must be one line: a `\` line continuation is joined, and lines become `cmd1 && cmd2`.
/// No Enter at the end either way: the person reads it and presses Enter.
pub fn prefill_bytes(cmd: &str, vt: &Vt) -> Vec<u8> {
    let cmd = cmd.trim_end_matches(['\n', '\r']);
    if vt.bpaste() { return vt.paste(cmd) }
    let joined = cmd.replace("\\\r\n", " ").replace("\\\n", " ");
    let one = joined.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect::<Vec<_>>().join(" && ");
    one.bytes().filter(|b| *b != 0x1b && *b != b'\r' && *b != b'\n').collect()
}
/// A shell is at its prompt: it turned on bracketed paste, or it printed something and PREFILL_WAIT has gone by. A full-screen program
/// (an editor, `less`) is never typed into.
pub fn prefill_ready(vt: &Vt, waited: std::time::Duration) -> Option<bool> {
    if vt.alt() { return None }
    let printed = vt.cursor().x > 0 || vt.cursor().y > 0 || vt.history() > 0;
    Some(vt.bpaste() || (printed && waited >= PREFILL_WAIT) || waited >= PREFILL_WAIT * 4)
}

/// Which chat's shell the terminal shows: on a bot's page its chat thread (`bot.chat`), on a room's page the room's (`room:<id>`), else the selected
/// thread, without a `<hub>|` prefix.
pub fn term_key_of(data: &serde_json::Value, selected: &str) -> String {
    let bot = &data["bot"];
    if bot["kind"] == "bot" { if let Some(c) = bot["chat"].as_str().filter(|c| !c.is_empty()) { return crate::screens::attach::raw_id(c).to_string() } }
    // a room has no thread: its own shell (the hub works it in the swarm's project folder, or home)
    if bot["kind"] == "room" { if let Some(r) = bot["id"].as_str().filter(|r| !r.is_empty() && !r.contains('~')) { return format!("room:{r}") } }
    crate::screens::attach::raw_id(selected).to_string()
}

/// What Ctrl+J (or a backtick) does now.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Toggle { Show, Focus, Hide }
pub fn toggle(open: bool, focused: bool) -> Toggle { match (open, focused) { (false, _) => Toggle::Show, (true, false) => Toggle::Focus, (true, true) => Toggle::Hide } }
/// What Shift+Esc does now: None when the terminal is shut.
pub fn dismiss(open: bool, focused: bool) -> Option<Toggle> { match (open, focused) { (false, _) => None, (true, true) => Some(Toggle::Hide), (true, false) => Some(Toggle::Focus) } }

/// A key name of GPUI as the X11 keysym the emulator takes (None: a key that types text).
pub fn keysym(key: &str) -> Option<u32> {
    Some(match key {
        "backspace" => 0xff08, "tab" => 0xff09, "enter" => 0xff0d, "escape" => 0xff1b, "home" => 0xff50, "left" => 0xff51, "up" => 0xff52, "right" => 0xff53,
        "down" => 0xff54, "pageup" => 0xff55, "pagedown" => 0xff56, "end" => 0xff57, "insert" => 0xff63, "delete" => 0xffff,
        f if f.len() > 1 && f.starts_with('f') => { let n: u32 = f[1..].parse().ok()?; if !(1..=12).contains(&n) { return None } 0xffbd + n }
        _ => return None,
    })
}
fn one(s: &str) -> Option<char> { let mut it = s.chars(); let c = it.next()?; it.next().is_none().then_some(c) }
/// The bytes a key press sends to the shell ("" for none: a Cmd chord, a key with no text).
pub fn bytes_for(k: &Keystroke, vt: &Vt) -> Vec<u8> {
    let m = &k.modifiers;
    if m.platform { return vec![] }
    let typed = k.key_char.as_deref().and_then(one);
    // a Mac's Option types a character of its own (Option+e is é): that is the text, with no Meta prefix
    let alt = m.alt && !(cfg!(target_os = "macos") && typed.is_some_and(|c| Some(c) != one(&k.key)));
    let mods = (m.shift as u32) | ((m.control as u32) << 2) | ((alt as u32) << 3);
    if let Some(ks) = keysym(&k.key) { return vt.key(ks, 0, mods) }
    let ch = if k.key == "space" { Some(' ') } else if m.control || alt { one(&k.key).map(|c| if m.shift && !m.control { typed.unwrap_or(c) } else { c }) } else { typed.or_else(|| one(&k.key)) };
    match ch { Some(c) => vt.key(0, c as u32, mods), None => vec![] }
}
/// The grid that fits `w` x `h` px of cells `cw` x `lh` px.
pub fn grid_size(w: f32, h: f32, cw: f32, lh: f32) -> (u16, u16) {
    let f = |a: f32, b: f32, max: usize| ((a / b.max(1.)).floor().max(1.) as usize).min(max) as u16;
    (f(w, cw, vt::MAX_COLS), f(h, lh, vt::MAX_ROWS))
}
/// The panel's place and size in a window of `vw` x `vh`: (x, y, w, h).
pub fn panel(vw: f32, vh: f32) -> (f32, f32, f32, f32) { panel_in(vw, vh, 0., 0.) }
/// The same between the sidebar (`left` wide) and the rail (`right`): centred on the thread's column, never over the sidebar (it hung 63 px over it).
pub fn panel_in(vw: f32, vh: f32, left: f32, right: f32) -> (f32, f32, f32, f32) {
    let area = (vw - left - right).max(320.);
    let w = (area - 160.).min(1000.).max(320.).min(area); let h = (vh * 0.48).min(460.).max(180.);
    ((left + (area - w) / 2.).max(0.), (vh - h - 150.).max(40.), w, h)
}
fn remote_state(state: &str) -> String {
    match state {
        "running" => trs("Connected"),
        "" => trs("Disconnected"),
        _ => format!("{} · {}", trs("Disconnected"), state_word(state)),
    }
}
fn panel_bounds(remote: bool, v: Size<Pixels>, left: f32, place: Option<(f32, f32, f32, f32)>) -> (f32,f32,f32,f32) {
    if let (false, Some(p)) = (remote, place) { return p }
    if remote { (0., 0., f32::from(v.width), f32::from(v.height)) }
    else { panel_in(f32::from(v.width), f32::from(v.height), left, super::viewer::RAIL_W) }
}
/// The text of one absolute row (the scrollback's first row is 0).
fn row_text(vt: &Vt, abs: usize) -> String {
    let (hist, rows) = (vt.history(), vt.rows());
    if abs >= hist + rows { return String::new() }
    let start = abs.min(hist);
    vt.lines(hist - start).get(abs - start).map(|l| l.runs.iter().map(|r| r.text.as_str()).collect()).unwrap_or_default()
}
/// What a selection covers, rows joined by newlines (trailing blanks are not part of a row).
pub fn selected_text(vt: &Vt, s: &Sel) -> String {
    let ((r0, c0), (r1, c1)) = s.span();
    let mut out = vec![];
    for r in r0..=r1 {
        let t: Vec<char> = row_text(vt, r).chars().collect();
        let (from, to) = (if r == r0 { c0 } else { 0 }, if r == r1 { c1 + 1 } else { usize::MAX });
        out.push(t.iter().skip(from).take(to.saturating_sub(from)).collect::<String>().trim_end().to_string());
    }
    out.join("\n")
}
/// A double click's word: the run of non-blank characters on the row around `cell`; None on a blank (or past the row's text).
pub fn word_at(vt: &Vt, (r, c): (usize, usize)) -> Option<Sel> {
    let t: Vec<char> = row_text(vt, r).chars().collect();
    if t.get(c).map_or(true, |ch| ch.is_whitespace()) { return None }
    let a = t[..c].iter().rposition(|ch| ch.is_whitespace()).map_or(0, |i| i + 1);
    let b = t[c..].iter().position(|ch| ch.is_whitespace()).map_or(t.len(), |i| c + i);
    Some(Sel { a: (r, a), b: (r, b - 1) })
}
/// A triple click's row: column 0 to its last non-blank one; None for an empty row.
pub fn row_sel(vt: &Vt, row: usize) -> Option<Sel> {
    let n = row_text(vt, row).trim_end().chars().count();
    (n > 0).then(|| Sel { a: (row, 0), b: (row, n - 1) })
}
/// A drag after a double or triple click: the union of what the click selected (`origin`) and the word or row under the pointer (`unit`; the
/// bare cell on a blank), the far end of the origin its anchor.
pub fn extend(origin: Sel, unit: Option<Sel>, cell: (usize, usize)) -> Sel {
    let ((o0, o1), (u0, u1)) = (origin.span(), unit.map_or((cell, cell), |u| u.span()));
    if u0 < o0 { Sel { a: o1, b: u0 } } else if u1 > o1 { Sel { a: o0, b: u1 } } else { Sel { a: o0, b: o1 } }
}

pub struct CardView<'a> { pub vt: &'a Vt, pub state: &'a str, pub focus: Option<&'a FocusHandle>, pub open: bool, pub home: (u16, u16), pub scroll: usize }

/// All text currently in a terminal screen (scrollback + active rows), trailing blank lines stripped.
pub fn card_text(vt: &Vt) -> String {
    let total = vt.history() + vt.rows();
    let mut lines: Vec<String> = (0..total).map(|r| row_text(vt, r).trim_end().to_string()).collect();
    while lines.last().is_some_and(|l| l.is_empty()) { lines.pop(); }
    lines.join("\n")
}
/// The rows of a screen a card shows: (first row, how many). Collapsed, the CARD_ROWS that end at the cursor or the last written row,
/// whichever is lower (a full-screen program shows its top); expanded, all of them.
pub fn card_window(vt: &Vt, open: bool) -> (usize, usize) {
    let rows = vt.rows();
    if open || rows <= CARD_ROWS { return (0, rows) }
    if vt.alt() { return (0, CARD_ROWS) }
    let lines = vt.lines(0);
    let last = lines.iter().rposition(|l| !l.runs.is_empty()).map_or(0, |i| i + 1);
    let end = last.max(vt.cursor().y + 1).min(rows);
    (end.saturating_sub(CARD_ROWS), CARD_ROWS)
}
/// What a card's header says of its state.
pub fn state_word(state: &str) -> String {
    match state {
        "" | "running" => t("gpui.c.term.running"), "stopped" => t("gpui.c.term.stopped"), "failed to start" => t("gpui.c.term.failed"),
        s => match (s.strip_prefix("done "), s.strip_prefix("exited ")) { (Some(c), _) => tf("gpui.c.term.done", &[("code", c.into())]), (_, Some(c)) => tf("gpui.c.term.exited", &[("code", c.into())]), _ => trs(s) },
    }
}
/// A terminal whose program still runs (a done command's shell still takes keys).
pub fn live(state: &str) -> bool { state.is_empty() || state == "running" || state.starts_with("done ") }
/// A row's runs as drawn: in streamer mode the row is masked as one text (an identifier split over two colours is still found), one `•` per
/// hidden cell, and cut back into the runs by their cell counts, so nothing moves on the grid.
pub fn shown_runs(runs: &[vt::VRun]) -> std::borrow::Cow<'_, [vt::VRun]> {
    if !crate::streamer::is_on() { return std::borrow::Cow::Borrowed(runs) }
    let whole: String = runs.iter().map(|r| r.text.as_str()).collect();
    let Some(masked) = crate::streamer::same_width(&whole, true) else { return std::borrow::Cow::Borrowed(runs) };
    std::borrow::Cow::Owned(masked_runs(runs, &masked))
}

fn masked_runs(runs: &[vt::VRun], masked: &str) -> Vec<vt::VRun> {
    let mut chars = masked.chars();
    runs.iter().map(|r| vt::VRun { text: r.text.chars().zip(chars.by_ref()).flat_map(|(raw, shown)| {
        let cells = if shown == '•' && shown != raw { vt::width(raw as u32) as usize } else { 1 };
        std::iter::repeat(shown).take(cells)
    }).collect(), ..r.clone() }).collect()
}

impl Term {
    pub fn new(focus: FocusHandle) -> Term { Term { focus: Some(focus), ..Term::new_detached() } }
    pub fn new_detached() -> Term {
        Term { remote: None, remote_name: String::new(), remote_ready: false, remote_status: String::new(), remote_tag: MACHINE_TAG, pending: HashMap::new(), signin_conns: HashMap::new(), signin_pending: HashMap::new(), open: false, place: None, key: String::new(), screens: HashMap::new(), focus: None, size: (100, 24), cell: (8., LINE_PX), grid: Rc::new(Cell::new(Bounds::default())), sel: None, dragging: false, unit: Unit::Cell, origin: None, scroll: 0, tick: 0, script: None, focus_card: None, card_focused: None, focus_panel: false, prefill: None }
    }
    pub fn is_remote(&self) -> bool { self.remote.is_some() }
    pub fn focused(&self, window: &Window) -> bool { self.focus.as_ref().is_some_and(|f| f.is_focused(window)) }
    pub fn take_keys(&self, window: &mut Window) { if let Some(f) = &self.focus { f.focus(window) } }
    pub fn vt(&self) -> Option<&Vt> { self.screens.get(&self.key).map(|s| &s.vt) }
    #[cfg(test)]
    pub fn has(&self, key: &str) -> bool { self.screens.contains_key(key) }
    /// A screen for `key`, made blank at this size when there is none (and the oldest other one dropped past MAX_SCREENS). True when new.
    pub fn ensure(&mut self, key: &str) -> bool {
        self.tick += 1; let tick = self.tick;
        if let Some(s) = self.screens.get_mut(key) { s.used = tick; return false }
        while self.screens.len() >= MAX_SCREENS {
            let Some(old) = self.screens.iter().filter(|(k, _)| *k != &self.key && !self.signin_conns.contains_key(*k)).min_by_key(|(_, s)| s.used).map(|(k, _)| k.clone()) else { break };
            self.screens.remove(&old);
        }
        self.screens.insert(key.into(), Screen { vt: Vt::new(self.size.0 as usize, self.size.1 as usize), pid: 0, used: tick, state: String::new(), focus: None, open: false, home: (0, 0), title: String::new(), scroll: 0 });
        true
    }
    /// A card's screen: made at the entry's size when this client holds none (True: ask the hub for a snapshot). Its keyboard is made once.
    pub fn ensure_card(&mut self, key: &str, title: &str, cols: u16, rows: u16, focus: impl FnOnce() -> FocusHandle) -> bool {
        let fresh = self.ensure(key);
        let s = self.screens.get_mut(key).unwrap();
        if fresh { s.vt = Vt::new(cols as usize, rows as usize) }
        s.home = (cols, rows); if s.title != title { s.title = title.to_string() }
        if s.focus.is_none() { s.focus = Some(focus()) }
        fresh
    }
    pub fn card(&self, key: &str) -> Option<CardView<'_>> { self.screens.get(key).map(|s| CardView { vt: &s.vt, state: &s.state, focus: s.focus.as_ref(), open: s.open, home: s.home, scroll: s.scroll.min(s.vt.history()) }) }
    pub fn card_toggle(&mut self, key: &str) { if let Some(s) = self.screens.get_mut(key) { s.open = !s.open; if !s.open { s.scroll = 0; } } }
    pub fn card_scroll(&mut self, key: &str, delta: i64) -> bool {
        let Some(s) = self.screens.get_mut(key) else { return false };
        let next = (s.scroll as i64 + delta).clamp(0, s.vt.history() as i64) as usize;
        if next == s.scroll { return false }
        s.scroll = next;
        true
    }
    pub fn card_focus(&self, key: &str) -> Option<FocusHandle> { self.screens.get(key).and_then(|s| s.focus.clone()) }
    fn card_keys(&self) -> impl Iterator<Item = (&String, &FocusHandle)> { self.screens.iter().filter_map(|(k, s)| s.focus.as_ref().map(|f| (k, f))) }
    pub fn has_card(&self, key: &str) -> bool { self.screens.get(key).map_or(false, |s| s.focus.is_some()) }
    pub fn state_of(&self, key: &str) -> &str { self.screens.get(key).map_or("", |s| s.state.as_str()) }
    /// A `term` frame of the hub. Frames of terminals this client holds no screen for are not its (a chat terminal, another thread's shell
    /// it never opened). A new process (another pid) starts on a blank screen; a snapshot (`reset`) replaces the screen.
    /// Answers the emulator's replies (a cursor report...) for the shell on show, and whether the screen's size differs from the panel's.
    pub fn frame(&mut self, key: &str, pid: Option<i32>, bytes: &[u8], reset: Option<(usize, usize)>, state: Option<&str>) -> (Vec<u8>, bool) {
        let (cols, rows) = (self.size.0 as usize, self.size.1 as usize);
        let Some(s) = self.screens.get_mut(key) else { return (vec![], false) };
        if let Some(st) = state { s.state = st.to_string(); if bytes.is_empty() && reset.is_none() { return (vec![], false) } }
        if let Some((c, r)) = reset { s.vt = Vt::new(c, r); }
        else if let Some(p) = pid.filter(|p| *p > 0) { if s.pid > 0 && s.pid != p { s.vt = Vt::new(cols, rows); } }
        if let Some(p) = pid.filter(|p| *p > 0) { s.pid = p; }
        s.vt.feed(bytes);
        let replies = s.vt.replies().to_vec(); s.vt.drain();
        let off = (s.vt.cols(), s.vt.rows()) != (cols, rows);
        if key == self.key {
            if self.scroll > 0 { self.scroll = self.scroll.min(s.vt.history()); }
            (if self.open { replies } else { vec![] }, off)
        } else if self.signin_conns.contains_key(key) {
            (replies, false)
        } else { (vec![], false) }
    }
    /// The panel's grid changed to `cols` x `rows`: the screen on show is cut to it (a card keeps its own size). True when that is news for the hub.
    pub fn resize(&mut self, cols: u16, rows: u16) -> bool {
        let fresh = self.size != (cols, rows);
        self.size = (cols, rows);
        if let Some(s) = self.screens.get_mut(&self.key) { if (s.vt.cols(), s.vt.rows()) != (cols as usize, rows as usize) { s.vt.resize(cols as usize, rows as usize) } }
        fresh
    }
    /// The word or row (by `unit`) under `cell`: None for a click's cells, and on a blank.
    fn unit_at(&self, cell: (usize, usize)) -> Option<Sel> { let vt = self.vt()?; match self.unit { Unit::Cell => None, Unit::Word => word_at(vt, cell), Unit::Row => row_sel(vt, cell.0) } }
    /// A left press on the grid: a click starts a selection at the cell (Shift+click moves the end of the one there is), a double click selects
    /// the word, a triple the row.
    pub fn press(&mut self, cell: (usize, usize), clicks: usize, shift: bool) {
        self.unit = match clicks { 2 => Unit::Word, n if n >= 3 => Unit::Row, _ => Unit::Cell };
        self.dragging = true;
        match (self.unit, self.sel.as_mut()) {
            (Unit::Cell, Some(s)) if shift => { s.b = cell; self.origin = None; }
            (Unit::Cell, _) => { self.sel = Some(Sel { a: cell, b: cell }); self.origin = None; }
            _ => { self.sel = self.unit_at(cell); self.origin = Some(self.sel.unwrap_or(Sel { a: cell, b: cell })); }
        }
    }
    /// The pointer moved to `cell` while pressed: true when the selection changed.
    pub fn drag(&mut self, cell: (usize, usize)) -> bool {
        if !self.dragging { return false }
        let to = match self.origin { Some(o) => Some(extend(o, self.unit_at(cell), cell)), None => self.sel.map(|s| Sel { b: cell, ..s }) };
        let changed = to != self.sel; self.sel = to; changed
    }
    /// The press ended: a click that did not move clears the selection (a double or triple click keeps its one-cell word). The text selected, if any.
    pub fn release(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.dragging) { return None }
        if self.unit == Unit::Cell && self.sel.is_some_and(|s| s.a == s.b) { self.sel = None; }
        let (vt, s) = (self.vt()?, self.sel?);
        Some(selected_text(vt, &s)).filter(|t| !t.is_empty())
    }
    /// The cell under a window position: (absolute row, column).
    fn cell_at(&self, p: Point<Pixels>) -> Option<(usize, usize)> {
        let vt = self.vt()?; let b = self.grid.get();
        let (x, y) = (f32::from(p.x - b.origin.x).max(0.), f32::from(p.y - b.origin.y).max(0.));
        let col = ((x / self.cell.0) as usize).min(vt.cols().saturating_sub(1));
        let row = ((y / self.cell.1) as usize).min(vt.rows().saturating_sub(1));
        Some((vt.history() - self.scroll.min(vt.history()) + row, col))
    }
}

impl Backplane {
    fn term_rpc(&self, m: &str, p: serde_json::Value) { let _ = self.tx.try_send(Command::Rpc(m.into(), Secret(p), "term")); }
    pub(crate) fn machine_terminal(&mut self, packed: &str, cx: &mut Context<Self>) {
        let link = packed.split('\u{1f}').next().unwrap_or("");
        if link.is_empty() || link.contains('~') { self.error = t("delivery.action.choose.machine"); cx.notify(); return }
        self.term_hide(cx);
        self.kicad_lend(cx);
        self.solidcraft_lend(cx);
        let t = &mut self.screens.term;
        t.open = true;
        t.key.clear();
        t.sel = None;
        t.scroll = 0;
        t.prefill = None;
        t.focus_panel = true;
        t.remote_tag += 1;
        let rows = || ["settings","tour"].into_iter().flat_map(|page| self.data[page]["rows"].as_array().into_iter().flatten());
        t.remote_name = rows().flat_map(|row| row["buttons"].as_array().into_iter().flatten())
            .find(|b| b["action"] == "machine-terminal-open" && b["value"] == link && b["machineName"].is_string())
            .and_then(|b| b["machineName"].as_str())
            .or_else(|| rows().find(|r| r["machine"] == link).and_then(|r| r["label"].as_str())).unwrap_or(link).to_owned();
        t.remote = Some(link.to_owned());
        t.remote_ready = false;
        t.remote_status = trs("Connecting…");
        self.remote_request(cx);
    }
    fn remote_request(&mut self, cx: &mut Context<Self>) {
        let t = &mut self.screens.term;
        let Some(link) = t.remote.clone() else { return };
        if t.pending.contains_key(&t.remote_tag) { return }
        t.remote_ready = false;
        t.remote_status = trs("Connecting…");
        t.remote_tag += 1;
        if t.screens.get(&t.key).is_some_and(|s| s.state == "stopped" || s.state.starts_with("exited ")) {
            t.screens.remove(&t.key);
            t.key.clear();
            t.sel = None;
            t.scroll = 0;
        }
        let (method, params) = if t.key.is_empty() {
            ("machine.term.new", json!({"on":link,"cols":t.size.0,"rows":t.size.1}))
        } else {
            ("machine.term.read", json!({"thread":t.key}))
        };
        if self.tx.try_send(Command::Ask(method.into(), params, t.remote_tag)).is_ok() {
            t.pending.insert(t.remote_tag, link);
        } else { t.remote_status = trs("Disconnected"); }
        cx.notify();
    }
    pub(crate) fn remote_answer(&mut self, tag: u64, reply: &serde_json::Value, cx: &mut Context<Self>) -> bool {
        if let Some(key) = self.screens.term.signin_pending.remove(&tag) {
            let Some(conn) = self.screens.term.signin_conns.get_mut(&key) else {
                if reply["ok"] == true {
                    if let Some(k) = reply["result"]["key"].as_str() {
                        self.term_rpc("machine.term.stop", json!({"thread": k}));
                    }
                }
                return true;
            };
            if conn.tag != tag { return true }
            conn.in_flight = false;
            let result = &reply["result"];
            let link = conn.link.clone();
            if reply["ok"] == true && result["key"].as_str() == Some(key.as_str()) && result["on"].as_str() == Some(link.as_str()) {
                let st = result["state"].as_str().unwrap_or("");
                conn.ready = st == "running";
                conn.status = remote_state(st);
                let cols = result["cols"].as_u64().unwrap_or(SIGNIN_COLS as u64).clamp(20, vt::MAX_COLS as u64) as usize;
                let rows = result["rows"].as_u64().unwrap_or(SIGNIN_ROWS as u64).clamp(3, vt::MAX_ROWS as u64) as usize;
                let bytes = result["b"].as_str().filter(|s| s.len() <= 4 * 1024 * 1024).and_then(|s| STANDARD.decode(s).ok()).unwrap_or_default();
                self.screens.term.ensure(&key);
                self.screens.term.frame(&key, None, &bytes, Some((cols, rows)), Some(st));
            } else {
                conn.ready = false;
                let reason = if reply["ok"] == false { crate::hub::rpc_error(reply) } else { crate::i18n::t("remote.reply.failed") };
                conn.status = tf("machines.setup.ui.disconnected", &[("reason", reason.into())]);
            }
            cx.notify();
            return true;
        }
        let t = &mut self.screens.term;
        let Some(link) = t.pending.remove(&tag) else { return false };
        let result = &reply["result"];
        let key = if reply["ok"] == true { remote_key(&link,result) } else { None };
        if t.remote_tag != tag || t.remote.as_ref() != Some(&link) {
            if let Some(key) = key.filter(|key| *key != t.key) { self.term_rpc("machine.term.stop", json!({"thread":key})); }
            return true
        }
        if let Some(key) = key.filter(|key| t.key.is_empty() || *key == t.key) {
            t.focus_panel = true;
            t.key = key.to_owned();
            t.ensure(key);
            t.remote_ready = result["state"] == "running";
            t.remote_status = remote_state(result["state"].as_str().unwrap_or(""));
            let bytes = result["b"].as_str().filter(|s| s.len() <= 4*1024*1024).and_then(|s| STANDARD.decode(s).ok()).unwrap_or_default();
            let size = (t.size.0 as usize, t.size.1 as usize);
            t.frame(key,None,&bytes,Some(size),result["state"].as_str());
            if t.remote_ready { self.term_rpc("machine.term.resize", json!({"thread":key,"cols":size.0,"rows":size.1})); }
        } else {
            let reason = if reply["ok"] == false { crate::hub::rpc_error(reply) } else { crate::i18n::t("remote.reply.failed") };
            t.remote_status = tf("machines.setup.ui.disconnected", &[("reason",reason.into())]);
        }
        cx.notify();
        true
    }
    fn term_send(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() || self.screens.term.key.is_empty() { return }
        let key = self.screens.term.key.clone();
        if self.screens.term.remote.is_some() {
            if self.screens.term.remote_ready {
                for chunk in bytes.chunks(MAX_INPUT) { self.term_rpc("machine.term.write", json!({"thread":key,"b":STANDARD.encode(chunk)})); }
            }
            return
        }
        for chunk in bytes.chunks(MAX_INPUT) { self.term_rpc("term.input", json!({"thread": key, "b": chunk})); }
    }
    /// Show the open thread's shell and give it the keyboard (the hub starts it, or only resizes one that runs).
    /// The chat on screen whose shell the terminal is: the thread selected, or on a bot's page (the uberbot's included) the bot's chat thread,
    /// which the hub may not have selected under the page (term_key_of).
    pub(crate) fn term_chat(&self) -> String { term_key_of(&self.data, &self.selected) }
    fn term_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screens.term.remote.is_some() { self.term_hide(cx); }
        let key = self.term_chat();
        if key.is_empty() { self.error = trs("Open a thread first: the terminal works in its folder."); cx.notify(); return }
        self.kicad_lend(cx);
        self.solidcraft_lend(cx);
        let t = &mut self.screens.term; t.open = true; t.key = key.clone(); t.sel = None; t.scroll = 0;
        let fresh = t.ensure(&key); let (c, r) = t.size;
        self.term_rpc("term.open", json!({"thread": key, "cols": c, "rows": r}));
        if fresh { self.term_rpc("term.snap", json!({"key": key})); }
        self.screens.term.take_keys(window); self.ui_epoch += 1; cx.notify();
    }
    /// Put the terminal away; the shell runs on, and the message box has the keyboard.
    pub(crate) fn term_hide(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.screens.term.open { return false }
        if self.screens.term.remote.take().is_some() {
            let key = std::mem::take(&mut self.screens.term.key);
            self.screens.term.screens.remove(&key);
            if !key.is_empty() { self.term_rpc("machine.term.stop",json!({"thread":key})); }
        }
        let t = &mut self.screens.term; t.open = false; t.dragging = false;
        // a chat terminal popped out goes back to its card's size
        if let Some(home) = t.card(&t.key).map(|c| c.home).filter(|h| h.0 > 0) { let key = t.key.clone(); self.term_rpc("term.resize", json!({"thread": key, "cols": home.0, "rows": home.1})); }
        self.want_focus = true; self.ui_epoch += 1; self.kicad_return(cx); cx.notify(); true
    }
    /// Its panel came on show or went behind another (screens/shell.rs): the shell with it, the keyboard where it is.
    pub(crate) fn term_quiet(&mut self, on: bool, cx: &mut Context<Self>) {
        if !on { self.screens.term.open = false; self.screens.term.dragging = false; return }
        let key = self.term_chat(); if key.is_empty() { return }
        let t = &mut self.screens.term; t.open = true; t.key = key.clone(); t.sel = None; t.scroll = 0;
        let fresh = t.ensure(&key); let (c, r) = t.size;
        self.term_rpc("term.open", json!({"thread": key, "cols": c, "rows": r}));
        if fresh { self.term_rpc("term.snap", json!({"key": key})); }
        cx.notify();
    }
    fn term_act(&mut self, what: Toggle, window: &mut Window, cx: &mut Context<Self>) {
        match what { Toggle::Show => self.term_show(window, cx), Toggle::Focus => { self.screens.term.take_keys(window); cx.notify(); } Toggle::Hide => { self.term_hide(cx); } }
    }
    /// Ctrl+J, a backtick, the rail's Terminal button.
    pub(crate) fn term_toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screens.shell.on && self.screens.term.remote.is_none() {
            let focused = self.screens.term.open && self.screens.term.focused(window);
            if crate::screens::shell::terminal(self, focused, cx) { self.term_show(window, cx); } else { self.kicad_return(cx); }
            return
        }
        let t = &self.screens.term; let what = toggle(t.open, t.focused(window)); self.term_act(what, window, cx);
    }
    /// Shift+Esc.
    pub(crate) fn term_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // in a card, Shift+Esc gives the keyboard back to the message box
        if self.screens.term.card_focused.is_some() { self.want_focus = true; cx.notify(); return }
        let t = &self.screens.term; if let Some(what) = dismiss(t.open, t.focused(window)) { self.term_act(what, window, cx); }
    }
    /// A `term` frame from the hub.
    /// Run in terminal (a command's button in the chat): the floating terminal of this chat opens (its project folder for a thread, the home
    /// folder for a bot's chat: the hub's `term.open`) with the command typed at the prompt, not run; the keyboard is in it for Enter.
    pub(crate) fn run_in_terminal(&mut self, cmd: &str, window: &mut Window, cx: &mut Context<Self>) {
        let cmd = crate::screens::copyable::exact(cmd);
        if cmd.trim().is_empty() { return }
        let key = self.term_chat();
        if key.is_empty() { self.error = trs("Open a thread first: the terminal works in its folder."); cx.notify(); return }
        if !(self.screens.term.open && self.screens.term.key == key) { self.term_show(window, cx); } else { self.screens.term.take_keys(window); }
        if !self.screens.term.open { return }
        self.screens.term.prefill = Some((key, cmd, std::time::Instant::now()));
        self.term_prefill(cx);
        // a shell with no bracketed paste says nothing more: look again once it had time to draw its prompt
        cx.spawn(async move |this, cx| {
            for _ in 0..4 { cx.background_executor().timer(PREFILL_WAIT).await; let _ = this.update(cx, |this, cx| this.term_prefill(cx)); }
        }).detach();
    }
    /// Type the waiting command into its shell when the shell is ready (prefill_ready).
    fn term_prefill(&mut self, cx: &mut Context<Self>) {
        let Some((key, cmd, at)) = self.screens.term.prefill.clone() else { return };
        let Some(vt) = self.screens.term.screens.get(&key).map(|s| &s.vt) else { return };
        match prefill_ready(vt, at.elapsed()) {
            None => { self.screens.term.prefill = None; self.error = trs("The terminal is running a full-screen program: quit it, then try again."); cx.notify(); }
            Some(false) => {}
            Some(true) => {
                let bytes = prefill_bytes(&cmd, vt);
                self.screens.term.prefill = None;
                for chunk in bytes.chunks(MAX_INPUT) { self.term_rpc("term.input", json!({"thread": key, "b": chunk})); }
                cx.notify();
            }
        }
    }
    pub(crate) fn term_frame(&mut self, key: &str, pid: Option<i32>, bytes: &[u8], reset: Option<(usize, usize)>, state: Option<String>, cx: &mut Context<Self>) {
        if self.screens.term.remote.is_some() && key == self.screens.term.key {
            if let Some(st) = &state { self.screens.term.remote_ready = st == "running"; self.screens.term.remote_status = remote_state(st); }
        }
        if let Some(conn) = self.screens.term.signin_conns.get_mut(key) {
            if let Some(st) = &state { conn.ready = st == "running"; conn.status = remote_state(st); }
        }
        let rows_before = self.screens.term.card(key).map(|c| card_window(c.vt, c.open).1);
        let (replies, off) = self.screens.term.frame(key, pid, bytes, reset, state.as_deref());
        // the panel puts a screen of another size back to its own, only while it shows it (a phone may hold it at another size meanwhile)
        if off && key == self.screens.term.key && self.screens.term.open { let (c, r) = self.screens.term.size; self.screens.term.resize(c, r); self.term_rpc(if self.screens.term.remote.is_some() && self.screens.term.key == key { "machine.term.resize" } else { "term.resize" }, json!({"thread": key, "cols": c, "rows": r})); }
        if key == self.screens.term.key { self.term_send(replies); }
        else if self.screens.term.signin_conns.contains_key(key) && !replies.is_empty() { self.signin_send(key, replies); }
        if self.screens.term.prefill.as_ref().is_some_and(|p| p.0 == key) { self.term_prefill(cx); }
        if (key == self.screens.term.key && self.screens.term.open) || self.screens.term.has_card(key) || self.screens.term.signin_conns.contains_key(key) {
            // a card that grew or shrank is measured again
            if rows_before.is_some() && rows_before != self.screens.term.card(key).map(|c| card_window(c.vt, c.open).1) { self.card_remeasure(key); }
            cx.notify();
        }
    }
    /// The timeline row of a card is measured again (its height changed).
    fn card_remeasure(&mut self, key: &str) {
        let i = self.data["thread"]["entries"].as_array().and_then(|es| es.iter().position(|e| e["kind"] == "term" && e["key"] == key));
        if let Some(i) = i { crate::screens::glue::splice_keeping(&self.timeline, i..i + 1, 1); }
    }
    fn card_input(&mut self, key: &str, bytes: Vec<u8>) {
        if bytes.is_empty() { return }
        for chunk in bytes.chunks(MAX_INPUT) { self.term_rpc("term.input", json!({"thread": key, "b": chunk})); }
    }
    /// A key pressed in a card: the panel's rules (the app keeps only its own shortcuts, keys.rs's `Terminal` context).
    fn card_key(&mut self, key: &str, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(c) = self.screens.term.card(key) else { return };
        if !live(c.state) { return }
        let bytes = bytes_for(&e.keystroke, c.vt);
        if bytes.is_empty() { return }
        self.card_input(key, bytes); cx.stop_propagation(); cx.notify();
    }
    fn card_paste(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let Some(c) = self.screens.term.card(key) else { return };
        let bytes = c.vt.paste(&text); self.card_input(key, bytes); cx.notify();
    }
    /// Expand or collapse a card.
    pub(crate) fn card_expand(&mut self, key: &str, cx: &mut Context<Self>) { self.screens.term.card_toggle(key); self.card_remeasure(key); self.ui_epoch += 1; cx.notify(); }
    /// The card in the floating panel: the same session, at the panel's size, with the keyboard (put away, it goes back to the card's size).
    pub(crate) fn card_pop(&mut self, key: &str, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.screens.term.remote.is_some() { self.term_hide(cx); }
        let t = &mut self.screens.term; t.open = true; t.key = key.to_string(); t.sel = None; t.scroll = 0; t.ensure(key);
        let (c, r) = t.size; t.resize(c, r);
        self.term_rpc("term.resize", json!({"thread": key, "cols": c, "rows": r}));
        match window { Some(w) => self.screens.term.take_keys(w), None => self.screens.term.focus_panel = true }
        self.ui_epoch += 1; cx.notify();
    }
    /// Stop a card's program (the hub hangs it up), or run its command again once it ended.
    pub(crate) fn card_stop(&mut self, key: &str, cx: &mut Context<Self>) {
        let st = self.screens.term.state_of(key).to_string();
        if live(&st) { self.term_rpc("term.stop", json!({"key": key})); }
        else if let Some((th, id)) = key.strip_prefix("x:").and_then(|r| r.rsplit_once(':')) { self.term_rpc("term.restart", json!({"thread": th, "id": id})); }
        self.ui_epoch += 1; cx.notify();
    }
    /// The card asks for the keyboard (a click; the harness's click lands on the next frame).
    pub(crate) fn card_take_keys(&mut self, key: &str, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if let Some(w) = window.as_deref() { self.solidcraft_reclaim_to(w, cx); }
        match (window, self.screens.term.card_focus(key)) { (Some(w), Some(f)) => f.focus(w), _ => self.screens.term.focus_card = Some(key.to_string()) }
        self.ui_epoch += 1; cx.notify();
    }
    /// A new connection to the hub (the first, or after a drop): what was printed meanwhile is lost, so the shell on show is asked for again.
    pub(crate) fn remote_disconnected(&mut self) {
        let t = &mut self.screens.term;
        t.pending.clear();
        t.signin_pending.clear();
        if t.remote.is_some() { t.remote_ready = false; t.remote_status = trs("Disconnected"); }
        for conn in t.signin_conns.values_mut() { conn.ready = false; conn.in_flight = false; conn.status = trs("Disconnected"); }
    }
    pub(crate) fn term_rejoin(&mut self, cx: &mut Context<Self>) {
        if self.screens.term.remote.is_some() && !self.screens.term.key.is_empty() { self.remote_request(cx); }
        let signin_keys: Vec<String> = self.screens.term.signin_conns.keys().cloned().collect();
        for k in signin_keys { self.signin_request(&k, cx); }
        // the cards' screens are drawn again from snapshots: what they printed meanwhile reached no screen here
        let cards: Vec<String> = self.screens.term.card_keys().map(|(k, _)| k.clone()).filter(|k| *k != self.screens.term.key || !self.screens.term.open).collect();
        for k in cards { self.term_rpc("term.snap", json!({"key": k})); }
        let t = &self.screens.term;
        if t.remote.is_some() || !t.open || t.key.is_empty() { return }
        let (key, (c, r)) = (t.key.clone(), t.size);
        self.term_rpc("term.open", json!({"thread": key, "cols": c, "rows": r}));
        self.term_rpc("term.snap", json!({"key": key}));
    }
    /// The harness's keystrokes, each dispatched as a key press after this frame (outside the window's update, as a real one).
    pub(crate) fn term_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(keys) = self.screens.term.script.take() else { return };
        for k in keys.split_whitespace().filter_map(|k| Keystroke::parse(k).ok()) {
            window.defer(cx, move |window, cx| { window.dispatch_keystroke(k, cx); });
        }
    }
    /// Every frame: the panel follows the thread on screen, and its grid the window's size.
    pub(crate) fn term_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(k) = self.screens.term.focus_card.take() { if let Some(f) = self.screens.term.card_focus(&k) { self.solidcraft_reclaim_to(window, cx); f.focus(window) } }
        if std::mem::take(&mut self.screens.term.focus_panel) { self.solidcraft_reclaim_to(window, cx); self.screens.term.take_keys(window) }
        let focused = self.screens.term.card_keys().find(|(_, f)| f.is_focused(window)).map(|(k, _)| k.clone()); self.screens.term.card_focused = focused;
        self.signin_sync(cx);
        if !self.screens.term.open { return }
        let key = self.term_chat();
        // the panel follows the thread on screen: its own shell, or a card of it popped out
        let shown = self.screens.term.key.clone();
        let of_thread = shown == key || shown.strip_prefix("x:").and_then(|r| r.rsplit_once(':')).map_or(false, |(th, _)| th == key);
        if self.screens.term.remote.is_none() && !key.is_empty() && !of_thread {
            let focused = self.screens.term.focused(window);
            self.term_show(window, cx);
            if !focused { self.want_focus = true; }
        }
        let font = window.text_system().resolve_font(&crate::art::mono_font());
        let cw = window.text_system().advance(font, px(FONT_PX), 'm').map(|s| f32::from(s.width)).unwrap_or(FONT_PX * 0.6).max(1.);
        let v = window.viewport_size();
        let left = if self.screens.side_shown { self.local.sidebar_px as f32 } else { super::viewer::STRIP_W };
        let (_, _, w, h) = panel_bounds(self.screens.term.remote.is_some(), v, left, self.screens.term.place); // the box `view` draws
        let (c, r) = grid_size(w - 2. * PAD, h - HEAD * crate::scale::s() - 2. * PAD, cw, LINE_PX);
        self.screens.term.cell = (cw, LINE_PX);
        if self.screens.term.resize(c, r) {
            let panel = &self.screens.term;
            if !panel.key.is_empty() && (panel.remote.is_none() || panel.remote_ready) {
                let method = if panel.remote.is_some() { "machine.term.resize" } else { "term.resize" };
                self.term_rpc(method, json!({"thread":panel.key,"cols":c,"rows":r}));
            }
        }
    }
    fn term_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        // Esc shuts the panel's right-click menu (the keyboard stays here while it is open) rather than reaching the shell
        if self.screens.ctx.is_some() && e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() { self.ctx_close(cx); cx.stop_propagation(); return }
        if self.screens.term.remote.is_some() && !self.screens.term.remote_ready { cx.stop_propagation(); return }
        let Some(vt) = self.screens.term.vt() else { return };
        let bytes = bytes_for(&e.keystroke, vt);
        if bytes.is_empty() { return }
        let t = &mut self.screens.term; t.scroll = 0; t.sel = None;
        self.term_send(bytes); cx.stop_propagation(); cx.notify();
    }
    fn term_copy(&mut self, cx: &mut Context<Self>) {
        let t = &self.screens.term;
        let (Some(vt), Some(s)) = (t.vt(), t.sel) else { return };
        let text = selected_text(vt, &s);
        if !text.is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(text)); }
    }
    fn term_paste(&mut self, cx: &mut Context<Self>) { if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) { self.term_paste_text(&text, cx) } }
    /// A mouse selection ended: on Linux it is the PRIMARY selection (a middle click pastes it, here or in another program).
    fn term_released(&mut self, cx: &mut Context<Self>) {
        let text = self.screens.term.release();
        #[cfg(target_os = "linux")]
        if let Some(t) = text { cx.write_to_primary(ClipboardItem::new_string(t)); }
        #[cfg(not(target_os = "linux"))]
        let _ = text;
        cx.notify();
    }
    /// The panel's right-click menu: Copy (with a selection) and Paste, at the pointer. The keyboard stays put until an item is picked
    /// (in the terminal, Esc would be the shell's, not the menu's).
    fn term_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let has_sel = { let t = &self.screens.term; t.vt().zip(t.sel).is_some_and(|(vt, s)| !selected_text(vt, &s).is_empty()) };
        self.ctx_open(at, super::ctxmenu::term_items(has_sel), cx);
    }
    /// The menu's Copy or Paste; the keyboard goes back to the terminal.
    pub(crate) fn term_menu_do(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        match what { "copy" => self.term_copy(cx), "paste" => self.term_paste(cx), _ => {} }
        self.screens.term.take_keys(window); cx.notify();
    }
    /// Text pasted into the shell (as a paste, bracketed when the program asked for it).
    fn term_paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(vt) = self.screens.term.vt() else { return };
        let bytes = vt.paste(text); self.screens.term.scroll = 0; self.term_send(bytes); cx.notify();
    }
    fn term_wheel(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let t = &mut self.screens.term; let Some(hist) = t.vt().map(|v| v.history()) else { return };
        let lines = match e.delta { ScrollDelta::Pixels(p) => f32::from(p.y) / LINE_PX, ScrollDelta::Lines(l) => l.y * 3. };
        let n = lines.round() as i64;
        if n == 0 { return }
        t.scroll = (t.scroll as i64 + n).clamp(0, hist as i64) as usize; cx.notify();
    }
    /// Copy an inline terminal card's screen and scrollback text to the clipboard.
    fn card_copy(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(cv) = self.screens.term.card(key) else { return };
        let text = card_text(cv.vt);
        if !text.is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(text)); }
    }
    /// Scroll an expanded inline terminal card through its scrollback history.
    fn card_wheel(&mut self, key: &str, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let lines = match e.delta { ScrollDelta::Pixels(p) => f32::from(p.y) / LINE_PX, ScrollDelta::Lines(l) => l.y * 3. };
        let n = lines.round() as i64;
        if n == 0 { return }
        if self.screens.term.card_scroll(key, n) { cx.notify(); }
    }
}

impl Backplane {
    /// A chat terminal in the timeline (an entry of kind `term`): its live screen, a few rows tall until expanded; a click gives it the keyboard
    /// (the panel's key rules); Expand, Pop out (the floating panel, the same session) and Stop or Run again. Once the program ended it stays as
    /// its last screen. The screen comes from the hub's `term` frames under the entry's `key`, a snapshot first.
    pub(crate) fn term_card(&mut self, e: &serde_json::Value, light: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = |n: &str| theme::color(light, n);
        let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
        let (id, key, title) = (s("id"), s("key"), s("title"));
        let (cols, rows) = (e["cols"].as_u64().unwrap_or(80) as u16, e["rows"].as_u64().unwrap_or(24) as u16);
        if key.is_empty() { return div().into_any_element() }
        let fresh = self.screens.term.ensure_card(&key, &title, cols, rows, || cx.focus_handle());
        if fresh { self.term_rpc("term.snap", json!({"key": key})); }
        /* i18n-ok: the harness's control labels */ for (op, label) in [("focus", "Terminal"), ("expand", "Expand"), ("pop", "Pop out"), ("stop", "Stop")] {
            /* i18n-ok: a control label */ self.controls.push(crate::script::CtlEntry { id: format!("term-{op}:{id}"), label: format!("{label} · {title}"), ctl: crate::script::Ctl::Term(op.into(), key.clone()) });
            // (the harness names a card by its title too: its id is the hub's, known only once it opened)
            /* i18n-ok: a control label */ self.controls.push(crate::script::CtlEntry { id: format!("term-{op}:@{title}"), label: format!("{label} · {title}"), ctl: crate::script::Ctl::Term(op.into(), key.clone()) });
        }
        let focused = self.screens.term.card_focused.as_deref() == Some(key.as_str());
        let popped = self.screens.term.open && self.screens.term.key == key;
        let cw = self.screens.term.cell.0;
        let Some(cv) = self.screens.term.card(&key) else { return div().into_any_element() };
        let (top, n) = card_window(cv.vt, cv.open);
        let scroll = if cv.open { cv.scroll } else { 0 };
        let lines = cv.vt.lines(scroll); let cur = cv.vt.cursor(); let vcols = cv.vt.cols();
        let (state, open, focus) = (cv.state.to_string(), cv.open, cv.focus.cloned());
        let name = cv.vt.title().to_string();
        let running = live(&state);
        /* i18n-ok: names, no words */ let label = if crate::streamer::is_on() { crate::streamer::shown(&title) } else if name.is_empty() || name == title { title.clone() } else { format!("{title} · {name}") };
        /* i18n-ok: a translated count */ let label = if scroll > 0 { format!("{label} · {}", tf("gpui.c.term.back", &[("n", scroll.into())])) } else { label };
        let fg = |x: u32| rgb(x);
        let mut body = div().relative().font(crate::art::mono_font()).text_size(px(FONT_PX)).line_height(px(LINE_PX)).text_color(fg(vt::DEFAULT_FG)).whitespace_nowrap().overflow_hidden()
            .w(px(vcols as f32 * cw)).max_w_full().h(px(n as f32 * LINE_PX));
        for (i, line) in lines.iter().skip(top).take(n).enumerate() {
            let mut row = div().absolute().left_0().top(px(i as f32 * LINE_PX)).h(px(LINE_PX)).flex();
            for r in shown_runs(&line.runs).iter() { row = row.child(div().text_color(fg(r.fg)).when(r.bg != vt::DEFAULT_BG, |d| d.bg(fg(r.bg))).when(r.bold, |d| d.font_weight(FontWeight::BOLD)).when(r.underline, |d| d.underline()).child(r.text.clone())); }
            body = body.child(row);
        }
        if running && scroll == 0 && cur.visible && cur.y >= top && cur.y < top + n {
            let k = div().absolute().left(px(cur.x as f32 * cw)).top(px((cur.y - top) as f32 * LINE_PX)).w(px(cw)).h(px(LINE_PX));
            body = body.child(if focused { k.bg(rgba(0xd9dce4aa)) } else { k.border_1().border_color(rgb(0x5a6070)) });
        }
        let btn = |tag: &str, text: String| crate::ui::compact_action().id(SharedString::from(format!("{tag}-{id}"))).px_1().cursor_pointer().text_color(rgb(0x8a90a0)).hover(|s| s.text_color(rgb(vt::DEFAULT_FG))).child(text);
        let state_color = if running { c("ok") } else if state == "stopped" || state == "failed to start" || state.starts_with("exited ") && state != "exited 0" { c("bad") } else { rgb(0x8a90a0).into() };
        let (k0, k1, k2, k3, kw) = (key.clone(), key.clone(), key.clone(), key.clone(), key.clone());
        let head = crate::ui::action_row().min_h(crate::scale::tpx(26.)).px_2().gap_x_3().border_b_1().border_color(rgb(0x2a2f3a)).text_size(crate::scale::tpx(11.))
            .child(div().flex_shrink_0().child(crate::ui::ic(light, "terminal", 12., "dim")))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(vt::DEFAULT_FG)).child(label))
            .when(focused, |d| d.child(crate::ui::compact_action().text_color(rgb(0x8a90a0)).child(trs("Shift+Esc back to the message"))))
            .child(crate::ui::compact_action().text_color(state_color).child(if popped { tf("gpui.c.term.inpanel", &[("state", state_word(&state).into())]) } else { state_word(&state) }))
            .child(btn("tcopy", trs("Copy")).on_click(cx.listener(move |this, _, _, cx| { this.card_copy(&k0, cx); cx.stop_propagation(); })))
            .child(btn("tstop", if running { trs("Stop") } else { trs("Run again") }).on_click(cx.listener(move |this, _, _, cx| { this.card_stop(&k1, cx); cx.stop_propagation(); })))
            .when(rows as usize > CARD_ROWS || open, |d| d.child(btn("texp", if open { trs("Collapse") } else { trs("Expand") }).on_click(cx.listener(move |this, _, _, cx| { this.card_expand(&k2, cx); cx.stop_propagation(); }))))
            .child(btn("tpop", trs("Pop out")).on_click(cx.listener(move |this, _, window, cx| { this.card_pop(&k3, Some(window), cx); cx.stop_propagation(); })));
        let (kk, kp, kf) = (key.clone(), key.clone(), key.clone());
        let mut card = div().id(SharedString::from(format!("term-card-{id}"))).flex().flex_col().max_w_full().bg(rgb(vt::DEFAULT_BG)).border_1()
            .border_color(if focused { c("accent") } else { c("line") }).child(head).child(div().p(px(6.)).child(body))
            .when(open, |d| d.on_scroll_wheel(cx.listener(move |this, ev: &ScrollWheelEvent, _, cx| { this.card_wheel(&kw, ev, cx); })))
            .when(!running, |d| d.opacity(0.85));
        if let Some(f) = focus {
            card = card.track_focus(&f).key_context("Terminal")
                .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| this.card_key(&kk, ev, cx)))
                .on_action(cx.listener(move |this, _: &Paste, _, cx| this.card_paste(&kp, cx)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, window, cx| { this.card_take_keys(&kf, Some(window), cx); }));
        }
        crate::ui::with_rect(div().id(SharedString::from(format!("e-{id}"))), move || format!("term:{}", e_id(&key))).w_full().py_2().child(card).into_any_element()
    }

    /// Synchronize inline sign-in terminals with any `signinTerm` rows currently shown in Settings or Setup.
    fn signin_sync(&mut self, cx: &mut Context<Self>) {
        let mut active: Vec<(String, String, String, String)> = Vec::new();
        for page in ["settings", "tour"] {
            let Some(rows) = self.data[page]["rows"].as_array() else { continue };
            for r in rows {
                let st = &r["signinTerm"];
                if !st.is_object() { continue }
                let (key, link, prov) = (
                    st["key"].as_str().unwrap_or(""),
                    st["link"].as_str().unwrap_or(""),
                    st["provider"].as_str().unwrap_or(""),
                );
                if key.is_empty() || link.is_empty() || prov.is_empty() { continue }
                let title = st["title"].as_str().unwrap_or(prov);
                if !active.iter().any(|x| x.0 == key) {
                    active.push((key.to_string(), link.to_string(), prov.to_string(), title.to_string()));
                }
            }
        }
        // Detach any sign-in terminals whose row is no longer shown.
        let stale: Vec<String> = self.screens.term.signin_conns.keys()
            .filter(|k| !active.iter().any(|a| &a.0 == *k))
            .cloned()
            .collect();
        for k in stale {
            self.screens.term.signin_conns.remove(&k);
            self.screens.term.screens.remove(&k);
            self.term_rpc("machine.term.stop", json!({"thread": k}));
        }
        // Attach any newly-visible sign-in terminals.
        for (key, link, prov, title) in active {
            if !self.screens.term.signin_conns.contains_key(&key) {
                self.screens.term.ensure_card(&key, &title, SIGNIN_COLS, SIGNIN_ROWS, || cx.focus_handle());
                self.screens.term.signin_conns.insert(key.clone(), SigninConn {
                    link, provider: prov, ready: false, status: trs("Connecting…"), tag: 0, in_flight: false,
                });
                self.signin_request(&key, cx);
            }
        }
    }

    fn signin_request(&mut self, key: &str, cx: &mut Context<Self>) {
        let t = &mut self.screens.term;
        let Some(conn) = t.signin_conns.get_mut(key) else { return };
        if conn.in_flight { return }
        t.remote_tag += 1;
        let tag = t.remote_tag;
        conn.tag = tag;
        conn.ready = false;
        conn.in_flight = true;
        conn.status = trs("Connecting…");
        let params = json!({"on": conn.link, "provider": conn.provider, "cols": SIGNIN_COLS, "rows": SIGNIN_ROWS});
        if self.tx.try_send(Command::Ask("machine.term.signin".into(), params, tag)).is_ok() {
            t.signin_pending.insert(tag, key.to_string());
        } else {
            conn.in_flight = false;
            conn.status = trs("Disconnected");
        }
        cx.notify();
    }

    fn signin_send(&mut self, key: &str, bytes: Vec<u8>) {
        if bytes.is_empty() { return }
        if !self.screens.term.signin_conns.get(key).is_some_and(|c| c.ready) { return }
        for chunk in bytes.chunks(MAX_INPUT) {
            self.term_rpc("machine.term.write", json!({"thread": key, "b": STANDARD.encode(chunk)}));
        }
    }

    fn signin_key(&mut self, key: &str, e: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.screens.term.signin_conns.get(key).is_some_and(|c| c.ready) { cx.stop_propagation(); return }
        let Some(c) = self.screens.term.card(key) else { return };
        let bytes = bytes_for(&e.keystroke, c.vt);
        if bytes.is_empty() { return }
        self.signin_send(key, bytes);
        cx.stop_propagation();
        cx.notify();
    }

    fn signin_paste(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        self.signin_paste_text(key, &text, cx);
    }

    fn signin_paste_text(&mut self, key: &str, text: &str, cx: &mut Context<Self>) {
        let Some(c) = self.screens.term.card(key) else { return };
        let bytes = c.vt.paste(text);
        self.signin_send(key, bytes);
        cx.notify();
    }
}

/// An inline interactive terminal embedded directly inside a Settings/Machines sign-in row.
pub(crate) fn signin_term_el(
    cx: &mut Context<Backplane>,
    t: &Term,
    light: bool,
    key: &str,
    title: &str,
    machine_name: &str,
) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let conn = t.signin_conns.get(key);
    let ready = conn.is_some_and(|x| x.ready);
    let in_flight = conn.is_some_and(|x| x.in_flight);
    let status = conn.map(|x| x.status.clone()).unwrap_or_else(|| trs("Connecting…"));
    let focused = t.card_focused.as_deref() == Some(key);
    let focus = t.card_focus(key);
    let (cw, lh) = t.cell;
    let mut body = div()
        .relative()
        .w_full()
        .h(px(SIGNIN_ROWS as f32 * lh))
        .font(crate::art::mono_font())
        .text_size(px(FONT_PX))
        .line_height(px(lh))
        .text_color(rgb(vt::DEFAULT_FG))
        .whitespace_nowrap()
        .overflow_hidden();
    if let Some(card) = t.card(key) {
        let lines = card.vt.lines(0);
        let cur = card.vt.cursor();
        for (i, line) in lines.iter().take(SIGNIN_ROWS as usize).enumerate() {
            let mut row = div().h(px(lh)).flex();
            for r in shown_runs(&line.runs).iter() {
                row = row.child(
                    div()
                        .text_color(rgb(r.fg))
                        .when(r.bg != vt::DEFAULT_BG, |d| d.bg(rgb(r.bg)))
                        .when(r.bold, |d| d.font_weight(FontWeight::BOLD))
                        .when(r.underline, |d| d.underline())
                        .child(r.text.clone()),
                );
            }
            body = body.child(row);
            let _ = i;
        }
        if cur.visible && cur.y < SIGNIN_ROWS as usize {
            let cur_el = div()
                .absolute()
                .left(px(cur.x as f32 * cw))
                .top(px(cur.y as f32 * lh))
                .w(px(cw))
                .h(px(lh));
            body = body.child(if focused {
                cur_el.bg(rgba(0xd9dce4aa))
            } else {
                cur_el.border_1().border_color(rgb(vt::DEFAULT_FG))
            });
        }
    }
    let state_color = if ready { c("ok") } else if in_flight { rgb(0x8a90a0).into() } else { c("bad") };
    let id_slug = key.replace(['~', ':', '/'], "-");
    let k_paste = key.to_string();
    let k_reconn = key.to_string();
    let k_key = key.to_string();
    let k_act_paste = key.to_string();
    let k_focus = key.to_string();
    let k_mid = key.to_string();
    let btn = |tag: &str, text: String| {
        div()
            .id(SharedString::from(format!("siterm-{tag}-{id_slug}")))
            .px_1()
            .cursor_pointer()
            .text_color(rgb(0x8a90a0))
            .hover(|s| s.text_color(rgb(vt::DEFAULT_FG)))
            .child(text)
    };
    /* i18n-ok: provider and machine name */ let label = format!("{title} · {machine_name}");
    let head = div()
        .h(crate::scale::tpx(26.))
        .px_2()
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(rgb(0x2a2f3a))
        .text_size(crate::scale::tpx(11.))
        .child(div().flex_shrink_0().child(crate::ui::ic(light, "terminal", 12., "dim")))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(vt::DEFAULT_FG)).child(label))
        .child(crate::ui::compact_action().text_color(state_color).child(status))
        .child(btn("paste", trs("Paste")).on_click(cx.listener(move |this, _, _, cx| { this.signin_paste(&k_paste, cx); cx.stop_propagation(); })))
        .when(!ready && !in_flight, |d| {
            d.child(btn("reconn", trs("Reconnect")).on_click(cx.listener(move |this, _, _, cx| { this.signin_request(&k_reconn, cx); cx.stop_propagation(); })))
        });
    let mut box_el = div()
        .id(SharedString::from(format!("signin-term-{id_slug}")))
        .w_full()
        .mt_2()
        .flex()
        .flex_col()
        .bg(rgb(vt::DEFAULT_BG))
        .border_1()
        .border_color(if focused { c("accent") } else { c("line") })
        .child(head)
        .child(div().p(px(6.)).child(body));
    if let Some(f) = focus {
        box_el = box_el
            .track_focus(&f)
            .key_context("Terminal")
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| this.signin_key(&k_key, ev, cx)))
            .on_action(cx.listener(move |this, _: &Paste, _, cx| this.signin_paste(&k_act_paste, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                this.card_take_keys(&k_focus, Some(window), cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                #[cfg(target_os = "linux")]
                {
                    cx.stop_propagation();
                    this.card_take_keys(&k_mid, Some(window), cx);
                    if let Some(text) = cx.read_from_primary().and_then(|c| c.text()) {
                        this.signin_paste_text(&k_mid, &text, cx);
                    }
                }
                #[cfg(not(target_os = "linux"))]
                let _ = (this, window, cx, &k_mid);
            }));
    }
    box_el.into_any_element()
}
fn e_id(key: &str) -> String { key.rsplit(':').next().unwrap_or("").to_string() }

/// The panel, while it is open.
pub fn view(cx: &mut Context<Backplane>, window: &mut Window, light: bool, l: &crate::local::Local, title: &str, t: &Term, left: f32) -> Option<AnyElement> {
    if !t.open { return None }
    let c = |n: &str| theme::color(light, n);
    let v = window.viewport_size();
    let (x, y, w, h) = panel_bounds(t.remote.is_some(), v, left, t.place);
    let (cw, lh) = t.cell;
    let focused = t.focused(window);
    let focus = t.focus.clone()?; let grid = t.grid.clone();
    let (lines, cursor, rows_on, hist, scroll, sel, name) = match t.vt() {
        Some(vt) => (vt.lines(t.scroll), vt.cursor(), vt.rows(), vt.history(), t.scroll.min(vt.history()), t.sel, vt.title().to_string()),
        None => (vec![], vt::VCur { x: 0, y: 0, visible: false }, 0, 0, 0, None, String::new()),
    };
    let fg = |x: u32| rgb(x);
    let mut body = div().relative().font(crate::art::mono_font()).text_size(px(FONT_PX)).line_height(px(lh)).text_color(fg(vt::DEFAULT_FG)).whitespace_nowrap().overflow_hidden().size_full();
    body = body.child(canvas(move |b, _, _| grid.set(b), |_, _, _, _| {}).absolute().size_full());
    // the selection, under the text
    if let Some(s) = sel {
        let ((r0, c0), (r1, c1)) = s.span(); let top = hist - scroll;
        for r in r0.max(top)..=r1.min(top + rows_on.saturating_sub(1)) {
            if r1 < top { break }
            let (from, to) = (if r == r0 { c0 } else { 0 }, if r == r1 { c1 + 1 } else { t.size.0 as usize });
            body = body.child(div().absolute().left(px(from as f32 * cw)).top(px((r - top) as f32 * lh)).w(px((to.saturating_sub(from)) as f32 * cw)).h(px(lh)).bg(rgba(0x5b8cff55)));
        }
    }
    for (i, line) in lines.iter().enumerate() {
        let mut row = div().absolute().left_0().top(px(i as f32 * lh)).h(px(lh)).flex();
        for r in shown_runs(&line.runs).iter() {
            row = row.child(div().text_color(fg(r.fg)).when(r.bg != vt::DEFAULT_BG, |d| d.bg(fg(r.bg))).when(r.bold, |d| d.font_weight(FontWeight::BOLD)).when(r.underline, |d| d.underline()).child(r.text.clone()));
        }
        body = body.child(row);
    }
    if cursor.visible && scroll == 0 && rows_on > 0 {
        let cur = div().absolute().left(px(cursor.x as f32 * cw)).top(px(cursor.y as f32 * lh)).w(px(cw)).h(px(lh));
        body = body.child(if focused { cur.bg(rgba(0xd9dce4aa)) } else { cur.border_1().border_color(rgb(vt::DEFAULT_FG)) });
    }
    let hint = tf("gpui.c.term.hint", &[("hide", crate::keys::hint(l, "term").into()), ("copy", crate::keys::show("secondary-shift-c", crate::keys::mac()).into()), ("paste", crate::keys::show("secondary-shift-v", crate::keys::mac()).into())]);
    // a card popped out says its own title, not its thread's
    let card = t.screens.get(&t.key).map(|s| s.title.clone()).filter(|x| !x.is_empty());
    let terminal = trs("Terminal");
    let label = if crate::streamer::is_on() {
        if t.remote.is_some() || title.is_empty() { terminal } else { format!("{} · {}", terminal, crate::streamer::shown(title)) }
    } else if t.remote.is_some() {
        format!("{} · {} · {}", terminal, t.remote_name, t.remote_status)
    } else if !name.is_empty() {
        name
    } else if let Some(ct) = card {
        format!("{} · {}", terminal, ct)
    } else if title.is_empty() {
        terminal
    } else {
        format!("{} · {}", terminal, title)
    };
    /* i18n-ok: a translated count */ let label = if scroll > 0 { format!("{label} · {}", tf("gpui.c.term.back", &[("n", scroll.into())])) } else { label };
    Some(div().id("floating-terminal").absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).flex().flex_col()
        .bg(rgb(vt::DEFAULT_BG)).border_1().border_color(if focused { c("accent") } else { c("line") }).shadow_lg()
        .track_focus(&focus).key_context("Terminal")
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.term_key(e, cx)))
        .on_action(cx.listener(|this, _: &Copy, _, cx| this.term_copy(cx)))
        .on_action(cx.listener(|this, _: &Paste, _, cx| this.term_paste(cx)))
        .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| this.term_wheel(e, cx)))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
            let t = &mut this.screens.term; t.take_keys(window);
            match t.cell_at(e.position) { Some(p) => t.press(p, e.click_count, e.modifiers.shift), None => t.sel = None }
            cx.stop_propagation(); cx.notify();
        }))
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let t = &mut this.screens.term; if !t.dragging { return }
            if let Some(p) = t.cell_at(e.position) { if t.drag(p) { cx.notify(); } }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.term_released(cx)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.term_released(cx)))
        // on Linux a middle click pastes the PRIMARY selection into the shell; the selection on show stays
        .on_mouse_down(MouseButton::Middle, cx.listener(|this, _: &MouseDownEvent, window, cx| {
            #[cfg(target_os = "linux")]
            { cx.stop_propagation(); this.screens.term.take_keys(window); if let Some(text) = cx.read_from_primary().and_then(|c| c.text()) { this.term_paste_text(&text, cx); } }
            #[cfg(not(target_os = "linux"))]
            let _ = (this, window, cx);
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| { cx.stop_propagation(); this.term_menu(e.position, cx); }))
        .child(div().h(crate::scale::tpx(HEAD)).flex_shrink_0().px_3().flex().items_center().gap_3().border_b_1().border_color(rgb(0x2a2f3a)).text_size(crate::scale::tpx(11.))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(vt::DEFAULT_FG)).child(label))
            .when(t.remote.is_none(), |d| d.child(div().min_w_0().overflow_hidden().text_ellipsis().text_color(rgb(0x8a90a0)).whitespace_nowrap().child(hint)))
            .when(t.remote.is_some(), |d| d.child(div().id("remote-copy").cursor_pointer().child(trs("Copy")).on_click(cx.listener(|this, _, _, cx| this.term_copy(cx)))).child(div().id("remote-paste").cursor_pointer().child(trs("Paste")).on_click(cx.listener(|this, _, _, cx| this.term_paste(cx)))))
            .when(t.remote.is_some() && !t.remote_ready && !t.pending.contains_key(&t.remote_tag), |d| d.child(div().id("term-reconnect").cursor_pointer().child(trs("Reconnect")).on_click(cx.listener(|this, _, _, cx| this.remote_request(cx)))))
            .child(div().id("term-close").cursor_pointer().px_1().text_color(rgb(0x8a90a0)).hover(|s| s.text_color(rgb(vt::DEFAULT_FG))).child("✕")
                .on_click(cx.listener(|this, _, _, cx| { this.term_hide(cx); }))))
        .child(div().flex_1().min_h_0().p(px(PAD)).child(body))
        .into_any_element())
}

/// Interactive terminal rendered full-bleed inside a right-docked side viewer pane (sharing the exact same `Term` session state).
pub fn docked_view(cx: &mut Context<Backplane>, window: &mut Window, light: bool, l: &crate::local::Local, title: &str, t: &Term) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (cw, lh) = t.cell;
    let focused = t.focused(window);
    let Some(focus) = t.focus.clone() else { return div().size_full().into_any_element() };
    let grid = t.grid.clone();
    let (lines, cursor, rows_on, hist, scroll, sel, name) = match t.vt() {
        Some(vt) => (vt.lines(t.scroll), vt.cursor(), vt.rows(), vt.history(), t.scroll.min(vt.history()), t.sel, vt.title().to_string()),
        None => (vec![], vt::VCur { x: 0, y: 0, visible: false }, 0, 0, 0, None, String::new()),
    };
    let fg = |x: u32| rgb(x);
    let mut body = div().relative().font(crate::art::mono_font()).text_size(px(FONT_PX)).line_height(px(lh)).text_color(fg(vt::DEFAULT_FG)).whitespace_nowrap().overflow_hidden().size_full();
    body = body.child(canvas(move |b, _, _| grid.set(b), |_, _, _, _| {}).absolute().size_full());
    if let Some(s) = sel {
        let ((r0, c0), (r1, c1)) = s.span(); let top = hist - scroll;
        for r in r0.max(top)..=r1.min(top + rows_on.saturating_sub(1)) {
            if r1 < top { break }
            let (from, to) = (if r == r0 { c0 } else { 0 }, if r == r1 { c1 + 1 } else { t.size.0 as usize });
            body = body.child(div().absolute().left(px(from as f32 * cw)).top(px((r - top) as f32 * lh)).w(px((to.saturating_sub(from)) as f32 * cw)).h(px(lh)).bg(rgba(0x5b8cff55)));
        }
    }
    for (i, line) in lines.iter().enumerate() {
        let mut row = div().absolute().left_0().top(px(i as f32 * lh)).h(px(lh)).flex();
        for r in shown_runs(&line.runs).iter() {
            row = row.child(div().text_color(fg(r.fg)).when(r.bg != vt::DEFAULT_BG, |d| d.bg(fg(r.bg))).when(r.bold, |d| d.font_weight(FontWeight::BOLD)).when(r.underline, |d| d.underline()).child(r.text.clone()));
        }
        body = body.child(row);
    }
    if cursor.visible && scroll == 0 && rows_on > 0 {
        let cur = div().absolute().left(px(cursor.x as f32 * cw)).top(px(cursor.y as f32 * lh)).w(px(cw)).h(px(lh));
        body = body.child(if focused { cur.bg(rgba(0xd9dce4aa)) } else { cur.border_1().border_color(rgb(vt::DEFAULT_FG)) });
    }
    let hint = tf("gpui.c.term.hint", &[("hide", crate::keys::hint(l, "term").into()), ("copy", crate::keys::show("secondary-shift-c", crate::keys::mac()).into()), ("paste", crate::keys::show("secondary-shift-v", crate::keys::mac()).into())]);
    let card = t.screens.get(&t.key).map(|s| s.title.clone()).filter(|x| !x.is_empty());
    /* i18n-ok: names around a translated word */ let label = if !name.is_empty() { name } else if let Some(ct) = card { format!("{} · {ct}", trs("Terminal")) } else if title.is_empty() { trs("Terminal") } else { format!("{} · {title}", trs("Terminal")) };
    /* i18n-ok: a translated count */ let label = if scroll > 0 { format!("{label} · {}", tf("gpui.c.term.back", &[("n", scroll.into())])) } else { label };
    div().id("docked-terminal").size_full().flex().flex_col()
        .bg(rgb(vt::DEFAULT_BG)).border_t_1().border_color(if focused { c("accent") } else { c("line") })
        .track_focus(&focus).key_context("Terminal")
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.term_key(e, cx)))
        .on_action(cx.listener(|this, _: &Copy, _, cx| this.term_copy(cx)))
        .on_action(cx.listener(|this, _: &Paste, _, cx| this.term_paste(cx)))
        .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| this.term_wheel(e, cx)))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
            let t = &mut this.screens.term; t.take_keys(window);
            match t.cell_at(e.position) { Some(p) => t.press(p, e.click_count, e.modifiers.shift), None => t.sel = None }
            cx.stop_propagation(); cx.notify();
        }))
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let t = &mut this.screens.term; if !t.dragging { return }
            if let Some(p) = t.cell_at(e.position) { if t.drag(p) { cx.notify(); } }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.term_released(cx)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.term_released(cx)))
        .on_mouse_down(MouseButton::Middle, cx.listener(|this, _: &MouseDownEvent, window, cx| {
            #[cfg(target_os = "linux")]
            { cx.stop_propagation(); this.screens.term.take_keys(window); if let Some(text) = cx.read_from_primary().and_then(|c| c.text()) { this.term_paste_text(&text, cx); } }
            #[cfg(not(target_os = "linux"))]
            let _ = (this, window, cx);
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| { cx.stop_propagation(); this.term_menu(e.position, cx); }))
        .child(div().h(crate::scale::tpx(HEAD)).flex_shrink_0().px_3().flex().items_center().gap_3().border_b_1().border_color(rgb(0x2a2f3a)).text_size(crate::scale::tpx(11.))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(vt::DEFAULT_FG)).child(label))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().text_color(rgb(0x8a90a0)).whitespace_nowrap().child(hint))
            .child(div().id("docked-term-copy").cursor_pointer().px_1().text_color(rgb(0x8a90a0)).hover(|s| s.text_color(rgb(vt::DEFAULT_FG))).child(trs("Copy"))
                .on_click(cx.listener(|this, _, _, cx| this.term_copy(cx)))))
        .child(div().flex_1().min_h_0().p(px(PAD)).child(body))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn streamer_preserves_wide_cells_across_colors() {
        let run = |text: &str, fg| vt::VRun { text: text.into(), fg, bg: 0, bold: false, underline: false };
        let rows = masked_runs(&[run("x=漢", 1), run("字!", 2)], "x=••!");
        assert_eq!(rows[0].text, "x=••");
        assert_eq!(rows[1].text, "••!");
        assert_eq!(rows[1].fg, 2);
    }
    #[test] fn remote_identity_is_required() {
        for r in [json!({"ok":false}),json!({"ok":true,"key":"local"}),json!({"ok":true,"on":"desk","key":"other~rterm:12"}),json!({"ok":true,"on":"other","key":"desk~rterm:12"})] { assert_eq!(remote_key("desk",&r), None); }
        assert_eq!(remote_key("desk",&json!({"ok":true,"on":"desk","key":"desk~rterm:12"})),Some("desk~rterm:12"));
    }
    use core::prelude::v1::test;
    #[test] fn a_cards_state_reads_in_japanese() {
        crate::i18n::with_lang("ja", || { assert_eq!(state_word("running"), "実行中"); assert_eq!(state_word("done 0"), "完了 · 終了コード 0"); assert_eq!(state_word("exited 3"), "終了 3"); assert_eq!(state_word("failed to start"), "起動に失敗"); });
    }
    #[test] fn card_text_and_scroll_clamp_cleanly() {
        let mut t = Term::new_detached();
        t.ensure("card-1");
        let mut payload = String::new();
        for i in 1..=30 { payload.push_str(&format!("line {i}\r\n")); }
        t.frame("card-1", None, payload.as_bytes(), Some((40, 8)), None);
        let txt = card_text(t.card("card-1").unwrap().vt);
        assert!(txt.contains("line 1") && txt.contains("line 30"));
        assert!(!t.card_scroll("card-1", -5), "cannot scroll below 0");
        assert!(t.card_scroll("card-1", 4), "scrolls into scrollback");
        assert_eq!(t.card("card-1").unwrap().scroll, 4);
        assert!(t.card_scroll("card-1", 10_000), "clamps to history length");
        let max_h = t.card("card-1").unwrap().vt.history();
        assert_eq!(t.card("card-1").unwrap().scroll, max_h);
        t.card_toggle("card-1"); // open
        t.card_toggle("card-1"); // collapse resets scroll
        assert_eq!(t.card("card-1").unwrap().scroll, 0);
    }

    fn ks(s: &str) -> Keystroke { Keystroke::parse(s).unwrap() }
    /// A keystroke as the platform hands it over: the key, and the text it typed.
    fn typed(s: &str, ch: &str) -> Keystroke { let mut k = ks(s); k.key_char = Some(ch.into()); k }
    fn b(k: &Keystroke) -> Vec<u8> { bytes_for(k, &Vt::new(80, 24)) }

    #[test] fn keys_become_the_bytes_a_terminal_sends() {
        assert_eq!(b(&typed("a", "a")), b"a"); assert_eq!(b(&typed("shift-a", "A")), b"A"); assert_eq!(b(&typed("`", "`")), b"`", "a backtick is the shell's");
        assert_eq!(b(&typed("space", " ")), b" "); assert_eq!(b(&ks("ctrl-space")), [0]);
        assert_eq!(b(&ks("ctrl-c")), [3]); assert_eq!(b(&ks("ctrl-d")), [4]); assert_eq!(b(&ks("ctrl-k")), [11]); assert_eq!(b(&ks("ctrl-l")), [12]);
        assert_eq!(b(&ks("enter")), [13]); assert_eq!(b(&ks("backspace")), [127]); assert_eq!(b(&ks("shift-backspace")), [127]); assert_eq!(b(&ks("tab")), [9]); assert_eq!(b(&ks("shift-tab")), b"\x1b[Z");
        assert_eq!(b(&ks("escape")), [27]); assert_eq!(b(&ks("up")), b"\x1b[A"); assert_eq!(b(&ks("left")), b"\x1b[D"); assert_eq!(b(&ks("ctrl-right")), b"\x1b[1;5C");
        assert_eq!(b(&ks("home")), b"\x1b[H"); assert_eq!(b(&ks("delete")), b"\x1b[3~"); assert_eq!(b(&ks("pageup")), b"\x1b[5~"); assert_eq!(b(&ks("f1")), b"\x1bOP"); assert_eq!(b(&ks("f5")), b"\x1b[15~");
        assert_eq!(b(&typed("é", "é")), "é".as_bytes());
        if !cfg!(target_os = "macos") { assert_eq!(b(&typed("alt-b", "b")), b"\x1bb", "Alt is Meta"); }
        assert_eq!(b(&ks("cmd-c")), b"", "a Cmd chord is the app's"); assert_eq!(b(&ks("f13")), b"");
    }
    #[test] fn arrows_follow_application_cursor_mode() {
        let mut vt = Vt::new(80, 24); vt.feed(b"\x1b[?1h");
        assert_eq!(bytes_for(&ks("up"), &vt), b"\x1bOA");
    }
    #[test] fn toggling_shows_then_takes_the_keyboard_then_hides() {
        assert_eq!(toggle(false, false), Toggle::Show); assert_eq!(toggle(true, false), Toggle::Focus); assert_eq!(toggle(true, true), Toggle::Hide);
        assert_eq!(dismiss(false, false), None); assert_eq!(dismiss(true, true), Some(Toggle::Hide)); assert_eq!(dismiss(true, false), Some(Toggle::Focus));
    }
    #[test] fn the_grid_fits_the_panel() {
        assert_eq!(grid_size(800., 340., 8., 17.), (100, 20)); assert_eq!(grid_size(3., 3., 8., 17.), (1, 1)); assert_eq!(grid_size(1e6, 1e6, 1., 1.), (vt::MAX_COLS as u16, vt::MAX_ROWS as u16));
        let (x, y, w, h) = panel(1400., 900.); assert!(x > 0. && y >= 40. && w <= 1000. && h <= 460. && y + h <= 900.);
        let (x, _, w, _) = panel_in(1400., 900., 264., 70.); assert!(x >= 264. && x + w <= 1400. - 70., "inside the thread's column: {x} {w}");
        assert!(((x - 264.) - (1400. - 70. - x - w)).abs() < 1., "centred in it");
    }
    #[test] fn frames_draw_only_screens_it_holds_and_a_new_shell_starts_blank() {
        let mut t = Term { size: (20, 4), ..Term::new_detached() };
        assert_eq!(t.frame("t1", Some(9), b"hi", None, None), (vec![], false), "a screen it never opened is not drawn");
        assert!(t.ensure("t1")); t.key = "t1".into(); t.open = true;
        t.frame("t1", Some(9), b"hello", None, None);
        assert_eq!(row_text(t.vt().unwrap(), t.vt().unwrap().history()), "hello");
        let (replies, _) = t.frame("t1", Some(9), b"\x1b[6n", None, None); assert_eq!(replies, b"\x1b[1;6R", "the cursor report goes back to the shell");
        t.frame("t1", Some(10), b"new", None, None); assert_eq!(row_text(t.vt().unwrap(), 0), "new", "another pid: a new shell on a blank screen");
        t.frame("t1", None, b"\x1b[2;1Hsnap", Some((30, 6)), None); let vt = t.vt().unwrap(); assert_eq!((vt.cols(), vt.rows()), (30, 6)); assert_eq!(row_text(vt, 1), "snap");
        assert_eq!(t.frame("t1", None, b"", None, None).1, true, "a snapshot of another size is cut to the panel's");
        t.open = false; assert_eq!(t.frame("t1", Some(10), b"\x1b[6n", None, None).0, b"", "a hidden terminal leaves the replies to whoever shows it");
    }
    #[test] fn screens_are_bounded() {
        let mut t = Term::new_detached();
        for i in 0..(MAX_SCREENS + 12) { t.ensure(&format!("t{i}")); t.key = format!("t{i}"); }
        assert_eq!(t.screens.len(), MAX_SCREENS); assert!(t.has(&format!("t{}", MAX_SCREENS + 11)) && !t.has("t0"));
    }
    #[test] fn a_card_shows_the_rows_that_end_at_the_cursor_until_expanded() {
        let mut v = Vt::new(40, 24); assert_eq!(card_window(&v, false), (0, CARD_ROWS), "a blank screen shows its top");
        for i in 0..12 { v.feed(format!("line {i}\r\n").as_bytes()); } // the cursor on row 12
        assert_eq!(card_window(&v, false), (13 - CARD_ROWS, CARD_ROWS)); assert_eq!(card_window(&v, true), (0, 24), "expanded: every row");
        let mut s = Vt::new(40, 5); s.feed(b"a\r\nb"); assert_eq!(card_window(&s, false), (0, 5), "a small terminal is all shown");
        let mut a = Vt::new(40, 24); a.feed(b"\x1b[?1049h\x1b[20;1Hbottom"); assert_eq!(card_window(&a, false), (0, CARD_ROWS), "a full-screen program shows its top");
    }
    #[test] fn a_cards_state_reads_as_words_and_says_whether_it_takes_keys() {
        assert_eq!(state_word("running"), "running"); assert_eq!(state_word("done 0"), "done · exit 0"); assert_eq!(state_word("exited 3"), "exited 3"); assert_eq!(state_word("stopped"), "stopped");
        assert!(live("") && live("running") && live("done 1")); assert!(!live("exited 0") && !live("stopped") && !live("failed to start"));
    }
    #[test] fn a_state_frame_changes_only_the_state_and_cards_keep_their_size_when_the_panel_resizes() {
        let mut t = Term::new_detached(); t.ensure("x:t:1"); t.frame("x:t:1", None, b"", Some((60, 10)), None); t.frame("x:t:1", Some(4), b"hi", None, None);
        t.frame("x:t:1", None, b"", None, Some("done 0")); assert_eq!(t.state_of("x:t:1"), "done 0"); assert!(row_text(&t.screens["x:t:1"].vt, 0).starts_with("hi"));
        t.key = "t".into(); t.ensure("t"); t.resize(100, 30); assert_eq!((t.screens["x:t:1"].vt.cols(), t.screens["x:t:1"].vt.rows()), (60, 10), "the card is not the panel");
        assert_eq!(t.screens["t"].vt.cols(), 100);
    }
    #[test] fn run_in_terminal_types_the_command_and_never_enter() {
        let plain = Vt::new(80, 24);
        assert_eq!(prefill_bytes("sudo apt-get install -y x\n", &plain), b"sudo apt-get install -y x".to_vec());
        // a shell without bracketed paste: one line, so nothing runs before the person's Enter
        assert_eq!(prefill_bytes("cd a \\\n  && make\n# done\nmake install", &plain), b"cd a    && make && make install".to_vec());
        let mut b = Vt::new(80, 24); b.feed(b"\x1b[?2004h$ ");
        let got = prefill_bytes("make\nmake install", &b);
        assert_eq!(got, b"\x1b[200~make\rmake install\x1b[201~".to_vec());
        assert!(!got.ends_with(b"\r"));
    }
    #[test] fn run_in_terminal_waits_for_the_prompt_and_not_into_a_full_screen_program() {
        let mut v = Vt::new(80, 24);
        assert_eq!(prefill_ready(&v, std::time::Duration::ZERO), Some(false));
        v.feed(b"$ "); assert_eq!(prefill_ready(&v, std::time::Duration::ZERO), Some(false)); assert_eq!(prefill_ready(&v, PREFILL_WAIT), Some(true));
        v.feed(b"\x1b[?2004h"); assert_eq!(prefill_ready(&v, std::time::Duration::ZERO), Some(true));
        v.feed(b"\x1b[?1049h"); assert_eq!(prefill_ready(&v, PREFILL_WAIT), None);
    }
    #[test] fn the_terminal_belongs_to_the_chat_on_screen() {
        let d = |v: &str| serde_json::from_str::<serde_json::Value>(v).unwrap();
        assert_eq!(term_key_of(&d("{}"), "h1|t1"), "t1");
        assert_eq!(term_key_of(&d(r#"{"bot":{"kind":"bot","id":"b1","chat":"tb"}}"#), "t1"), "tb");
        assert_eq!(term_key_of(&d(r#"{"bot":{"kind":"bot","id":"b1","chat":""}}"#), "t1"), "t1");
        assert_eq!(term_key_of(&d(r#"{"bot":{"kind":"room","id":"r1"}}"#), "t1"), "room:r1");
    }
    #[test] fn a_selection_copies_its_text() {
        let mut vt = Vt::new(20, 3); vt.feed(b"one two\r\nthree   \r\nfour");
        assert_eq!(selected_text(&vt, &Sel { a: (0, 4), b: (0, 6) }), "two");
        assert_eq!(selected_text(&vt, &Sel { a: (2, 1), b: (0, 4) }), "two\nthree\nfo", "either direction, trailing blanks dropped");
        let mut vt = Vt::new(10, 2); vt.feed(b"a\r\nb\r\nc\r\nd"); assert_eq!(vt.history(), 2);
        assert_eq!(selected_text(&vt, &Sel { a: (0, 0), b: (3, 0) }), "a\nb\nc\nd", "rows in the scrollback too");
    }
    #[test] fn a_double_click_takes_the_word_and_a_triple_the_row() {
        let mut vt = Vt::new(40, 3); vt.feed(b"ls /home/user/a-b.txt  x\r\n\r\n  two words   ");
        let w = |c: usize| word_at(&vt, (0, c)).map(|s| selected_text(&vt, &s));
        assert_eq!(w(0).as_deref(), Some("ls")); assert_eq!(w(1).as_deref(), Some("ls"));
        assert_eq!(w(8).as_deref(), Some("/home/user/a-b.txt"), "a path is one word"); assert_eq!(w(3).as_deref(), Some("/home/user/a-b.txt"));
        assert_eq!(w(23).as_deref(), Some("x"), "a word of one cell");
        assert_eq!(w(2), None, "on a blank, nothing"); assert_eq!(w(30), None, "past the row's text");
        assert_eq!(row_sel(&vt, 2), Some(Sel { a: (2, 0), b: (2, 10) }), "to the last non-blank column");
        assert_eq!(row_sel(&vt, 1), None, "an empty row");
    }
    #[test] fn a_drag_after_a_double_or_triple_click_goes_by_words_or_rows() {
        let o = Sel { a: (1, 4), b: (1, 8) };
        assert_eq!(extend(o, Some(Sel { a: (1, 12), b: (1, 15) }), (1, 13)), Sel { a: (1, 4), b: (1, 15) }, "on: the origin's start stays");
        assert_eq!(extend(o, Some(Sel { a: (1, 0), b: (1, 2) }), (1, 1)), Sel { a: (1, 8), b: (1, 0) }, "back: the origin's end stays");
        assert_eq!(extend(o, Some(o), (1, 6)), o, "inside: the origin");
        assert_eq!(extend(o, None, (1, 10)), Sel { a: (1, 4), b: (1, 10) }, "a blank: its cell");
        let row = Sel { a: (2, 0), b: (2, 9) };
        assert_eq!(extend(row, Some(Sel { a: (4, 0), b: (4, 3) }), (4, 1)), Sel { a: (2, 0), b: (4, 3) }, "rows down");
        assert_eq!(extend(row, Some(Sel { a: (0, 0), b: (0, 5) }), (0, 9)), Sel { a: (2, 9), b: (0, 0) }, "rows up");
        // a double click on "world" dragged to "terminal" copies the words between, whole
        let mut t = Term::new_detached(); t.key = "k".into(); t.ensure("k"); t.frame("k", None, b"hello world from the terminal", None, None);
        t.press((0, 7), 2, false); assert_eq!(t.drag((0, 24)), true); assert_eq!(t.release().as_deref(), Some("world from the terminal"));
        t.press((0, 2), 3, false); t.drag((0, 0)); assert_eq!(t.release().as_deref(), Some("hello world from the terminal"), "a triple click: the row");
        t.press((0, 3), 1, false); assert_eq!(t.release(), None); assert_eq!(t.sel, None, "a click clears it");
        t.press((0, 1), 1, false); t.drag((0, 3)); t.release(); t.press((0, 7), 1, true); assert_eq!(t.release().as_deref(), Some("ello wo"), "Shift+click extends from the anchor");
        t.sel = None; t.press((0, 4), 1, true); assert_eq!(t.release(), None, "with nothing selected, a plain click");
        t.press((0, 0), 2, false); assert_eq!(t.release().as_deref(), Some("hello"), "a double click's mouse up keeps it");
        t.press((0, 5), 2, false); assert_eq!(t.sel, None, "a double click on a blank selects nothing");
    }
}
