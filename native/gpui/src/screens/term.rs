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
struct Screen { vt: Vt, pid: i32, used: u64, state: String, focus: Option<FocusHandle>, open: bool, home: (u16, u16), title: String, wheel: Wheel }
/// What the wheel did to a terminal: `scroll` rows back into the scrollback (0: the live screen), and the part of a line not moved yet.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Wheel { pub scroll: usize, rest: f32 }
impl Wheel {
    /// The wheel turned by `lines` (up is positive; a touchpad sends parts of a line), which are `times` as many in the scrollback. A full-screen program that takes keys (`keys`: it runs,
    /// and its machine is there) gets a press of Up or Down for each line, a screenful at most, as other terminals do: the scrollback is the
    /// shell's, not the program's. Else the scrollback moves. Answers whether it moved, and the bytes for the program.
    pub fn turn(&mut self, vt: &Vt, keys: bool, (lines, times): (f32, f32)) -> (bool, Vec<u8>) {
        let program = vt.alt() && keys;
        let lines = if program { lines } else { lines * times };
        if self.rest * lines < 0. { self.rest = 0. }
        self.rest += lines;
        // ten tenths are a line, though they add up to a little less
        let n = (self.rest + 0.001f32.copysign(self.rest)).trunc();
        self.rest -= n;
        if program {
            let moved = self.scroll > 0; self.scroll = 0;
            let presses = (n.abs() as usize).min(vt.rows());
            return (moved, vt.key(keysym(if n > 0. { "up" } else { "down" }).unwrap_or(0), 0, 0).repeat(presses))
        }
        let (was, end) = (self.scroll, vt.history());
        self.scroll = (was as i64 + n as i64).clamp(0, end as i64) as usize;
        if self.scroll == if lines > 0. { end } else { 0 } { self.rest = 0. }
        (self.scroll != was, vec![])
    }
}
/// An event's lines, and how many times as far the scrollback goes: a wheel's lines are the system's already (3 a step on Linux), and three times
/// that is what the scrollback has always moved.
fn wheel_lines(e: &ScrollWheelEvent) -> (f32, f32) { match e.delta { ScrollDelta::Pixels(p) => (f32::from(p.y) / LINE_PX, 1.), ScrollDelta::Lines(l) => (l.y, 3.) } }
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
    /// the hub that stood in for the chosen one when that terminal was opened (`Offers::on_home`): only through the same hub is it reached
    remote_via: Option<String>,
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
    pub wheel: Wheel,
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
/// The panel's place and size, (x, y, w, h), in a window of `vw` x `vh` between the sidebar (`left` wide) and the rail (`right`): centred on the thread's column, never over the sidebar (it hung 63 px over it).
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
/// The texts of `rows` (absolute), each as `row_text` has it. The emulator builds a whole screen at a time: each is asked for once.
fn row_texts(vt: &Vt, rows: std::ops::Range<usize>) -> Vec<String> { row_texts_from(vt.history(), vt.rows(), rows, |scroll| vt.lines(scroll)) }
fn row_texts_from(hist: usize, high: usize, rows: std::ops::Range<usize>, mut screen: impl FnMut(usize) -> Vec<vt::VLine>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(rows.len());
    let written = rows.end.min(hist + high);
    while rows.start + out.len() < written {
        let abs = rows.start + out.len();
        let start = abs.min(hist);
        let lines = screen(hist - start);
        let Some(seen) = lines.get(abs - start..).filter(|l| !l.is_empty()) else { break };
        out.extend(seen.iter().take(written - abs).map(|l| l.runs.iter().map(|r| r.text.as_str()).collect::<String>()));
    }
    out.resize(rows.len(), String::new());
    out
}
/// What a selection covers, rows joined by newlines (trailing blanks are not part of a row).
pub fn selected_text(vt: &Vt, s: &Sel) -> String {
    let ((r0, c0), (r1, c1)) = s.span();
    let mut out = vec![];
    for (r, t) in (r0..=r1).zip(row_texts(vt, r0..r1 + 1)) {
        let t: Vec<char> = t.chars().collect();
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
    let mut lines: Vec<String> = row_texts(vt, 0..total).iter().map(|t| t.trim_end().to_string()).collect();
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
    /// `on_home`: the hub that stands in for the chosen one now.
    fn reached(&self, on_home: Option<&str>) -> bool { self.remote.is_some() && self.remote_via.as_deref() == on_home }
    pub fn new(focus: FocusHandle) -> Term { Term { focus: Some(focus), ..Term::new_detached() } }
    pub fn new_detached() -> Term {
        Term { remote: None, remote_via: None, remote_name: String::new(), remote_ready: false, remote_status: String::new(), remote_tag: MACHINE_TAG, pending: HashMap::new(), signin_conns: HashMap::new(), signin_pending: HashMap::new(), open: false, place: None, key: String::new(), screens: HashMap::new(), focus: None, size: (100, 24), cell: (8., LINE_PX), grid: Rc::new(Cell::new(Bounds::default())), sel: None, dragging: false, unit: Unit::Cell, origin: None, wheel: Wheel::default(), tick: 0, script: None, focus_card: None, card_focused: None, focus_panel: false, prefill: None }
    }
    pub fn is_remote(&self) -> bool { self.remote.is_some() }
    pub fn focused(&self, window: &Window) -> bool { self.focus.as_ref().is_some_and(|f| f.is_focused(window)) }
    pub fn take_keys(&self, window: &mut Window) { if let Some(f) = &self.focus { f.focus(window) } }
    pub fn vt(&self) -> Option<&Vt> { self.screens.get(&self.key).map(|s| &s.vt) }
    /// A screen for `key`, made blank at this size when there is none (and the oldest other one dropped past MAX_SCREENS). True when new.
    pub fn ensure(&mut self, key: &str) -> bool {
        self.tick += 1; let tick = self.tick;
        if let Some(s) = self.screens.get_mut(key) { s.used = tick; return false }
        while self.screens.len() >= MAX_SCREENS {
            let Some(old) = self.screens.iter().filter(|(k, _)| *k != &self.key && !self.signin_conns.contains_key(*k)).min_by_key(|(_, s)| s.used).map(|(k, _)| k.clone()) else { break };
            self.screens.remove(&old);
        }
        self.screens.insert(key.into(), Screen { vt: Vt::new(self.size.0 as usize, self.size.1 as usize), pid: 0, used: tick, state: String::new(), focus: None, open: false, home: (0, 0), title: String::new(), wheel: Wheel::default() });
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
    pub fn card(&self, key: &str) -> Option<CardView<'_>> { self.screens.get(key).map(|s| CardView { vt: &s.vt, state: &s.state, focus: s.focus.as_ref(), open: s.open, home: s.home, scroll: s.wheel.scroll.min(s.vt.history()) }) }
    pub fn card_toggle(&mut self, key: &str) { if let Some(s) = self.screens.get_mut(key) { s.open = !s.open; if !s.open { s.wheel = Wheel::default(); } } }
    /// The wheel over the terminal on show: whether its history moved, and the keys for its program.
    pub fn turn(&mut self, lines: (f32, f32)) -> (bool, Vec<u8>) {
        let Some(s) = self.screens.get(&self.key) else { return (false, vec![]) };
        self.wheel.turn(&s.vt, live(&s.state) && (self.remote.is_none() || self.remote_ready), lines)
    }
    /// The wheel over an expanded card. A full-screen program gets keys only when the card has the keyboard: a person scrolling the thread past
    /// it means the thread, and its screen stays as it is.
    pub fn card_turn(&mut self, key: &str, lines: (f32, f32)) -> (bool, Vec<u8>) {
        let focused = self.card_focused.as_deref() == Some(key);
        let Some(s) = self.screens.get_mut(key) else { return (false, vec![]) };
        let keys = live(&s.state);
        if keys && s.vt.alt() && !focused { return (std::mem::take(&mut s.wheel).scroll > 0, vec![]) }
        s.wheel.turn(&s.vt, keys, lines)
    }
    /// Whether the wheel over this card is its program's, and the thread's under it stays where it is.
    pub fn card_holds_wheel(&self, key: &str) -> bool {
        self.card_focused.as_deref() == Some(key) && self.screens.get(key).is_some_and(|s| s.open && s.vt.alt() && live(&s.state))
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
            if self.wheel.scroll > 0 { self.wheel.scroll = self.wheel.scroll.min(s.vt.history()); }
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
        Some((vt.history() - self.wheel.scroll.min(vt.history()) + row, col))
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
        t.wheel = Wheel::default();
        t.prefill = None;
        t.focus_panel = true;
        t.remote_tag += 1;
        let rows = || ["settings","tour"].into_iter().flat_map(|page| self.data[page]["rows"].as_array().into_iter().flatten());
        t.remote_name = rows().flat_map(|row| row["buttons"].as_array().into_iter().flatten())
            .find(|b| b["action"] == "machine-terminal-open" && b["value"] == link && b["machineName"].is_string())
            .and_then(|b| b["machineName"].as_str())
            .or_else(|| rows().find(|r| r["machine"] == link).and_then(|r| r["label"].as_str())).unwrap_or(link).to_owned();
        t.remote = Some(link.to_owned());
        t.remote_via = self.screens.offers.on_home.clone();
        t.remote_ready = false;
        t.remote_status = trs("Connecting…");
        self.remote_request(cx);
    }
    /// Whether the window's connection is to the hub its terminal on another machine was opened through. While the home hub stands in, nothing about that
    /// terminal is said to it: it knows no such one. Back on its own hub the window asks for it again (`term_rejoin`).
    fn remote_here(&self) -> bool { self.screens.term.reached(self.screens.offers.on_home.as_deref()) }
    fn remote_request(&mut self, cx: &mut Context<Self>) {
        if !self.remote_here() {
            let t = &mut self.screens.term;
            if t.remote.is_some() { t.remote_status = tf("machines.setup.ui.disconnected", &[("reason", crate::i18n::t("remote.away").into())]); cx.notify(); }
            return
        }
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
            t.wheel = Wheel::default();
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
        let t = &mut self.screens.term; t.open = true; t.key = key.clone(); t.sel = None; t.wheel = Wheel::default();
        let fresh = t.ensure(&key); let (c, r) = t.size;
        self.term_rpc("term.open", json!({"thread": key, "cols": c, "rows": r}));
        if fresh { self.term_rpc("term.snap", json!({"key": key})); }
        self.screens.term.take_keys(window); self.ui_epoch += 1; cx.notify();
    }
    /// The window closes: its terminal on another machine is stopped there, which would else keep it for minutes as if the window came back. What is
    /// given back waits until the hub was told, `BYE` at most; with no such terminal open there is nothing to wait for.
    pub(crate) fn remote_leave(&self) -> impl FnOnce() + use<> {
        const BYE: std::time::Duration = std::time::Duration::from_millis(50);
        let t = &self.screens.term; let mut told = None;
        if self.remote_here() && !t.key.is_empty() {
            let key = t.key.clone(); let (tx, rx) = std::sync::mpsc::channel();
            self.term_rpc("machine.term.stop", json!({"thread":key}));
            if self.tx.try_send(Command::Bye(tx)).is_ok() { told = Some(rx) }
        }
        move || if let Some(rx) = told { let _ = rx.recv_timeout(BYE); }
    }
    /// The terminal on another machine is put away and its program stopped; a terminal of this hub stays as it is.
    pub(crate) fn remote_hide(&mut self, cx: &mut Context<Self>) { if self.screens.term.remote.is_some() { self.term_hide(cx); } }
    /// Put the terminal away; the shell runs on, and the message box has the keyboard.
    pub(crate) fn term_hide(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.screens.term.open { return false }
        let here = self.remote_here();
        if self.screens.term.remote.take().is_some() {
            let key = std::mem::take(&mut self.screens.term.key);
            self.screens.term.screens.remove(&key);
            if here && !key.is_empty() { self.term_rpc("machine.term.stop",json!({"thread":key})); }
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
        let t = &mut self.screens.term; t.open = true; t.key = key.clone(); t.sel = None; t.wheel = Wheel::default();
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
        if self.screens.shell.on && self.screens.shell.page_up && self.screens.term.remote.is_none() {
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
        let t = &mut self.screens.term; t.open = true; t.key = key.to_string(); t.sel = None; t.wheel = Wheel::default(); t.ensure(key);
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
        // subtract 2 px for the panel's 1 px border on each side so the last column never clips at the inner edge
        let (c, r) = grid_size(w - 2. * PAD - 2., h - HEAD * crate::scale::s() - 2. * PAD - 2., cw, LINE_PX);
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
        let t = &mut self.screens.term; t.wheel = Wheel::default(); t.sel = None;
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
        let bytes = vt.paste(text); self.screens.term.wheel = Wheel::default(); self.term_send(bytes); cx.notify();
    }
    fn term_wheel(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let (moved, keys) = self.screens.term.turn(wheel_lines(e));
        if !keys.is_empty() { self.screens.term.sel = None; self.term_send(keys); cx.notify(); }
        if moved { cx.notify(); }
    }
    /// Copy an inline terminal card's screen and scrollback text to the clipboard.
    fn card_copy(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(cv) = self.screens.term.card(key) else { return };
        let text = card_text(cv.vt);
        if !text.is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(text)); }
    }
    /// The wheel over an expanded inline terminal card: the panel's rules.
    fn card_wheel(&mut self, key: &str, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let (moved, keys) = self.screens.term.card_turn(key, wheel_lines(e));
        self.card_input(key, keys);
        if moved { cx.notify(); }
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
        let holds = self.screens.term.card_holds_wheel(&key);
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
            // the thread's list has the wheel before its rows do
            .when(holds, |d| d.occlude())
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

/// The palette and New project are drawn in the thread's column, and the open panel, a later child of the window, lay over them. While it is
/// open they are drawn last (`lift`), but never over what covers the panel too: setup, Settings, the keys sheet and an old home's move.
pub fn lifts(open: bool, covered: bool) -> bool { open && !covered }
/// Whether Esc outside the panel puts it away: not while New project is open, which is drawn over it and has the Esc first.
pub fn esc_hides(data: &serde_json::Value) -> bool { !data["folders"].is_object() }
pub fn lift(up: bool, el: AnyElement) -> AnyElement { if up { gpui::deferred(el).into_any_element() } else { el } }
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
        Some(vt) => (vt.lines(t.wheel.scroll), vt.cursor(), vt.rows(), vt.history(), t.wheel.scroll.min(vt.history()), t.sel, vt.title().to_string()),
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
        Some(vt) => (vt.lines(t.wheel.scroll), vt.cursor(), vt.rows(), vt.history(), t.wheel.scroll.min(vt.history()), t.sel, vt.title().to_string()),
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
    #[test] fn the_palette_is_lifted_only_over_an_open_terminal() {
        assert!(lifts(true, false));
        assert!(!lifts(false, false), "drawn in its place, as before");
        assert!(!lifts(true, true), "setup, Settings and the keys sheet stay on top");
        // both sites use it: the New project page and the palette
        let ui = include_str!("../ui.rs");
        for page in ["screens::projects::view(cx", "screens::palette::view(cx"] {
            assert!(ui.lines().any(|l| l.contains(page) && l.contains("term::lift(over_term")), "{page}");
        }
    }
    #[test] fn esc_closes_new_project_before_the_terminal_under_it() {
        assert!(!esc_hides(&json!({"folders": {"text": "~/", "items": []}})));
        assert!(esc_hides(&json!({"folders": null})) && esc_hides(&json!({})), "New project is closed: the terminal's turn");
        assert!(include_str!("../main.rs").contains("screens::term::esc_hides(&self.data)&&self.term_hide(cx)"));
    }
    #[test] fn streamer_preserves_wide_cells_across_colors() {
        let run = |text: &str, fg| vt::VRun { text: text.into(), fg, bg: 0, bold: false, underline: false };
        let rows = masked_runs(&[run("x=漢", 1), run("字!", 2)], "x=••!");
        assert_eq!(rows[0].text, "x=••");
        assert_eq!(rows[1].text, "••!");
        assert_eq!(rows[1].fg, 2);
    }
    #[test] fn a_terminal_on_another_machine_is_spoken_of_only_to_the_hub_it_was_opened_through() {
        let mut t = Term::new_detached(); assert!(!t.reached(None), "none is open");
        t.remote = Some("p".into()); assert!(t.reached(None)); assert!(!t.reached(Some("home:1")), "the home hub stands in"); // i18n-ok: test
        t.remote_via = Some("home:1".into()); assert!(t.reached(Some("home:1")) && !t.reached(None)); // i18n-ok: test
    }
    #[test] fn remote_identity_is_required() {
        for r in [json!({"ok":false}),json!({"ok":true,"key":"local"}),json!({"ok":true,"on":"desk","key":"other~rterm:12"}),json!({"ok":true,"on":"other","key":"desk~rterm:12"})] { assert_eq!(remote_key("desk",&r), None); }
        assert_eq!(remote_key("desk",&json!({"ok":true,"on":"desk","key":"desk~rterm:12"})),Some("desk~rterm:12"));
    }
    use core::prelude::v1::test;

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
    #[test] fn the_wheel_moves_the_history_by_whole_lines_and_keeps_the_rest() {
        let mut vt = Vt::new(80, 4); for i in 0..40 { vt.feed(format!("line {i}\r\n").as_bytes()); }
        let end = vt.history();
        let turned = |vt: &Vt, turns: &[f32]| { let mut w = Wheel::default(); for t in turns { assert!(w.turn(vt, true, (*t, 1.)).1.is_empty(), "the shell gets no keys"); } w.scroll };
        assert_eq!(Wheel::default().turn(&vt, true, (3., 3.)), (true, vec![])); let mut w = Wheel::default(); w.turn(&vt, true, (3., 3.)); assert_eq!(w.scroll, 9, "a mouse wheel's step on Linux: gpui's 3 lines, three times"); assert_eq!(turned(&vt, &[9., 9., -9.]), 9);
        assert_eq!(turned(&vt, &[0.2; 20]), 4, "a slow touchpad"); assert_eq!(turned(&vt, &[1.4; 20]), 28);
        assert_eq!(turned(&vt, &[3., 0.9, -0.2, -0.9]), 2, "another direction starts anew");
        assert_eq!(turned(&vt, &[-0.9, 0.2, 0.9]), 1, "nothing is owed at the live screen");
        assert_eq!(turned(&vt, &[1000., 0.9, -1.]), end - 1, "nor at the top");
    }
    #[test] fn the_wheel_is_arrow_keys_in_a_full_screen_program() {
        let mut vt = Vt::new(80, 4); for i in 0..40 { vt.feed(format!("line {i}\r\n").as_bytes()); }
        let mut w = Wheel::default(); w.turn(&vt, true, (3., 3.));
        vt.feed(b"\x1b[?1049h");
        assert_eq!(w.turn(&vt, true, (3., 3.)), (true, b"\x1b[A".repeat(3)), "back to the program's screen, and only the system's 3 lines"); assert_eq!(w.scroll, 0);
        vt.feed(b"\x1b[?1h"); assert_eq!(w.turn(&vt, true, (-2., 3.)), (false, b"\x1bOB".repeat(2)), "application keys");
        let keys: Vec<u8> = (0..20).flat_map(|_| w.turn(&vt, true, (-0.2, 3.)).1).collect(); assert_eq!(keys, b"\x1bOB".repeat(4));
        assert_eq!(w.turn(&vt, true, (500., 3.)).1.len(), 4 * 3, "a screenful at most");
        assert_eq!(w.turn(&vt, false, (3., 3.)), (true, vec![]), "a program that takes no keys gets none");
        vt.feed(b"\x1b[?1049l"); assert_eq!(Wheel::default().turn(&vt, true, (3., 3.)), (true, vec![]), "the program ended: the history again");
    }
    #[test] fn the_wheel_sends_keys_only_to_a_program_that_runs_on_a_machine_that_is_there() {
        let mut t = Term { size: (20, 4), ..Term::new_detached() };
        t.ensure("t1"); t.key = "t1".into(); t.open = true;
        t.frame("t1", Some(9), b"\x1b[?1049h", None, None);
        assert_eq!(t.turn((1., 3.)).1, b"\x1b[A"); t.card_focused = Some("t1".into()); assert_eq!(t.card_turn("t1", (1., 3.)).1, b"\x1b[A", "a card by the same rule");
        (t.remote, t.remote_ready) = (Some("desk".into()), false); assert_eq!(t.turn((1., 3.)).1, b"", "the machine is away");
        t.remote_ready = true; assert_eq!(t.turn((1., 3.)).1, b"\x1b[A");
        t.frame("t1", None, b"", None, Some("exited 0")); assert_eq!((t.turn((1., 3.)).1, t.card_turn("t1", (1., 3.)).1), (vec![], vec![]), "it ended");
    }
    #[test] fn the_wheel_past_a_card_without_the_keyboard_is_the_threads() {
        let mut t = Term { size: (20, 4), ..Term::new_detached() };
        t.ensure("c"); t.card_toggle("c");
        t.frame("c", Some(9), &b"line\r\n".repeat(20), None, None);
        assert_eq!(t.card_turn("c", (1., 3.)), (true, vec![]), "a shell's history, as before"); assert_eq!(t.card("c").unwrap().scroll, 3); assert!(!t.card_holds_wheel("c"));
        t.frame("c", Some(9), b"\x1b[?1049h", None, None);
        assert_eq!(t.card_turn("c", (1., 3.)), (true, vec![]), "the program's screen again"); assert_eq!(t.card("c").unwrap().scroll, 0);
        assert_eq!(t.card_turn("c", (5., 3.)), (false, vec![]), "no keys, no history over it"); assert!(!t.card_holds_wheel("c"), "the thread scrolls");
        t.card_focused = Some("other".into()); assert_eq!(t.card_turn("c", (5., 3.)), (false, vec![]));
        t.card_focused = Some("c".into()); assert_eq!(t.card_turn("c", (2., 3.)), (false, b"\x1b[A".repeat(2))); assert!(t.card_holds_wheel("c"));
        t.frame("c", Some(9), b"\x1b[?1049l", None, None); assert!(!t.card_holds_wheel("c"), "it ended");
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
    /// The hub's own snapshots (test/mobile/term_snapshot_cases.json, written by native/host/src/term/tests.rs) through the window's frames.
    #[test] fn every_snapshot_of_the_hub_gives_its_screen_and_its_older_lines_once() {
        use serde_json::Value;
        let cases: Value = serde_json::from_str(include_str!("../../../../test/mobile/term_snapshot_cases.json")).unwrap(); assert!(cases.as_array().unwrap().len() >= 12);
        for case in cases.as_array().unwrap() {
            let mut t = Term { size: (80, 24), ..Term::new_detached() }; assert!(t.ensure("t1")); t.key = "t1".into(); t.open = true;
            for step in case["steps"].as_array().unwrap() {
                for f in step["frames"].as_array().unwrap() {
                    let b = STANDARD.decode(f["b"].as_str().unwrap()).unwrap();
                    t.frame("t1", None, &b, f["reset"].as_array().map(|r| (r[0].as_u64().unwrap() as usize, r[1].as_u64().unwrap() as usize)), None);
                }
                let (v, want, name) = (t.vt().unwrap(), &step["want"], format!("{} / {}", case["name"], step["after"]));
                let look = |l: vt::VLine| Value::from(l.runs.iter().map(|r| json!([r.text, r.fg, r.bg, r.bold as u8 + 2 * r.underline as u8])).collect::<Vec<_>>());
                let older: Vec<vt::VLine> = (1..=v.history()).rev().map(|n| v.lines(n).remove(0)).collect(); let c = v.cursor();
                assert_eq!(json!([v.alt(), [v.cols(), v.rows()], [c.x, c.y, c.visible as u8]]), json!([want["alt"], want["size"], want["cursor"]]), "{name}");
                assert_eq!(Value::from(v.lines(0).into_iter().map(look).collect::<Vec<_>>()), want["screen"], "{name}");
                assert_eq!(json!(older.iter().map(|l| l.runs.iter().map(|r| r.text.as_str()).collect::<String>()).collect::<Vec<_>>()), want["older"], "{name}");
                if want.get("olderLook").is_some() { assert_eq!(Value::from(older.into_iter().map(look).collect::<Vec<_>>()), want["olderLook"], "{name}") }
            }
        }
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
    /// Screens of every kind of text, in a scrollback that is empty, short and at its limit: a copy is what it was row by row.
    #[test] fn a_copy_is_the_text_of_its_rows_and_builds_each_screen_once() {
        let by_row = |vt: &Vt, s: &Sel| {
            let ((r0, c0), (r1, c1)) = s.span();
            (r0..=r1).map(|r| {
                let (from, to) = (if r == r0 { c0 } else { 0 }, if r == r1 { c1 + 1 } else { usize::MAX });
                row_text(vt, r).chars().skip(from).take(to.saturating_sub(from)).collect::<String>().trim_end().to_string()
            }).collect::<Vec<_>>().join("\n")
        };
        for (cols, rows, lines) in [(20, 3, 0), (20, 3, 2), (20, 6, 9), (33, 7, 60), (80, 24, 500), (30, 5, 2600)] {
            let mut vt = Vt::new(cols, rows);
            for i in 0..lines {
                vt.feed(match i % 7 {
                    0 => format!("line {i} that is longer than the screen is wide, so it wraps once or more\r\n"),
                    1 => format!("日本語 {i} 漢字の行です。もう一つ広い文字の長い行\r\n"),
                    2 => format!("  {i} blanks after   \t   \r\n"),
                    3 => "\r\n".into(),
                    4 => format!("\x1b[31mred {i}\x1b[0m plain \x1b[1;44mbold\x1b[0m    \r\n"),
                    5 => format!("e\u{301} 👩‍🔧 {i} \u{a0}\r\n"),
                    _ => format!("{i}\r\n"),
                }.as_bytes());
            }
            vt.feed(b"$ last");
            let (hist, high) = (vt.history(), vt.rows());
            let all = hist + high;
            if lines == 2600 { let before = hist; vt.feed(b"\r\nmore\r\nmore"); assert_eq!(vt.history(), before, "the scrollback is at its limit") }
            let whole: Vec<String> = (0..all + 3).map(|r| row_text(&vt, r)).collect();
            assert_eq!(row_texts(&vt, 0..all + 3), whole);
            let mut card: Vec<&str> = whole.iter().map(|t| t.trim_end()).collect();
            while card.last().is_some_and(|l| l.is_empty()) { card.pop(); }
            assert_eq!(card_text(&vt), card.join("\n"));
            for (from, to) in [(0, 0), (0, all - 1), (all - 1, all - 1), (hist.saturating_sub(1), hist), (all / 3, all / 2), (hist.saturating_sub(high), hist), (all - 1, all + 2), (all + 1, all + 2)] {
                for (c0, c1) in [(0, 0), (3, 1), (1, cols as usize - 1), (cols as usize - 1, 4)] {
                    let s = Sel { a: (from, c0), b: (to, c1) };
                    assert_eq!(selected_text(&vt, &s), by_row(&vt, &s), "{cols}x{rows}, {s:?}");
                    let up = Sel { a: s.b, b: s.a };
                    assert_eq!(selected_text(&vt, &up), by_row(&vt, &up), "{cols}x{rows}, {up:?}");
                }
            }
            let mut built = 0;
            row_texts_from(hist, high, 0..all, |scroll| { built += 1; vt.lines(scroll) });
            assert_eq!(built, all.div_ceil(high), "screens built for {all} rows, {high} at a time");
        }
    }
}
