//! The real KiCad editors in the viewer pane (docs/embedded-editors.md): the hub runs the project's GUI KiCad (kicad/embed.rs) and publishes
//! info `editor.kicad.<digest>`; this page makes a container window in the client's window (native_child.rs), tells the hub to attach KiCad to
//! it (`editor.kicad.attach`), and after every frame gpui draws puts the container over the pane with the rail's editor (Board: PCB,
//! Schematic: SCH, 3D: PCB_3D) mapped in it and the others unmapped, cutting holes where gpui drew something over the pane (the palette, a menu).
//! Stock KiCad on Linux makes its frames as top-levels: a tick adopts them into the container (the fork's `--embedded` makes them there).
//! On Windows, only the fork is embedded (`WS_CHILD` under the container HWND); stock mode explains that Backplane KiCad is needed.
use super::kicad_lifecycle::{self as lc, LifecycleInput, PaneLifecycleMachine};
use super::native_child as nc;
use crate::{hub::Command, screens::settings::Secret};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// The client window's native handle (X11 XID or Win32 HWND; None elsewhere).
pub(super) fn top_of(window: &Window) -> Option<u64> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle as R};
    HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw()).and_then(|h| match h {
        R::Xcb(x) => Some(x.window.get() as u64),
        R::Xlib(x) => Some(x.window as u64),
        R::Win32(w) => Some(w.hwnd.get() as usize as u64),
        // macOS: the window's number (CGWindowID), what KiCad orders its frames above (native_child_mac.rs)
        #[cfg(target_os = "macos")]
        R::AppKit(a) => nc::window_number(a.ns_view.as_ptr()),
        _ => None,
    })
}

/// A library editor KiCad is opening (the hub's `opening`, only while KiCad is ready): its kind, since when (epoch ms), and whether it was
/// said not to have opened (no sign of work from KiCad for 30 s).
pub fn opening_of(info: &Value) -> Option<(String, u64, bool)> {
    let o = &info["opening"];
    Some((o["kind"].as_str()?.to_string(), o["since_ms"].as_u64().unwrap_or(0), o["failed"].as_bool().unwrap_or(false)))
}
/// Whether the opening is drawn now: the hub publishes it unsaid while KiCad is unresponsive (still there for the person's choice).
pub fn opening_said(info: &Value) -> bool { info["opening"]["said"].as_bool().unwrap_or(true) }
/// How long an opening goes unsaid: a quick open (macOS ~0.14 s, a warm second Ctrl+E) never flashes the strip.
pub const OPENING_DWELL_MS: u64 = 400;
/// What the strip does with library editor `kind`'s tab and its text, `ms` after its opening began (`failed`: KiCad said nothing for 30 s),
/// `at` the tab on show. Pure.
#[derive(Debug, PartialEq, Eq)]
pub enum OpeningTab { Normal, Hidden, Placeholder }
pub fn opening_tab(kind: &str, at: &str, opening: Option<&(String, u64, bool)>, now_ms: u64) -> OpeningTab {
    match opening {
        Some((k, since, false)) if k == kind && at != kind => if now_ms.saturating_sub(*since) < OPENING_DWELL_MS { OpeningTab::Hidden } else { OpeningTab::Placeholder },
        _ => OpeningTab::Normal,
    }
}
/// The editor tabs: (kind, label). Board, Schematic and 3D always; the symbol and footprint editors once KiCad has them (or the person asks).
pub const TABS: &[(&str, &str)] = &[("PCB", "Board"), ("SCH", "Schematic"), ("PCB_3D", "3D"), ("SYMBOL_EDITOR", "Symbols"), ("FOOTPRINT_EDITOR", "Footprints"), ("GERBVIEW", "Gerbers"), ("SIMULATOR", "Simulation"), ("EM_SIMULATOR", "openEMS")]; // i18n-ok: wire kinds; labels go through trs
/// The editor tab kinds shown on the pane's strip: Board, Schematic and 3D always;
/// Symbols, Footprints, Gerbers, Simulation and openEMS once KiCad has them (`have`) or while shown (`at`).
pub fn strip_tabs(at: &str, have: &[String]) -> Vec<&'static str> {
    TABS.iter().filter_map(|(kind, _)| {
        let extra = matches!(*kind, "SYMBOL_EDITOR" | "FOOTPRINT_EDITOR" | "GERBVIEW" | "SIMULATOR" | "EM_SIMULATOR"); // i18n-ok: wire frame kind enum names
        (!extra || have.iter().any(|h| h == kind) || at == *kind).then_some(*kind)
    }).collect()
}
/// The tab Ctrl+Tab (`step > 0`) or Ctrl+Shift+Tab (`step < 0`) goes to from `at`, round `shown`.
/// Boundaries: an empty `shown` falls back to `TABS[0]`; a single-tab `shown` stays on that tab;
/// when `at` is not in `shown`, steps from `at`'s position in `TABS` to the nearest shown tab in
/// `step`'s direction (or `shown[0]` / `shown.last()` if `at` is unknown).
pub fn next_tab(at: &str, step: i32, shown: &[&'static str]) -> &'static str {
    if shown.is_empty() { return TABS[0].0 }
    if shown.len() == 1 { return shown[0] }
    if let Some(i) = shown.iter().position(|k| *k == at) {
        return shown[(i as i32 + step).rem_euclid(shown.len() as i32) as usize];
    }
    if let Some(t_idx) = TABS.iter().position(|(k, _)| *k == at) {
        let n = TABS.len() as i32;
        let dir = if step >= 0 { 1 } else { -1 };
        for d in 1..=TABS.len() as i32 {
            let cand = TABS[(t_idx as i32 + dir * d).rem_euclid(n) as usize].0;
            if shown.contains(&cand) { return cand; }
        }
    }
    if step >= 0 { shown[0] } else { shown[shown.len() - 1] }
}

/// Ctrl+Tab's next tab round `shown` (the kinds on the strip), skipping simulators until opened explicitly.
pub fn next_open_tab(at: &str, step: i32, shown: &[&'static str], have: &[String]) -> &'static str {
    let mut to = next_tab(at, step, shown);
    let mut left = shown.len();
    while matches!(to, SIM | "EM_SIMULATOR") && !have.iter().any(|h| h == to) { // i18n-ok: wire frame kind
        if left == 0 { return TABS[0].0 }
        to = next_tab(to, step, shown);
        left -= 1;
    }
    to
}
/// The wanted frame kind to publish on `PaneTab`: `Some(now)` only when the pane's wanted frame changed.
pub fn tab_change<'a>(was: &str, now: &'a str) -> Option<&'a str> { (now != was).then_some(now) }
/// Reaction to `PaneTab`: repaint only (never call back into `show_kind` or send a hub RPC).
/// Both `kicad_edit`'s subscription and the no-feedback unit test call this function.
fn on_pane_tab(notify: impl FnOnce()) { notify(); }
/// Who chose what the pane shows. A frame (`show_kind_as`): the person (a tab, a key, the rail) or the hub for an agent (an agent's
/// viewer_show). The pane itself (`kicad_attach`): the person asked for the editor (Edit, Open in KiCad, Try again, a context menu's or
/// the boards menu's Edit), or Backplane showed it by itself (the rail's design mode, a thread opened on its Board page): an automatic
/// pane is shown without focus, never `want_keys`, never KiCad made the active app; the person's first act on it (a click in it, a tab,
/// Edit) hands the keys over as on any pane, and makes it Deliberate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShowBy { Deliberate, Automatic }
impl ShowBy {
    /// Whether the show hands KiCad the keyboard: only the person's; an agent's never takes it from the composer.
    pub fn takes_keys(self) -> bool { self == ShowBy::Deliberate }
}
/// How long after its last ask the pane asks the hub again to show a placed frame that stays hidden (the "stayed unmapped" check),
/// `asked` asks in: 1 s, 2 s, 4 s, then every 10 s for as long as it lasts. A KiCad that keeps it hidden is not asked every second, and a
/// frame it would show still comes back: never given up. The count starts over when the frame is seen on show, for another frame, on
/// the person's act in the pane (`chose`) and when the frame set changes. Pure.
/// Whether a pane that holds a container is not in it: no live KiCad session for the project (a refused or failed start: "KiCad was not
/// found", and the install the person then ran), or one started in no container (a restart with no container: bp.13.3's first install,
/// KiCad in a window of its own and the pane on "Starting KiCad..." for ever), or in another container that no other client's pane holds
/// (`runtime.holderCid`, the client cid whose window holds it: a KiCad another window holds is never taken). Such a pane attaches again,
/// through the attach every open takes (`Backplane::kicad_adrift`); asking for a show cannot bring a frame into it. `me`: this client's
/// cid. Pure.
pub fn adrift(container: Option<u64>, info: &Value, me: &str) -> bool {
    let Some(c) = container.filter(|c| *c > 0) else { return false };
    let live = matches!(info["state"].as_str(), Some("starting" | "ready" | "unresponsive"));
    if !live { return true }
    match info["container"].as_u64() {
        None => false,
        Some(k) if k == c => false,
        Some(0) => true,
        // in another container: only if no other client's pane holds it
        Some(_) => info["runtime"]["holderCid"].as_str().map_or(true, |h| h.is_empty() || h == me),
    }
}
/// What attaches an adrift pane again: the person's Install finishing (`kicad_update::reopen`, after their press) or the pane's own safety
/// net (a KiCad started outside it, found in `tick`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdriftRoad { InstallReopen, SafetyNet }
/// Who gets the keyboard when an adrift pane is attached again. The keyboard moves only on the person's own act: their Install press (the
/// update row's), and only if they are still there for it: the pane's project still on screen (`on_screen`) and nothing done in Backplane
/// since the press (`turned`: a click, a key, an overlay). Everything else is Automatic, KiCad shows and the keys stay where they are: the
/// safety net (an agent's restart, a stray KiCad pulled in), even on the person's own Edit pane; an Install pressed in Settings (closing
/// Settings is a click); an Install the person turned away from. Their next click or Edit hands in. Pure.
pub fn reattach_why(road: AdriftRoad, on_screen: bool, turned: bool) -> ShowBy {
    if road == AdriftRoad::InstallReopen && on_screen && !turned { ShowBy::Deliberate } else { ShowBy::Automatic }
}
pub fn remount_wait(asked: u32) -> std::time::Duration {
    std::time::Duration::from_millis(match asked { 0 | 1 => 1000, 2 => 2000, 3 => 4000, _ => 10_000 })
}
/// The sequence numbers of this app's shows and of the person's tab choices, one counter for every pane of the process (a pane built
/// again keeps counting, so an older pane's show is never taken for a newer one's): sent with each `editor.kicad.show` as `seq`, and the
/// hub publishes the one that set KiCad's active frame with it (`active_by`).
static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn next_seq() -> u64 { SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 }
/// What the pane does with a change of KiCad's active frame to `act` (the hub's info), given the show it waits for (`pending`, cleared
/// when this is it), who made the change (the hub's `active_by`), this app's cid and the sequence number of the person's last tab choice
/// in this pane (`chosen_at`). Pure.
#[derive(Debug, PartialEq)]
pub enum Echo {
    /// the show the pane waits for came: the wait ends (the tab is that kind already)
    Pending,
    /// another kind while the pane waits for its own show: not followed (#1389)
    Waiting,
    /// a show of this app's the person chose past (they chose a tab after it was sent, refused or not): not followed
    ChosenPast,
    /// KiCad's own switch, an agent's, another window's, or our show with no choice of the person's since: followed
    Follow,
}
pub fn on_active(pending: &mut Option<String>, act: &str, by: &Value, me: &str, chosen_at: u64) -> Echo {
    if pending.as_deref() == Some(act) { *pending = None; return Echo::Pending }
    if pending.is_some() { return Echo::Waiting }
    let ours = !me.is_empty() && by["cid"].as_str() == Some(me);
    match by["seq"].as_u64() { Some(n) if ours && n < chosen_at => Echo::ChosenPast, _ => Echo::Follow }
}
/// Whether the hub says KiCad has `kind` hidden in wx: neither `realized` (wx's IsShown, bp.9) nor `shown` (IsShown AND natively mapped:
/// false for every frame the client has unmapped, so on its own it would send every local switch through the hub), or no such frame
/// listed (stale or missing info counts as hidden). A native map of a wx-hidden frame can be withdrawn again by GTK, so a local switch
/// to such a frame asks KiCad to show it too (one show too many costs nothing; one too few was the Board->Schematic bounce). Since the
/// hub no longer hides frames in Linux local-map mode (embed.rs `hides_others`), a frame is wx-hidden there only by a hub from before
/// that, Windows (not a local switch) or KiCad itself. Pure.
/// Asked only of a hub from before #1522 (its info has no `active_by`) or info with no frames at all: on a current hub it never fired
/// (embed_window x14 and the one-frame row on main 01757e6a6b, Nov 21: 0 such shows), and each one made a local tab switch a round trip.
pub fn kicad_hides(info: &Value, kind: &str) -> bool {
    let frames = &info["frames"];
    if !frames.is_array() { return true }
    if info.get("active_by").is_some() { return false }
    !frames.as_array().is_some_and(|a| a.iter().any(|f| f["kind"].as_str() == Some(kind) && (f["realized"] == true || f["shown"] == true)))
}
/// #1389: the show the pane waits for after asking the hub for `kind`: none when the hub's active frame is that already (its answer
/// changes nothing, so nothing would clear the wait, and the next change of the hub's frame, KiCad's own editor request, was then not
/// followed). Pure.
pub fn pending_for(hub_active: Option<&str>, kind: &str) -> Option<String> { (hub_active != Some(kind)).then(|| kind.to_string()) }
/// #1389: whether a KiCad window that took the foreground is one of KiCad's library editors in this session (its frames as the hub lists
/// them, kind `SYMBOL_EDITOR` / `FOOTPRINT_EDITOR`): KiCad opening the editor the person asked for (Ctrl+E), never a stray. The F5
/// guard's own case, a pre-warmed hidden Schematic or Board frame, is not one. Pure.
pub fn library_editor(info: &Value, window: u64) -> bool {
    info["frames"].as_array().into_iter().flatten().any(|f| f["xid"].as_u64() == Some(window) && matches!(f["kind"].as_str(), Some("SYMBOL_EDITOR" | "FOOTPRINT_EDITOR"))) // i18n-ok: wire frame kind enum names
}
/// The hub offers KiCad's Simulator frame only with `sim-frame`, `sim-run` and `sim-safe-deck`.
pub const SIM: &str = "SIMULATOR"; // i18n-ok: wire frame kind
/// The frame the rail's Simulation entry opens, from the hub's viewer (`simFrame`: its KiCad embeds the Simulator and the project has a
/// schematic), where this window can hold KiCad; None: no entry.
pub fn rail_simulation(viewer: &Value, local: bool) -> Option<String> {
    viewer["simFrame"].as_str().filter(|f| local && !f.is_empty()).map(str::to_string)
}
/// Wire theme string (`"light"` or `"dark"`) sent to `editor.kicad.attach`, `editor.kicad.warm`, and `editor.kicad.theme`.
pub fn theme_mode_str(light: bool) -> &'static str { if light { "light" } else { "dark" } }
/// Whether the pane must push its theme to the hub: either the active theme polarity changed,
/// or no theme RPC has been sent yet (including initial Dark mode, where `pane_light == false`).
pub fn theme_sync_needed(pane_light: bool, target_light: bool, theme_sent: bool) -> bool {
    pane_light != target_light || !theme_sent
}
/// Whether a hub session info update marks KiCad newly ready (initial launch or restart / new pid)
/// so the pane should re-send `editor.kicad.theme`.
pub fn should_sync_theme_on_info(prev: &Value, next: &Value) -> bool {
    next["state"] == "ready" && (prev["state"] != "ready" || next["pid"] != prev["pid"])
}
/// Whether an `editor.kicad.theme` RPC should be sent for `(pid, light)` given the last sent pair.
/// Avoids duplicate sends for the same running KiCad process and polarity while always sending on
/// unknown pid (`0`), restart (new pid), or polarity change.
pub fn should_send_theme_rpc(last_sent: Option<(u64, bool)>, pid: u64, light: bool) -> bool {
    pid == 0 || last_sent != Some((pid, light))
}

/// The hub's frame kind for a rail page.
/// An editor.kicad.prewarm reply that builds nothing: refused (not ok), `prewarming: []`, or (a hub before 676b72333)
/// `prewarmed: []` with no `prewarming`. `prewarming: true` (an older hub's memory refusal) cannot be told apart: kept.
pub fn prewarm_builds_nothing(reply: &Value) -> bool {
    if reply["ok"] != true { return true }
    match reply.get("prewarming") {
        Some(v) => v.as_array().is_some_and(|a| a.is_empty()),
        None => reply["prewarmed"].as_array().is_some_and(|a| a.is_empty()),
    }
}
pub fn frame_for(open: &str) -> &'static str { match open { "schematic" => "SCH", "3d" => "PCB_3D", _ => "PCB" } } // i18n-ok: wire frame kind enum names
/// The KiCad frame a rail page puts in the pane: Board, Schematic and 3D have one; every other page (Files, Diff, Review, Browser, Mech,
/// Split, Gerbers) has none, so a press on it leaves KiCad alone. (0.17.0 QA: a Files press went through `frame_for`'s default and asked
/// KiCad to show its PCB editor, which mapped over the Files pane when the pane's KiCad belonged to another page.) Pure.
pub fn rail_frame(page: &str) -> Option<&'static str> { matches!(page, "board" | "schematic" | "3d").then(|| frame_for(page)) } // i18n-ok: rail page kinds

pub(super) fn is_abs_path(s: &str) -> bool {
    s.starts_with('/') || s.starts_with('\\')
        || (s.len() >= 3 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' && matches!(s.as_bytes()[2], b'/' | b'\\'))
}

fn norm_path(s: &str) -> String {
    let mut n = s.replace('\\', "/");
    while n.len() > 1 && n.ends_with('/') && !(n.len() == 3 && n.as_bytes()[1] == b':') {
        n.pop();
    }
    if n.len() >= 2 && n.as_bytes()[0].is_ascii_alphabetic() && n.as_bytes()[1] == b':' {
        n.make_ascii_lowercase();
    }
    n
}

/// The project file the hub attaches to, from a viewer key `<kind>|<root>|<file>` (the file relative to the root, or absolute).
pub fn project_of(key: &str) -> Option<String> {
    let mut p = key.splitn(3, '|'); let (_, root, file) = (p.next()?, p.next()?, p.next()?);
    // Gerbers vs board ("gerbercmp\n<set>\n<board>": kicad/gerber) is its set's project
    let file = file.strip_prefix("gerbercmp\n").map_or(file, |r| r.split('\n').next().unwrap_or(r));
    let r = root.trim_end_matches(['/', '\\']);
    if file.is_empty() { return (!r.is_empty()).then(|| r.to_string()) }
    if is_abs_path(file) || r.is_empty() { return Some(file.to_string()) }
    let sep = if r.contains('\\') && !r.contains('/') { '\\' } else { '/' };
    Some(format!("{r}{sep}{file}"))
}

/// The project root directory from a viewer key `<kind>|<root>|<file>`, trimmed of any trailing `/` or `\`.
pub fn root_of(key: &str) -> Option<String> {
    let mut p = key.splitn(3, '|'); let (_, root, _) = (p.next()?, p.next()?, p.next()?);
    let r = root.trim_end_matches(['/', '\\']);
    (!r.is_empty()).then(|| r.to_string())
}

/// Whether `pid` names a far project (`<link>~<project_id>`).
pub fn is_far_project(pid: &str) -> bool {
    pid.split_once('~')
        .is_some_and(|(l, p)| !l.is_empty() && !p.is_empty())
}

/// Extract `(remote_target, remote_root, rel_hint)` when editing a far project (`<link>~<project_id>`).
/// Returns `(pid, remote_root, rel_hint)` where `rel_hint` is the viewer file relative to `remote_root`.
pub fn remote_edit_target(data: &Value, key: &str, pid: &str) -> Option<(String, String, String)> {
    if !is_far_project(pid) {
        return None;
    }
    let remote_root = crate::screens::projects::find(data, pid)
        .and_then(|p| p["root"].as_str())
        .map(|r| r.trim_end_matches(['/', '\\']).to_string())
        .unwrap_or_default();
    let rel_hint = project_of(key)
        .map(|file| {
            let nf = norm_path(&file);
            let nr = norm_path(&remote_root);
            let rel = if !nr.is_empty() && nf.starts_with(&format!("{nr}/")) {
                file[remote_root.len()..].trim_start_matches(['/', '\\']).replace('\\', "/")
            } else {
                String::new()
            };
            if rel.is_empty()
                || rel.starts_with('/')
                || rel.contains('\0')
                || rel.split('/').any(|s| s.is_empty() || s == "." || s == "..")
            {
                String::new()
            } else {
                rel
            }
        })
        .unwrap_or_default();
    Some((pid.to_string(), remote_root, rel_hint))
}

/// The `(project, root)` to attach KiCad to: the viewer key's own path when the hub's picture has arrived, else the sidebar project's `root`
/// (an optimistic rail press draws `Edit` before the hub's `viewer.key` round-trip completes).
pub fn edit_target(data: &Value, key: &str, pid: &str) -> Option<(String, String)> {
    if let Some((target, root, _)) = remote_edit_target(data, key, pid) {
        return Some((target, root));
    }
    if let Some(project) = project_of(key) {
        return Some((project, root_of(key).unwrap_or_default()));
    }
    let root = crate::screens::projects::find(data, pid)
        .and_then(|p| p["root"].as_str())
        .map(|r| r.trim_end_matches(['/', '\\']))
        .filter(|r| !r.is_empty())?;
    Some((root.to_string(), root.to_string()))
}

/// What a shown thread asks warm: the KiCad file the viewer shows (Edit's own target), else its folder (a viewer on a STEP or a page of
/// another kind leaves the folder's choice to the hub, as before).
pub fn warm_target(project: String, root: String) -> String {
    let kicad = [".kicad_pcb", ".kicad_sch", ".kicad_pro"].iter().any(|x| project.ends_with(x));
    if kicad || root.is_empty() { project } else { root }
}

/// Whether a re-place needs no geometry: a frame to show at exactly the rect where the last placement in this container showed one
/// (`prev`: that placement's rect and frame; one that showed none left the container unmapped, and a full placement maps it). The
/// pane's re-places after a tab switch, the frames poll and the hub's echo of the switch are such.
pub fn no_geometry(prev: Option<(Option<nc::R>, Option<u64>)>, at: Option<nc::R>, show: Option<u64>) -> bool {
    matches!((prev, at, show), (Some((Some(p), Some(_))), Some(a), Some(_)) if p == a)
}
/// Whether the pre-warm may start by itself on an idle pane (2 s after the first editor is placed, with no new placement): everywhere but
/// Windows, and there only on a runtime whose pre-warm never takes the keyboard from the shown editor (`prewarm-keeps-focus`).
pub fn idle_prewarm(windows: bool, keeps_focus: bool) -> bool { !windows || keeps_focus }

/// One idle wakeup per KiCad process. A hidden pane may receive the wakeup
/// without drawing an editor. Its next visible frame can still send the request.
#[derive(Default)]
struct Prewarm {
    pid: Option<u64>,
    placed: Option<std::time::Instant>,
    woke: bool,
    sent: bool,
}
impl Prewarm {
    // A partial snapshot can omit the PID while the same editor is alive.
    fn observe(&mut self, pid: Option<u64>) {
        if pid.is_some() && pid != self.pid {
            *self = Self { pid, ..Self::default() };
        }
    }
    fn due(&self, now: std::time::Instant) -> bool {
        !self.sent && self.placed.is_some_and(|t| now.duration_since(t).as_secs() >= 2)
    }
    fn wake(&mut self, now: std::time::Instant) -> bool {
        if self.woke || !self.due(now) { return false }
        self.woke = true;
        true
    }
    fn place(&mut self, pid: u64, now: std::time::Instant) -> bool {
        // The initial snapshot of a reused container can bypass set_info.
        self.observe(Some(pid));
        self.placed.get_or_insert(now);
        if !self.due(now) { return false }
        self.sent = true;
        true
    }
}

/// Path without any file extension on its final segment (dots in parent folder names are preserved).
pub fn path_stem(s: &str) -> &str {
    let s = s.trim_end_matches(['/', '\\']);
    let base_at = s.rfind(['/', '\\']).map_or(0, |i| i + 1);
    match s[base_at..].rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => &s[..base_at + stem.len()],
        _ => s,
    }
}

/// A worktree path's main-checkout equivalent (`<main>/.backplane/worktrees/<name>/<rest>` is `<main>/<rest>`), compared normalised: the
/// hub's kicad/canonical.rs `main_of`. Anything else as it is.
fn main_of(p: &str) -> String {
    let n = norm_path(p);
    match n.find("/.backplane/worktrees/") {
        Some(i) => { let after = &n[i + "/.backplane/worktrees/".len()..]; match after.split_once('/') { Some((_, rest)) if !rest.is_empty() => format!("{}/{rest}", &n[..i]), _ => n[..i].to_string() } }
        None => n,
    }
}
/// Whether a pane's root and the viewer's are one design's: the same folder however it is spelled, or a thread's worktree and the main
/// checkout its hardware project's design is shown from (the hub's design_root). Windows QA F2 (0.17): KiCad opened from the worktree's
/// board, the project became hardware, the page moved to the main checkout, and the pane left as if the person had gone to another thread.
pub fn same_design_root(pane_root: &str, viewer_root: &str) -> bool {
    norm_path(pane_root) == norm_path(viewer_root) || main_of(pane_root) == norm_path(viewer_root)
}

/// Whether a pane opened for `(pane_proj, pane_root, pane_pid)` belongs to the viewer showing `(viewer_key, cur_pid)`.
pub fn belongs_to(pane_proj: &str, pane_root: &str, pane_pid: &str, viewer_key: &str, cur_pid: &str) -> bool {
    if is_far_project(pane_pid) || is_far_project(cur_pid) {
        if !pane_pid.is_empty() && !cur_pid.is_empty() {
            return pane_pid == cur_pid;
        }
    }
    if let Some(vr) = root_of(viewer_key) {
        if !pane_root.is_empty() { return same_design_root(pane_root, &vr) }
    }
    if let Some(vp) = project_of(viewer_key) {
        let nr = norm_path(pane_root);
        let nvp = norm_path(&vp);
        if norm_path(path_stem(pane_proj)) == norm_path(path_stem(&vp))
            || (!nr.is_empty() && nvp.starts_with(&format!("{nr}/")))
        {
            return true;
        }
    }
    !pane_pid.is_empty() && pane_pid == cur_pid
}

/// The window to show for `want` among the container's frames, preferring the hub's own list (fork mode: kinds it knows) over titles.
/// In fork mode, wait until `info["frames"]` lists the window as shown so a half-opened frame parked in `holder` during `ShowFrame` is never mapped early.
pub fn pick(want: &str, info: &Value, frames: &[nc::Frame]) -> Option<u64> { pick_local(want, info, frames, &[]) }
/// `pick`, where `ever` are the fork's frames shown at least once (bp.9's local map: the client maps such a frame itself, no round trip).
pub fn pick_local(want: &str, info: &Value, frames: &[nc::Frame], ever: &[u64]) -> Option<u64> {
    if info["mode"] == "fork" && info["local_map"] == true {
        let x = info["frames"].as_array().into_iter().flatten().find(|f| f["kind"] == want).and_then(|f| f["xid"].as_u64());
        if let Some(x) = x.filter(|x| ever.contains(x) && frames.iter().any(|f| f.window == *x)) { return Some(x) }
    }
    if info["mode"] == "fork" {
        let hub = info["frames"].as_array().into_iter().flatten().find(|f| f["kind"] == want && f["shown"] != false).and_then(|f| f["xid"].as_u64());
        // macOS: KiCad's frames are another process's windows, never children of ours (nc::frames lists none): the hub's word is the list
        if cfg!(target_os = "macos") { return hub }
        return hub.filter(|x| frames.iter().any(|f| f.window == *x));
    }
    let hub = info["frames"].as_array().into_iter().flatten().find(|f| f["kind"] == want).and_then(|f| f["xid"].as_u64());
    hub.filter(|x| frames.iter().any(|f| f.window == *x)).or_else(|| frames.iter().find(|f| f.kind == want).map(|f| f.window))
}

/// Windows: true when KiCad reached `ready` with a shown frame on the hub, yet after 3+ remount attempts GPUI still sees zero child HWNDs
/// in its container (`holder == 0`, `frames.is_empty()`). This happens when `backplane-hub` runs on a different Windows desktop (e.g. a
/// Windows Service, Task Scheduler, or sandboxed terminal) or at a different UIPI privilege level than `backplane-gpui`.
pub fn embed_unattached(info: &Value, have_frame: bool, local_frames_empty: bool, unshown_asks: u32, windows: bool) -> bool {
    if !windows || have_frame || !local_frames_empty || unshown_asks < 3 { return false }
    if info["mode"] != "fork" || info["state"] != "ready" { return false }
    if info["holder"].as_u64().unwrap_or(0) != 0 { return false }
    info["frames"].as_array().is_some_and(|a| !a.is_empty())
}

/// Pure OS-aware status text when the editor is not on show, from the hub's state (`None`: the editor is there).
pub fn waiting_on(info: &Value, have_frame: bool, windows: bool) -> Option<String> {
    if windows && info["mode"] == "stock" {
        return Some(crate::i18n::trs("The embedded editor needs Backplane KiCad."));
    }
    // another live KiCad holds a document this one is about to open: the person answers before it opens (Open anyway / Cancel)
    if let Some(a) = info["lock_ask"].as_object() {
        let g = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        return Some(crate::i18n::tf("gpui.c.kicad.lock.ask", &[("file", g("file").into()), ("holder", g("holder").into())]));
    }
    match info["state"].as_str().unwrap_or("") {
        // the hub has already tried a missed start window once more (embed.rs start_retry); the pane's Try again under this starts it again
        "failed" => Some(format!("{} {}", crate::i18n::trs("KiCad could not start:"), info["reason"].as_str().unwrap_or(""))),
        // KiCad died after it was ready (a crash, a kill): not a failed start; what it means for the person's work, in plain words
        // KiCad kept an autosave (it offers it back, an agent's change in it too) wins; else an agent's change the hub knows was not on disk
        // (it was asked not to save it yet) is said lost
        "closed_unexpectedly" if info["autosaves"].as_array().map_or(true, |a| a.is_empty()) && info["agent_unsaved"].as_array().is_some_and(|a| !a.is_empty()) => Some(crate::i18n::t("gpui.c.kicad.closed.agent")),
        "closed_unexpectedly" => Some(crate::i18n::t(if info["autosaves"].as_array().is_some_and(|a| !a.is_empty()) { "gpui.c.kicad.closed.kept" } else { "gpui.c.kicad.closed.lost" })),
        "unresponsive" => Some(crate::i18n::trs("KiCad is not responding.")),
        "stopped" => Some(crate::i18n::trs("KiCad was closed.")),
        // #1470: the hub is closing this project's KiCad and its process has not ended: the pane attaches again once it has
        // a dialog of KiCad's up the whole exit bound (the hub's `closing_ask`): KiCad waits for the person's answer
        "closing" if info["closing_ask"].as_str().is_some_and(|t| !t.is_empty()) => Some(crate::i18n::tf("gpui.c.kicad.closing.ask", &[("title", info["closing_ask"].as_str().unwrap_or("").to_string().into())])),
        "closing" => Some(crate::i18n::t("gpui.c.kicad.closing")),
        // a start held while the project's previous KiCad ends (the hub's `waits_previous`): said as that, never a start that looks hung;
        // it ends started, or failed with its reason (Try again)
        "starting" if info["waits_previous"] == true => Some(crate::i18n::t("gpui.c.kicad.closing")),
        _ if have_frame => None,
        // KiCad has a dialog of its own open (a notice from loading a file, its own progress): said, not a silent "Starting KiCad…"
        _ if info["dialogs"].as_array().is_some_and(|d| !d.is_empty()) => {
            let title = info["dialogs"].as_array().and_then(|d| d.last()).and_then(Value::as_str).unwrap_or("");
            // KiCad's own question to the person (its offer to recover unsaved work after a crash): said as a question for them
            let key = if title.to_ascii_lowercase().contains("recover") { "gpui.c.kicad.asking" } else { "gpui.c.kicad.dialog" };
            Some(crate::i18n::tf(key, &[("title", title.to_string().into())]))
        }
        // KiCad's check or refill holds the switch (task-gate-reads): said, so the pane does not look dead; the hub sends it when it ends
        // macOS: KiCad's start waits on a system prompt that names Backplane (the hub's mac_prompt_wait): said, so the person looks for it
        // macOS: KiCad's own offer to recover unsaved work is a native alert before its API is up (no dialog event): the hub tells it from
        // the permission prompt by what the project's folder holds (embed.rs mac_wait_reason); said as KiCad's question, with the answers
        "starting" if info["reason"] == "kicad-recover-prompt" => Some(crate::i18n::t("gpui.c.kicad.recover.prompt")),
        "starting" if info["reason"] == "mac-permission-prompt" => Some(crate::i18n::trs("macOS is asking for permission for Backplane: answer the prompt to let KiCad start.")),
        _ if info["task_wait"].as_str().is_some_and(|w| !w.is_empty()) => Some(crate::i18n::tf("gpui.c.kicad.task.wait", &[("what", info["task_wait"].as_str().unwrap_or("").to_string().into())])),
        "starting" => Some(fetching(&info["sync"]).unwrap_or_else(|| starting_words(info))),
        _ => Some(crate::i18n::trs("Starting KiCad…")),
    }
}

/// macOS: how long KiCad's frame may stay behind our window, counted from the first check that found it there (through every re-order
/// that did not hold), before the pane says so and offers Pop out; and how long it must then stay above to count as back.
#[cfg(target_os = "macos")]
pub const KICAD_RAISE_BOUND: std::time::Duration = std::time::Duration::from_secs(2);
#[cfg(target_os = "macos")]
pub const KICAD_RAISE_HELD: std::time::Duration = std::time::Duration::from_secs(1);

/// macOS: what the checks of the real window order have seen since the frame was last known above for good: how many found it behind
/// (each one re-orders), since when, and since when it has been above again.
#[derive(Debug, Default, PartialEq)] pub struct RaiseState { pub tries: u32, pub since: Option<std::time::Instant>, pub above_since: Option<std::time::Instant> }
/// One check of the real window order (pure, for the tests). `Above`: all is well. `Idle`: the frame is not on screen (hidden by KiCad
/// or by us), nothing to order. `Retry(n)`: on screen and not above ours, the n-th time: order again; past KICAD_RAISE_BOUND since the
/// first, `buried` (the pane says so, and the tries go on). `Holding`: above again after a retry, watched until it has stayed there for
/// KICAD_RAISE_HELD: an order that is undone a moment later (by the other side's own ordering) is the same failure, under the same
/// bound, not a new one each time. `Verified(n)`: it stayed, after n tries.
#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq)] pub enum RaiseStep { Above, Idle, Retry(u32), Holding, Verified(u32) }
#[cfg(target_os = "macos")]
pub fn raise_step(above: bool, on_screen: bool, st: &mut RaiseState, buried: &mut bool, now: std::time::Instant) -> RaiseStep {
    if !above && !on_screen { *st = RaiseState::default(); *buried = false; return RaiseStep::Idle }
    if above {
        if st.tries == 0 { *buried = false; return RaiseStep::Above }
        let held = *st.above_since.get_or_insert(now);
        if now.duration_since(held) < KICAD_RAISE_HELD { return RaiseStep::Holding }
        let n = st.tries; *st = RaiseState::default(); *buried = false;
        return RaiseStep::Verified(n)
    }
    st.above_since = None;
    let since = *st.since.get_or_insert(now); st.tries += 1;
    if now.duration_since(since) >= KICAD_RAISE_BOUND { *buried = true; }
    RaiseStep::Retry(st.tries)
}
/// macOS: whose a normal on-screen window is, for the order rule: this pane's own window is `Ours`, the frame on show `Frame`, KiCad's
/// other windows (its dialogs) `Kicad`, our app's other windows `OurOther`, anyone else's `Other`.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq)] pub enum Who { Ours, Frame, Kicad, OurOther, Other }
/// macOS: what may be done about the order, from the window server's list front to back (pure, for the tests). THE RULE: the client
/// orders one window only, its own, and only past its own and its KiCad's windows. It never orders, raises or lowers a window that is
/// not its own, and never moves its own window over or under another app's: with another app's window between ours and the frame (in
/// either direction) the only one who may act is KiCad, on its own frame (`AskKicad`: it puts the frame just above ours).
/// `Above`: the frame is above ours with nothing but KiCad's own windows between. `Idle`: the frame or our window is not on screen.
/// `OursBelow`: the frame is behind ours with only our own and KiCad's windows between: ours goes just below the frame.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq)] pub enum OrderPlan { Above, Idle, OursBelow, AskKicad }
/// Whether a pane's frame is on screen (the Linux focus proxy's condition): the pane in the page, placed somewhere, a frame on show
pub fn pane_shows(in_page: bool, placed: Option<(nc::R, Option<u64>)>) -> bool { in_page && placed.is_some_and(|(_, show)| show.is_some()) }

/// The on-screen key moving to `key`: the old one to take back (when it differs) and the key now held
pub fn screen_rekey(old: Option<(u64, u64)>, key: (u64, u64)) -> (Option<(u64, u64)>, (u64, u64)) { (old.filter(|k| *k != key), key) }

/// macOS: whether KiCad's frame is to be on show over the pane, from the state alone (never our window's activity or focus): an editor
/// wanted (`show`), our window seen (`host_visible`), and the pane's hitbox drawn this frame. A frame with no hitbox (our window inactive
/// while KiCad has the keyboard draws such frames, d563d8a5ab) keeps a frame on show while the page still holds the editor (`in_page`) or
/// KiCad has a dialog open (hiding its frame would strand the modal); the page no longer holding it (the viewer closed by X, rail, key
/// or the hub; another thread; Files, Mech, Browser, Gerbers; a Diff over it) hides it (#1199). Shown again only once the hitbox is
/// drawn: there is a rect to show it at. `covered`: a screen of Backplane's drawn over the whole pane (Settings, the palette, the
/// lightbox, Improvements: `covers_pane`): macOS cannot cut holes in KiCad's frame, which would stay above it, so it is hidden too.
#[cfg(target_os = "macos")]
pub fn mac_shown(show: bool, host_visible: bool, hitbox: bool, in_page: bool, covered: bool, dialog: bool, was_visible: bool) -> bool {
    show && host_visible && (in_page || (dialog && was_visible)) && (!covered || (dialog && was_visible)) && (hitbox || (was_visible && (in_page || dialog)))
}
/// macOS: how long after the last push of a burst it is sent once more (`mac_watch`, KicadPane::mac_settle). Why: with bp.13.1 KiCad's
/// frame ended off the last rect pushed (e2e-macos 44255662838: 496x524 visible, then 496x500, the frame kept 496x524) or never shown
/// (44274808579 return 3, this send off). The hub sends each SetHostGeometry on KiCad's main API socket, one at a time, after KiCad
/// answered the one before; there KiCad applies it before it answers (fork embed, bp.13.2 349339a52d: only the events socket defers
/// and coalesces, and the hub never uses it). What did not apply was refused: AS_BUSY, "a task is running: DRC" (return 3), which the
/// client did not log or send again before HostSends; 44255662838's 500 was most likely the same, unlogged then. HostSends now sends a
/// refused push again until taken, and the fork's next batch lets SetHostGeometry through the task gate; this send stays until a run of
/// that fork and this client shows it is not needed (the KiCad lead). Repeating an applied state is harmless (fork embed: SetHostRect
/// re-places the frames where they are). BACKPLANE_KICAD_MAC_SETTLE_MS: another wait, 0 none (mac_pane_e2e's swap check runs with it off).
#[cfg(target_os = "macos")]
pub const MAC_SETTLE_MS: u64 = 300;
/// macOS: the host pushes (`editor.kicad.host`) in flight and the latest wanted, shared by the window's panes and the app (a pane
/// dropped at View still has its hide's answer to come). The hub answers one connection's requests in order, so the answer that leaves
/// none in flight is the latest push's: an earlier push's answer decides nothing. The latest refused (KiCad busy: "SetHostGeometry: a
/// task is running: DRC", e2e-macos 44274808579 return 3, the frame never shown; or an error) is sent again, as the latest push is then,
/// after a wait that grows (HOST_RETRY_MS, to HOST_RETRY_CAP_MS) until KiCad takes it or a newer push replaces it: a newer hide is never
/// undone by an older show sent again, and a stale timer finds nothing due.
/// Answers are told apart by order only: the client's rpc map forgets ids past 64 outstanding (hub.rs `rpcs`, `rpc_names`), and an
/// answer it forgot never comes back here, so the count stays up until HOST_LOST_MS takes it as lost and the latest is sent again; an
/// answer that comes after that (late, in order) counts down from 0 and decides as the latest's would: a refusal sends the latest again
/// (harmless), a take ends a retry the latest's own answer then still decides.
#[derive(Default)]
pub struct HostSends { inflight: u32, last: Option<Value>, retry_at: Option<std::time::Instant>, refused: u32, sent_at: Option<std::time::Instant>,
    /// the app's one watch (Backplane::host_retry_watch), woken by every push: it sleeps on this while nothing waits
    wake: Option<async_channel::Sender<()>> }
/// macOS: whether a host push is due: the pane's rect and visibility now differ from the last pushed, or what was pushed may not have
/// reached KiCad (`unsent`: the hub's connection was made again, kicad_rejoin), so the same rect is pushed again.
#[cfg(any(target_os = "macos", test))]
pub fn host_push_due(now: Option<(i32, i32, i32, i32, bool)>, sent: Option<(i32, i32, i32, i32, bool)>, unsent: bool) -> bool { now.is_some() && (now != sent || unsent) }
/// macOS: the longest a show is held for the pane's layout to settle (`show_settled`).
#[cfg(any(target_os = "macos", test))]
pub const MAC_SHOW_HOLD_MS: u64 = 100;
/// macOS: whether a host push may go now. A show (the frame hidden or not yet sent, now visible) at a rect other than the last one sent
/// waits until two frames in a row give the same rect, or MAC_SHOW_HOLD_MS: the page's first layout can be a transient one (e2e-macos
/// 44465483071 leave (b): 496x524, then 496x500 a frame later), and each push is a hub round trip of about 500 ms one after another, so
/// KiCad showed the frame at the transient rect and corrected it a push later: back in 1358 ms against 300. A show at the rect last
/// sent (back from a covering sheet) and every push while shown go at once. `held`: the rect waiting and since when.
/// `fresh`: the rect is this frame's layout (false: the watch's look between frames, which only lets a held show go at its time).
#[cfg(any(target_os = "macos", test))]
pub fn show_settled(now: (i32, i32, i32, i32, bool), sent: Option<(i32, i32, i32, i32, bool)>, held: &mut Option<((i32, i32, i32, i32), std::time::Instant)>, fresh: bool, t: std::time::Instant) -> bool {
    let r = (now.0, now.1, now.2, now.3);
    let showing = now.4 && !sent.is_some_and(|s| s.4);
    if !showing { *held = None; return true }
    if !fresh && held.is_none() { return true }
    if fresh && sent.is_some_and(|s| (s.0, s.1, s.2, s.3) == r) { *held = None; return true }
    match *held {
        Some((h, _)) if fresh && h == r => { *held = None; true }
        Some((_, since)) if t.duration_since(since) >= std::time::Duration::from_millis(MAC_SHOW_HOLD_MS) => { *held = None; true }
        Some((_, since)) => { *held = Some((r, since)); false }
        None => { *held = Some((r, t)); false }
    }
}
/// macOS: whether a yield_to's fallback (KiCad activated 400 ms after a hand-in that did not take) may still act: taken at generation
/// `mine`, the generation now `now` (native_child_mac.rs YIELD_GEN: a newer hand-in, Backplane taking the keyboard back, or KiCad's
/// frame leaving the screen each move it on, #1199).
#[cfg(any(target_os = "macos", test))]
pub fn yield_current(mine: u64, now: u64) -> bool { mine == now }
/// What the watch does next (`watch_step`): send this push again now, look again in a while, or sleep until a push wakes it.
#[derive(Debug, PartialEq)]
pub enum HostStep { Send(Value), Look(std::time::Duration), Idle }
pub const HOST_RETRY_MS: u64 = 250;
pub const HOST_RETRY_CAP_MS: u64 = 2000;
/// An answer this long late is taken as lost (the hub reconnected, the reply dropped): the latest push is due again.
pub const HOST_LOST_MS: u64 = 8000;
impl HostSends {
    /// A push sent now (its params, the project's): the latest wanted, any retry replaced by it.
    pub fn sent(&mut self, params: Value, now: std::time::Instant) {
        self.inflight += 1; self.last = Some(params); self.retry_at = None; self.sent_at = Some(now);
        if let Some(w) = &self.wake { let _ = w.try_send(()); } // the watch wakes for every push, the first one included (lane B)
    }
    /// The watch's waker (set once, when the app starts its watch).
    pub fn set_wake(&mut self, w: async_channel::Sender<()>) { self.wake = Some(w); }
    pub fn has_wake(&self) -> bool { self.wake.is_some() }
    /// The hub's answer to a push: when the latest was refused, when to send it again.
    pub fn reply(&mut self, ok: bool, now: std::time::Instant) -> Option<std::time::Instant> {
        self.inflight = self.inflight.saturating_sub(1);
        if self.inflight > 0 { return None }
        if ok { self.refused = 0; self.retry_at = None; return None }
        self.refused += 1;
        let ms = (HOST_RETRY_MS << (self.refused - 1).min(4)).min(HOST_RETRY_CAP_MS);
        let at = now + std::time::Duration::from_millis(ms); self.retry_at = Some(at); Some(at)
    }
    /// The push to send again now, if one is due (taken: the send that follows is a push of its own, `sent`).
    pub fn due(&mut self, now: std::time::Instant) -> Option<Value> {
        let lost = self.inflight > 0 && self.sent_at.is_some_and(|t| now.duration_since(t) >= std::time::Duration::from_millis(HOST_LOST_MS));
        if lost { self.inflight = 0; self.retry_at = Some(now); }
        // never with raise: whether KiCad's frame is ordered in is mac_order's to decide fresh, so a retry answered after a long DRC
        // cannot take the keyboard to KiCad by itself
        match self.retry_at { Some(t) if t <= now && self.inflight == 0 => { self.retry_at = None; self.last.clone().map(|mut p| { p["raise"] = json!(false); p }) } _ => None }
    }
    /// The watch's next step at `now`: a push due again (sent: counted in flight), a look in a while (at most HOST_RETRY_MS: a refusal
    /// that comes meanwhile is sent again in time), or nothing to wait for.
    pub fn watch_step(&mut self, now: std::time::Instant) -> HostStep {
        if let Some(p) = self.due(now) { self.sent(p.clone(), now); return HostStep::Send(p) }
        match self.next_look() { Some(at) => HostStep::Look(at.saturating_duration_since(now).min(std::time::Duration::from_millis(HOST_RETRY_MS))), None => HostStep::Idle }
    }
    /// When the next look is wanted (a retry waiting, or an answer outstanding that may be lost).
    pub fn next_look(&self) -> Option<std::time::Instant> {
        self.retry_at.or_else(|| (self.inflight > 0).then(|| self.sent_at.map(|t| t + std::time::Duration::from_millis(HOST_LOST_MS))).flatten())
    }
    /// A new hub (reconnected): nothing of the old one's is in flight, and nothing it refused is sent again (the reattach's own
    /// placement is the latest from here).
    /// Answers the latest push it drops (kicad_rejoin sends a hide again when no pane will push).
    pub fn rejoined(&mut self) -> Option<Value> { self.inflight = 0; self.retry_at = None; self.refused = 0; self.sent_at = None; self.last.take().map(|mut p| { p["raise"] = json!(false); p }) }
}
/// The settle wait in force (MAC_SETTLE_MS, or BACKPLANE_KICAD_MAC_SETTLE_MS; 0: never sent again).
#[cfg(target_os = "macos")]
pub fn mac_settle_ms(env: Option<&str>) -> u64 { env.and_then(|v| v.trim().parse().ok()).unwrap_or(MAC_SETTLE_MS) }
/// Whether something drawn after the pane's own content covers all of the pane (`over`: what was drawn over it, each clipped to
/// the pane, as Window::hitbox_drawn_after gives it): a full-window screen (its backdrop), not a menu, a tooltip or a card.
#[cfg(target_os = "macos")]
pub fn covers_pane(pane: (f32, f32), over: &[(f32, f32)]) -> bool {
    pane.0 > 0. && pane.1 > 0. && over.iter().any(|o| o.0 >= pane.0 - 1. && o.1 >= pane.1 - 1.)
}

/// macOS, KiCad's canvas in our window (kicad_link.rs): `r`, in pixels from the top left of something `tall` points high, as a layer in it
/// counts: points, from the bottom unless the view is `flipped`. Both for the pane in the window and for what is seen of it in the pane.
pub fn layer_rect(r: nc::R, scale: f64, tall: f64, flipped: bool) -> (f64, f64, f64, f64) {
    let (x, y, w, h) = (r.x as f64 / scale, r.y as f64 / scale, r.w as f64 / scale, r.h as f64 / scale);
    (x, if flipped { y } else { tall - y - h }, w, h)
}
#[derive(Clone, Copy, Debug, PartialEq)] pub enum LinkEvent { Down, Up, Drag, /** a move, the wheel, a pinch */ Other }
#[derive(Clone, Copy, Debug, PartialEq)] pub enum Route { Ours, Kicad }
/// macOS, KiCad's canvas in our window: whose a mouse event at `p` is, and whether the pointer is then KiCad's (`inside`) and a button is held
/// that went down there (`held`). `block`: what of ours lies over the pane, backdrops too. A press belongs to where it went down until it
/// ends: a drag from the canvas stays KiCad's outside it, and one of ours (a panel's edge, a selection) is never KiCad's over it. `buttons`:
/// one is down now. A move with none down means the release went elsewhere (a menu of KiCad's took it); a drag or a release proves the
/// button was down when it was made, however late it is read, so the release always reaches KiCad.
pub fn link_route(p: (f64, f64), at: nc::R, block: &[nc::R], e: LinkEvent, buttons: bool, held: bool) -> (Route, bool, bool) {
    let within = |r: &nc::R| p.0 >= r.x as f64 && p.1 >= r.y as f64 && p.0 < (r.x + r.w) as f64 && p.1 < (r.y + r.h) as f64;
    let over = within(&at) && !block.iter().any(within);
    let held = held && (buttons || e != LinkEvent::Other);
    let kicad = match e { LinkEvent::Down | LinkEvent::Other => over || (held && e == LinkEvent::Other), LinkEvent::Up | LinkEvent::Drag => held };
    if !kicad { return (Route::Ours, false, false) }
    (Route::Kicad, true, match e { LinkEvent::Down => true, LinkEvent::Up => buttons, _ => held })
}
/// macOS, a right press on KiCad's canvas while a plain right click there is ours (kicad_link.rs, `set_tool_idle`): KiCad pans with a right
/// drag, so the press is kept back until it has moved more than RIGHT_SLOP (then KiCad gets it late, and the drag after it) or ended (then it was a click).
pub struct RightPress(Option<((f64, f64), String)>);
/// How far, in points, a click may wander.
pub const RIGHT_SLOP: f64 = 4.;
#[derive(Clone, Copy, Debug, PartialEq)] pub enum RightEvent { /** `plain`: this click would be ours */ Down { plain: bool }, Drag, Up, /** a move with the right button up */ Free, Other }
/// What to do with an event: `Pass` to KiCad, `Keep` it from KiCad for now, `PassBoth` the press kept back (where, packed) and then this one, or
/// it was a `Click` (where it went down, its press packed): not KiCad's at all.
#[derive(Debug, PartialEq)] pub enum RightDo { Pass, Keep, PassBoth((f64, f64), String), Click((f64, f64), String) }
impl RightPress {
    pub const fn new() -> Self { RightPress(None) }
    pub fn step(&mut self, e: RightEvent, at: (f64, f64), pack: impl FnOnce() -> Option<String>) -> RightDo {
        if let RightEvent::Down { plain } = e {
            self.0 = if plain { pack().map(|p| (at, p)) } else { None };
            return if self.0.is_some() { RightDo::Keep } else { RightDo::Pass }
        }
        let Some((from, _)) = &self.0 else { return RightDo::Pass };
        let near = (at.0 - from.0).hypot(at.1 - from.1) <= RIGHT_SLOP;
        if e == RightEvent::Drag && near { return RightDo::Keep }
        let (from, down) = self.0.take().unwrap();
        match e {
            RightEvent::Up if near => RightDo::Click(from, down),
            // its end went elsewhere: nothing to give KiCad, whose button would stay down
            RightEvent::Free => RightDo::Pass,
            _ => RightDo::PassBoth(from, down),
        }
    }
}
/// macOS: the KiCads joined to our window (kicad_link.rs), by process, the longest unused first; at most one is on show.
pub struct LinkPool<T> { links: Vec<(u32, T)>, active: Option<u32> }
impl<T> LinkPool<T> {
    pub const fn new() -> Self { LinkPool { links: Vec::new(), active: None } }
    pub fn has(&self, pid: u32) -> bool { self.links.iter().any(|l| l.0 == pid) }
    pub fn get(&mut self, pid: u32) -> Option<&mut T> { self.links.iter_mut().find(|l| l.0 == pid).map(|l| &mut l.1) }
    /// The one on show.
    pub fn active(&self) -> Option<u32> { self.active }
    pub fn now(&mut self) -> Option<&mut T> { self.active.and_then(|p| self.get(p)) }
    /// Puts `to` on show, if it is here, or none. All stay.
    pub fn switch(&mut self, to: Option<u32>) {
        self.active = to.filter(|p| self.has(*p));
        if let Some(i) = self.links.iter().position(|l| Some(l.0) == self.active) { let l = self.links.remove(i); self.links.push(l); }
    }
    /// One more, not yet on show. The longest unused goes for it when there are more than `most`, never the one on show.
    pub fn add(&mut self, pid: u32, link: T, most: usize) -> Option<(u32, T)> {
        self.remove(pid);
        self.links.push((pid, link));
        if self.links.len() <= most { return None }
        let i = self.links.iter().position(|l| Some(l.0) != self.active && l.0 != pid)?;
        Some(self.links.remove(i))
    }
    pub fn remove(&mut self, pid: u32) -> Option<T> {
        if self.active == Some(pid) { self.active = None; }
        let i = self.links.iter().position(|l| l.0 == pid)?;
        Some(self.links.remove(i).1)
    }
    pub fn drain(&mut self) -> Vec<(u32, T)> { self.active = None; std::mem::take(&mut self.links) }
}
/// macOS: what becomes of KiCad's canvas in our window: this KiCad's is put there (`Join`); none is, and all stay joined (`Rest`: this KiCad is not
/// known yet, or not ours); as it is (`Keep`); or every KiCad gets its own windows back (`Free`).
#[derive(Clone, Copy, Debug, PartialEq)] pub enum LinkStep { Join, Rest, Keep, Free }
/// On the page: in Backplane's own editor interface, unless KiCad keeps its own bars there (`plain`), never in another window. Off the page
/// (3D, Files, another thread) nothing changes: a link let go of makes KiCad's own window a visible one again, over the page now on show.
/// A project opened for the first time has no KiCad for some frames (`fork` false): that must not cost the other projects theirs.
pub fn link_step(fork: bool, own_window: bool, in_page: bool, shell: bool, plain: bool) -> LinkStep {
    if own_window { LinkStep::Free } else if !in_page { LinkStep::Keep } else if !shell || plain { LinkStep::Free } else if fork { LinkStep::Join } else { LinkStep::Rest }
}
/// KiCad is to start its frames without its own bars: the Studio interface draws them (`no_chrome` of `editor.kicad.attach`), never in a window of its own.
fn no_chrome(toplevel: u64, home: u64) -> bool {
    use crate::screens::viewer::{KICAD_POPPED, SHELL, SHELL_PLAIN};
    use std::sync::atomic::Ordering::Relaxed;
    toplevel == home && !KICAD_POPPED.load(Relaxed) && SHELL.load(Relaxed) && !SHELL_PLAIN.load(Relaxed)
}
/// macOS: gpui's own layer is cleared over the pane, and KiCad's canvas behind it shows: only while there is one (kicad_link.rs).
fn canvas_behind(_top: u64) -> bool {
    #[cfg(target_os = "macos")]
    { crate::viewers::kicad_link::ready_in(_top) }
    #[cfg(not(target_os = "macos"))]
    { false }
}
/// macOS, KiCad's canvas in our window: whether a hand-in of the keyboard also needs KiCad's `show`. The link has given the frame the keys
/// already; asked as well, KiCad was busy with it when the action pressed came ("KiCad is busy and cannot respond"). Only for a frame it does
/// not have on show yet.
pub fn hand_in_shows(linked: bool, active: Option<&str>, want: &str) -> bool { !linked || active != Some(want) }
/// macOS: what a change of our window's frame (x, y, w, h, scale) is: only its place, so the pane's rect as last drawn still holds.
pub fn only_moved(was: Option<(i32, i32, i32, i32, i32)>, now: Option<(i32, i32, i32, i32, i32)>) -> bool {
    matches!((was, now), (Some(a), Some(b)) if (a.2, a.3, a.4) == (b.2, b.3, b.4))
}
#[cfg(any(target_os = "macos", test))]
pub fn order_plan(stack: &[Who]) -> OrderPlan {
    let (Some(u), Some(f)) = (stack.iter().position(|w| *w == Who::Ours), stack.iter().position(|w| *w == Who::Frame)) else { return OrderPlan::Idle };
    let between = &stack[u.min(f) + 1..u.max(f)];
    if between.iter().any(|w| *w == Who::Other) { return OrderPlan::AskKicad }
    if f < u { if between.iter().all(|w| *w == Who::Kicad) { OrderPlan::Above } else { OrderPlan::AskKicad } } else { OrderPlan::OursBelow }
}
/// macOS: whether a re-order of ours also asks KiCad to order its frame above our window (`raise` in editor.kicad.host). KiCad's own
/// order only counts while KiCad is the active app: an inactive app's window is not let in front of the active app's key window, and a
/// frame ordered "above" ours then lands behind it, after our own order had already put it right. So: while KiCad is active, both (as
/// before); otherwise ours alone, and KiCad's too on every fourth try in case ours is the one that does not take.
/// BACKPLANE_KICAD_MAC_RAISE=always|never fixes it either way (the gate's A/B).
#[cfg(target_os = "macos")]
pub fn raise_also_kicad(policy: &str, kicad_active: bool, tries: u32) -> bool {
    match policy { "always" => true, "never" => false, _ => kicad_active || (tries > 0 && tries % 4 == 0) }
}
/// macOS: the next check of the real order, in ms: quick while an order of ours is unproven or something just changed, once a second
/// while the pane says the editor is behind, otherwise a steady look (another process orders its windows without telling us).
#[cfg(target_os = "macos")]
pub fn raise_watch_ms(tries: u32, buried: bool, hot: bool) -> u64 { if buried { 1000 } else if tries > 0 || hot { 33 } else { 250 } }

/// From this many seconds a start the pane is waiting on says what KiCad is doing and for how long.
pub const STARTING_SAY: u64 = 10;

/// "Starting KiCad…", and past STARTING_SAY what KiCad is doing (the hub's `start_phase`) and for how long (the pane's
/// `starting_for_s`): the release check's fresh-home first Edit sat on "Starting KiCad…" for minutes with nothing said.
pub fn starting_words(info: &Value) -> String {
    let secs = info["starting_for_s"].as_u64().unwrap_or(0);
    if secs < STARTING_SAY { return crate::i18n::trs("Starting KiCad…") }
    let what = match info["start_phase"].as_str().unwrap_or("") {
        "handover" => crate::i18n::tf("gpui.c.kicad.phase.handover", &[]),
        "spawned" => crate::i18n::tf("gpui.c.kicad.phase.spawned", &[]),
        "socket" => crate::i18n::tf("gpui.c.kicad.phase.socket", &[]),
        "answering" => crate::i18n::tf("gpui.c.kicad.phase.answering", &[]),
        "first show" | "ready" => crate::i18n::tf("gpui.c.kicad.phase.show", &[]),
        _ => crate::i18n::tf("gpui.c.kicad.phase.none", &[]),
    };
    crate::i18n::tf("gpui.c.kicad.starting.slow", &[("what", what.into()), ("secs", secs.to_string().into())])
}

/// "120 of 2000" while the files of another machine's project come and it takes longer (the hub's `sync`), for both editors.
pub fn fetching(sync: &Value) -> Option<String> {
    let n = |k: &str| sync[k].as_u64().filter(|_| sync["state"] == "syncing").map(|n| n.to_string());
    Some(crate::i18n::tf("mirror.fetch", &[("done", n("done")?.into()), ("of", n("total")?.into())]))
}

/// KiCad's own dialog up while the keyboard is elsewhere (an agent's or the API's Plot, DRC...: it never takes the person's keyboard,
/// lead's rule): the strip says so, its title; None while KiCad has the keyboard (the dialog has it) or no dialog is up.
pub fn asking(dialogs: &[String], kicad_has_keys: bool) -> Option<String> {
    if kicad_has_keys { return None }
    dialogs.last().filter(|t| !t.is_empty()).map(|t| crate::i18n::tf("gpui.c.kicad.asking", &[("title", t.clone().into())]))
}

/// KiCad's notice the person has not dismissed (the hub's `notices`, from `embed-notice`: a message box KiCad would have shown over a
/// frame not on screen yet, "Could not use OpenGL, falling back to software rendering"): the newest, as (id, the line the pane shows).
pub fn open_notice(info: &Value) -> Option<(u64, String)> {
    let n = info["notices"].as_array()?.iter().rev().find(|n| n["dismissed"] != true)?;
    // the hub's own notice that the start's first show failed (#1344): Backplane's words, from the catalog; KiCad's reason as it is
    if n["kind"] == "first_show_failed" {
        let frame = n["frame"].as_str().unwrap_or("");
        let editor = TABS.iter().find(|(k, _)| *k == frame).map(|(_, l)| crate::i18n::trs(l)).unwrap_or_else(|| frame.to_string());
        return Some((n["id"].as_u64()?, crate::i18n::tf("gpui.c.kicad.firstshow", &[("editor", editor.into()), ("why", n["why"].as_str().unwrap_or("").to_string().into())])))
    }
    Some((n["id"].as_u64()?, notice_words(n["title"].as_str().unwrap_or(""), n["detail"].as_str().unwrap_or(""))))
}
pub(super) fn notice_words(title: &str, detail: &str) -> String {
    let text = if detail.is_empty() || title.is_empty() { format!("{title}{detail}") } else { format!("{title} ({detail})") }; // i18n-ok: KiCad's own (translated) title and detail joined; the line is the catalog's gpui.c.kicad.notice
    crate::i18n::tf("gpui.c.kicad.notice", &[("what", text.into())])
}

/// Whether a warm first Edit's hold goes on once its frame is placed: until KiCad says the frame is drawn (`embed-frame-drawn`; the 3 s
/// cap of KicadPane::handoff ends it if that never comes), else for HANDOFF_PAINT.
pub fn handoff_holds(drawn_event: bool, drawn: bool, since_placed: std::time::Duration) -> bool {
    if drawn_event { !drawn } else { since_placed < HANDOFF_PAINT }
}

/// The pane offers Try again under its message: KiCad's start failed (the hub has already retried a missed start window once).
pub fn try_again(info: &Value) -> bool { info["state"] == "failed" && !lock_asked(info) }
/// Studio opened KiCad on this page by itself and it did not start: the page goes back to Backplane's viewer, so the drawing is never covered
/// by a failure nobody asked for. The person's own Edit keeps the pane, with what it offers, and so does another KiCad's lock (a question). Pure.
pub fn back_to_viewer(studio: bool, why: ShowBy, info: &Value) -> bool { studio && why == ShowBy::Automatic && try_again(info) }
/// What the line under the viewer says when Studio would open KiCad by itself and the installed package cannot open the design (`trouble`: broken,
/// or from another version). Not `trouble` itself: that is long for one line and points at the update row, which only an open pane has. Pure.
pub fn unasked_trouble(studio: bool, why: ShowBy, trouble: Option<&str>) -> Option<String> {
    (studio && why == ShowBy::Automatic && trouble.is_some()).then(|| crate::i18n::t("gpui.c.kicad.package.open"))
}
/// Nothing of KiCad is in the pane, nor coming by itself: its package cannot open the design (`trouble`), or its start failed. Studio then
/// draws the page as its own, without tools for an editor that is not there, and with Viewer to go back to the drawing. Pure.
pub fn empty_pane(trouble: bool, info: &Value) -> bool { trouble || try_again(info) }
/// What the pane says for `trouble`, and what to do: the update above where there is one, else Backplane's own. Pure.
pub fn trouble_words(trouble: &str, update_above: bool) -> String {
    format!("{trouble} {}", crate::i18n::t(if update_above { "gpui.c.kicad.package.update" } else { "gpui.c.kicad.package.none" })) // i18n-ok: two sentences of the catalog
}
/// Why KiCad did not start, for the line under the viewer (`back_to_viewer`). Pure.
pub fn failed_words(info: &Value) -> String {
    if no_kicad(info) { no_kicad_words(false) } else if no_windows(info) { crate::i18n::t("gpui.c.kicad.nowindows") } else { waiting_on(info, false, false).unwrap_or_default() }
}
/// Whether what the pane waits for comes by itself: no failure, no question, no editor this pane cannot have. Pure.
pub fn coming(info: &Value, windows: bool) -> bool { !try_again(info) && !open_again(info) && !lock_asked(info) && !(windows && info["mode"] == "stock") }
/// An open top menu lays a plain layer over the whole window, for the press that closes it. That is not cut out of KiCad's window: where the
/// menu's list does not reach the board, the board went blank. A layer that takes the mouse (`covered`: a dialog, Settings) still is. Only
/// `menu_open` is asked, which Linux alone sets (`set_menu_open`). Pure.
pub fn menu_shows_board(menu_open: bool, covered: bool) -> bool { menu_open && !covered }
/// The pane asks about another KiCad's lock (Open anyway / Cancel).
pub fn lock_asked(info: &Value) -> bool { info["lock_ask"].is_object() }
/// KiCad closed unexpectedly after it was ready: the pane's one button opens the editor again (a new KiCad).
pub fn open_again(info: &Value) -> bool { info["state"] == "closed_unexpectedly" }
/// What the pane says when KiCad died after it was ready, by what is on disk (the hub's `autosaves`): saved files are as last saved;
/// KiCad's autosave of unsaved changes (_autosave-* beside the files, kept by the hub) is offered back when it opens the file again.

/// The pane offers the KiCad app under its message where the editor cannot be in the pane: its start failed (no window to hold it, no
/// KiCad that starts), or this is stock KiCad on Windows. The app opens only on that press: the pane never falls back to it by itself.
pub fn app_instead(info: &Value, windows: bool) -> bool { (try_again(info) && !no_kicad(info) && !no_windows(info)) || (windows && info["mode"] == "stock") }
/// The Edit was refused for want of a KiCad (the hub's "KiCad was not found", embed.rs kicad_gui_bin): Try again and Open the KiCad app
/// would do nothing; the pane points at the install row above it (after the person's Edit) or at Edit. Pure.
pub fn no_kicad(info: &Value) -> bool { info["state"] == "failed" && info["reason"].as_str().is_some_and(|r| r.starts_with("KiCad was not found")) }
/// The hub's KiCad is a package without KiCad windows (embed.rs kicad_gui_bin), so neither Try again nor the KiCad app can open one. Pure.
pub fn no_windows(info: &Value) -> bool { info["state"] == "failed" && info["reason"].as_str().is_some_and(|r| r.starts_with("KiCad has no windows")) }
/// What the pane says for `no_kicad`: the row above it is the person's after their Edit (`deliberate`); on any other pane the Edit is. Pure.
pub fn no_kicad_words(deliberate: bool) -> String {
    crate::i18n::t(if deliberate { "gpui.c.kicad.missing.row" } else { "gpui.c.kicad.missing.edit" })
}

/// The strip offers Backplane KiCad while the pane holds a stock KiCad (the hub's `mode`; on Windows the pane says it in its middle instead).
pub fn stock_hint(info: &Value, windows: bool) -> bool { !windows && info["mode"] == "stock" && matches!(info["state"].as_str(), Some("starting" | "ready")) }

/// What the pane says when the editor is not on show, from the hub's state (None: the editor is there).
pub fn waiting(info: &Value, have_frame: bool) -> Option<String> {
    waiting_on(info, have_frame, cfg!(windows))
}

/// Decide whether a render pass should switch the editor's page from `hub_open` / `pressed_open`,
/// without letting a stale `hub_open` revert a local `set_open` while the hub's view round-trip is still plotting.
pub fn hub_open_step<'a>(cur_open: &str, last_hub_open: &mut String, hub_open: &'a str, pressed_open: Option<&'a str>) -> Option<&'a str> {
    if let Some(p) = pressed_open {
        return (p != cur_open).then_some(p);
    }
    if hub_open != last_hub_open {
        *last_hub_open = hub_open.to_string();
        if matches!(hub_open, "board" | "schematic" | "3d") && hub_open != cur_open { // i18n-ok: rail page kinds
            return Some(hub_open);
        }
    }
    None
}

pub struct KicadPane {
    native: bool,
    /// The one editor of a pane in a window of its own (`part`, kicad_parts.rs). The project's own pane does the rest: it attaches KiCad,
    /// follows the page, and takes the editor back.
    pub(super) only: Option<&'static str>,
    /// The project's own pane: the editors that have a window of their own. It shows none of them.
    pub(super) apart: Vec<&'static str>,
    /// Why the built-in editor could not open this design (`native_trouble`): said in the pane, and KiCad is not asked for.
    pub trouble: Option<String>,
    /// the KiCad update is offered (or runs) in the row above this pane (ui.rs): `trouble` points there only then
    pub update_above: bool,
    #[cfg(feature = "kicad-blood")]
    pub(super) blood: Option<Entity<super::kicad_blood_embed::KicadBloodEmbedView>>,
    /// when this pane was made (the first Edit's), its warm hand-over's end (the frame placed + HANDOFF_PAINT), and whether it is over
    /// since when this pane has seen KiCad starting, and the last whole second past STARTING_SAY it redrew for (the pane says
    /// what KiCad is doing from then: never a silent "Starting KiCad…", the release check's fresh-home stall)
    starting_since: Option<std::time::Instant>, starting_said: u64,
    /// a redraw timer for the strip's opening label is running (one per pane)
    pub opening_timer: Arc<std::sync::atomic::AtomicBool>,
    born: std::time::Instant, /// the key that asked for the keyboard (an Edit chosen with Enter) and when last seen: its repeats drop nothing
    edit_key: Option<(String, std::time::Instant)>, handoff_placed: Option<(std::time::Instant, u64)>, handoff_over: bool,
    /// macOS: the pane's screen rect (points) and our window's visibility last pushed to KiCad (`editor.kicad.host`)
    pub host_sent: Option<(i32, i32, i32, i32, bool)>,
    /// macOS: our window is in full screen, where KiCad's frame cannot be: the pane offers Pop out instead (a window of its own)
    mac_full: bool,
    /// The page holds the editor this frame (ui.rs sets it from the state as it draws: the viewer open, this thread's design on a Board,
    /// Schematic or 3D page with no Gerber set or Diff over it, or popped out into its own window). macOS: a frame with no hitbox hides
    /// KiCad's frame only when this is false (`mac_shown`; #1199: the viewer closed, KiCad's PCB Editor stayed on screen)
    pub in_page: bool,
    /// #1345: the pane off screen because the person moved away (another thread, the viewer closed or replaced), told to the hub once
    /// settled (`LeaveState`)
    leave: LeaveState,
    /// the thread whose page last held this pane on screen (ui.rs): a leave from another thread is a thread switch, not the viewer's
    pub page_thread: String,
    /// the pid of a KiCad the hub was closing when this pane attached (its answer `closing`): the pane says KiCad is closing and attaches
    /// again once the hub's picture of the project no longer has that process live, which starts a fresh KiCad
    closing_pid: Option<u64>,
    /// macOS: KiCad's frame is not above our window by the window server's own list though we ordered ours below it (the Mac mini gate,
    /// Nov 16: a 1900 pt window on a 1920 pt display, the pane blank with the frame behind ours): the tries, since when, and whether the
    /// bound passed, when the pane says so and offers Pop out rather than staying blank
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_raise: RaiseState,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_buried: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_watching: bool,
    /// macOS: until when the watch looks every frame's time (a push, a re-order, an activation or a press of ours just happened), and
    /// what was last seen, to tell a change (our window key, the frame on show)
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_hot: Option<std::time::Instant>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_seen: (bool, Option<u64>),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_pressed: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_press: Option<u64>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_looked: Option<std::time::Instant>,
    /// the .kicad_pro the hub resolved this pane's project to (its attach reply), "" until then
    pub bound: String,
    /// Relative board/project hint within a remote mirror (empty for local projects).
    pub remote_rel: String,
    /// Latest `kicad.remote.<digest>` sync/lock status for a remote mirror.
    pub remote_info: Value,
    pub project: String, pub root: String, pub project_id: String, pub open: String, last_hub_open: String, hub: tokio::sync::mpsc::Sender<Command>,
    /// Gerbers asked for before the pane was attached and KiCad ready ("Open in GerbView" from Backplane's Gerbers page): opened then
    want_gerbers: Vec<String>,
    /// the button now down was pressed over the editor (it keeps the keyboard until the button is up)
    press_in: bool,
    /// The keys went to KiCad while this press was still down outside the editor (its own tab, Full size): that press gave
    /// them, so it is not also the "click elsewhere" that hands them back (Windows: the tab's press did both)
    press_gave_keys: bool,
    /// when the hub was last told the person is working in KiCad's canvas
    busy_sent: Option<std::time::Instant>,
    container: Option<u64>, toplevel: u64, attached: bool, pub info: Value, frames: Vec<nc::Frame>,
    marker: Arc<Mutex<Option<HitboxId>>>,
    /// Last hitbox of the pane's own content (after any inline `say` controls), used to find overlays painted after the pane
    /// (`holes`, capture-phase Backplane click detection, and macOS `covers_pane`).
    end_marker: Arc<Mutex<Option<HitboxId>>>, mac_covered: bool,
    /// macOS: when the last push of a burst is sent again (`mac_watch`): a show and the rect corrected a frame later reached KiCad as
    /// two pushes, and its frame kept the first one's rect (e2e-macos 44255662838: 24 pt too tall over the strip, 13.6 s and on)
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_settle: Option<std::time::Instant>,
    /// the window's host pushes, shared with the app (HostSends; Backplane::screens.host_sends)
    pub host_sends: std::rc::Rc<std::cell::RefCell<HostSends>>,
    /// macOS: what was last pushed may not have reached KiCad (the hub's connection made again): pushed again though unchanged
    host_unsent: bool,
    /// macOS: a show waiting for the pane's layout to settle: its rect and since when (show_settled).
    mac_show_held: Option<((i32, i32, i32, i32), std::time::Instant)>,
    last_root: (i32, i32), placed: Option<(Option<nc::R>, Option<u64>, Vec<nc::R>)>,
    /// What was last actually placed (container, rect, frame on show; None after the pane left): `placed` is reset to force a re-place
    /// (a tab switch, a frames change, the hub's echo of it), this is not. A re-place at this same rect needs no geometry (Linux:
    /// `nc::show_local` maps the frame and nothing else), and `kicad_place`'s `changed` / `frame_changed` compare with it.
    last_place: Option<(u64, nc::R, Option<u64>)>,
    /// The KiCad frame window last actually placed on show (kept across `self.placed = None` resets such as `info["frames"]`
    /// changing `1 -> 2` during schematic pre-warm), cleared on a new KiCad pid, `wait_close`, `detach`, or when `show` becomes `None`.
    last_show: Option<u64>,
    /// the (top-level, container) last reported on screen to the Linux focus proxy (nc::note_pane_on_screen): taken off when either changes
    screen_key: Option<(u64, u64)>,
    /// presses on KiCad's canvas so far: what lies over it and goes away at a click elsewhere counts on it (screens/splash.rs)
    pub pressed: u32,
    focus: FocusHandle, keys: bool, pub light: bool, _subs: Vec<Subscription>,
    /// the fork's holder already in our save-set; reserved chords pressed in KiCad, waiting to be pressed in gpui
    kept: u64, pub press: Vec<String>,
    /// when a reserved key pressed in KiCad (Ctrl+K, Ctrl+J...) last went to Backplane's own actions (`lent`)
    lent_at: Option<std::time::Instant>,
    /// stock KiCad: the editor last asked for with its shortcut, and when; auxiliary frame (Symbol/Footprint/3D) opened from inside KiCad
    poked: Option<(String, std::time::Instant)>, unmapped_since: Option<(u64, std::time::Instant)>, remounts: Option<(u64, u32)>, unshown_since: Option<(String, std::time::Instant)>, override_kind: Option<String>, pending_show: Option<String>,
    /// the "wanted frame exists but was never shown" re-asks so far (their backoff, `remount_wait`), and the KiCad (pid) this pane last
    /// attached to again because it was started outside the pane (`adrift`): once per KiCad
    unshown_asks: u32, reattached_for: Option<u64>, adrift_held_at: Option<std::time::Instant>,
    /// The sequence number (`SEQ`) of the person's last tab choice in this pane: a change of KiCad's active frame the hub says one of this
    /// app's shows made (`active_by`) with an older number is not followed (`on_active`).
    chosen_at: u64,
    /// the theme told to the hub at least once; the main window (its first home), where Pop back in returns it
    theme_sent: bool, last_theme_sent: Option<(u64, bool)>, home: u64,
    /// files changed on disk that KiCad holds back over the person's unsaved edits (info `kicad.reload.<digest>`)
    pub conflicts: Vec<String>,
    /// live co-editing activity, waiting-on-unsaved state, and notices (info `kicad.coedit.<digest>`)
    pub coedit: Value,
    /// why the last "Save & continue" did not save, until it does
    save_failed: String,
    /// sequence number of the last dismissed co-edit notice
    coedit_dismissed_seq: u64,
    /// KiCad's long jobs now (bp.12 ET_PROGRESS via info `kicad.progress.<digest>`): id, title, detail, fraction (-1 indeterminate), cancellable
    pub jobs: Vec<Value>,
    /// the fork's frames KiCad has shown at least once (bp.9: the client may map and unmap them itself, so a tab switch is local)
    ever_shown: Vec<u64>,
    prewarm: Prewarm,
    /// this pane has had a KiCad frame on show (any platform; until KiCad is another process): a later info without the frame it wants is
    /// that frame closed in KiCad. Sticky: on macOS the frame's hiding reached the pane before its close, and the placement read at the
    /// close already said nothing on show, so a Cmd+W left the pane editing with no frame and Edit did nothing (lane M's Mac table)
    shown_once: bool,
    /// where the pane was last drawn (window coordinates): the comment window opens over it (screens/kcomment.rs)
    pub at_px: Option<Bounds<Pixels>>,
    markup_open: bool,
    /// the saved drawing is under the pane while KiCad starts (`set_over_picture`)
    over_picture: bool,
    /// one of Studio's top menus is open (`set_menu_open`)
    menu_open: bool,
    /// Backplane's own editor interface is on (screens/shell.rs): the frame fits KiCad's canvas while keeping native warnings visible
    /// (nc::fit_switch), measured in `fit_tick`. `fit_seen`: the last measurement (frame, insets, frame size) and when it was first seen.
    pub fit: bool, fit_seen: Option<(u64, nc::Insets, (i32, i32), std::time::Instant)>, fit_looked: Option<std::time::Instant>,
    /// the frame's size and its canvas's at the last correction, and when the corrections in a row began and how many they are
    fit_last: Option<(u64, (i32, i32), (i32, i32))>, fit_run: (Option<std::time::Instant>, u8),
    pub(crate) markup_request: Option<(&'static str, std::time::Instant)>,
    /// KiCad's dialogs on screen now (their titles), as the client's X connection sees them
    dialogs_open: Vec<String>,
    /// the frame KiCad gave the keyboard to on a click, and when (a click-to-focus window manager may take it back at once)
    took: Option<(u64, std::time::Instant)>,
    /// The popped-out window closed by its X (its handle) and when: the keys are handed in once it is gone and Backplane's
    /// window is the foreground (tick), with a 1 s bound as the fallback
    pub await_close: Option<(u64, std::time::Instant)>,
    /// fork: a press over the editor, its keyboard given on the release (a focus change mid-press made KiCad lose the release: it took the
    /// click for a long press and opened Clarify Selection, which then held the keyboard)
    press_focus: Option<u64>,
    /// Edit, a tab, Full size: the person chose the editor, so it gets the keyboard the moment its frame is on show (KiCad's hotkeys work with
    /// no canvas click first; lane A: Ctrl+Shift+R after Edit reached nothing)
    pub want_keys: bool,
    /// Deliberate or automatic (`ShowBy`); automatic until the person acts on the pane (a click or press in it, a tab, `deliberate`)
    pub why: ShowBy,
    /// an automatic pane whose KiCad took the keyboard with no act of the person's: said once (`kicad_auto_keys_taken`)
    auto_taken_said: bool,
    /// the KiCad session generation `kicad_attach` decided on (the hub's `viewer.runtime.generation`), sent with the first attach: the hub
    /// answers a late one for a session gone `stale` and changes nothing
    pub generation: Option<u64>,
    /// macOS, debug: the order plan last logged (`kicad_mac_plan`)
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mac_plan_said: String,
    /// Windows: the editor given the keyboard as its frame came on show, and when. The focus request posted then can reach KiCad
    /// before the client's ShowWindowAsync of the frame and container, and KiCad rejects a request for a frame not yet visible
    /// (opening-focus run Bp-repost: ignored at show, accepted once the pane was shown), so it is posted once more on the first
    /// frame both are visible, while the pane still has the keyboard
    refocus: Option<(u64, std::time::Instant)>,
    /// F5, Windows: after a hand-in to this frame, for 1.5 s: an invisible KiCad window (a pre-warmed editor, wx-shown and
    /// parked off-screen) that takes the foreground gets the hand-in posted to the shown frame once more (run Fmain5: the
    /// first tab click after the pre-warm left the keys in a hidden "untitled [Unsaved] — Schematic Editor")
    verify_handin: Option<(u64, std::time::Instant)>,
    /// F5 while the pane pre-warms the other editors (Windows): from the pre-warm request until the hub lists every frame it
    /// builds, plus 2 s, an invisible KiCad window that takes the foreground while KiCad has the keys gets the hand-in posted
    /// to the shown editor once per stray (run IB1: the self-started pre-warm took it 1,244 ms after the opening hand-in,
    /// caught only by verify_handin's 1.5 s window; a slower build would land outside it). Started at, done at.
    pub(crate) prewarm_guard: Option<(std::time::Instant, Option<std::time::Instant>, u64)>,
    /// One re-post per F5 window for keys drifting to Backplane's own window with no press there.
    unexplained_reposted: bool,
    /// Debug: the last foreground/focus seen by the tick, to log only changes.
    focus_seen: (u64, u64),
    /// X11 dialog holding the keyboard last tick, if any.
    focused_dialog: Option<u64>,
    /// Unified cross-platform host-pane lifecycle state machine (`Embedded` / `Detached` / `Hidden` / `Recovering`).
    lifecycle: PaneLifecycleMachine,
    /// True while this pane is explicitly detached into its own `KicadWindow`.
    popped_out: bool,
    /// Windows Per-Monitor V2 DPI change generation last applied.
    last_dpi_gen: u64,
    /// Last validated physical pane rect (used by macOS `mac_watch` to track live window drags with zero drift).
    last_pane_px: Option<nc::R>,
    /// macOS: last observed `(x, y, w, h, scale_x100)` of our `NSWindow` frame for live drag/resize tracking.
    mac_win_frame: Option<(i32, i32, i32, i32, i32)>,
    /// macOS: the pane was last painted with gpui cleared over it, for KiCad's canvas behind (`canvas_behind`)
    cleared: std::rc::Rc<std::cell::Cell<bool>>,
}

/// The key an ask for the keyboard remembers: the trigger key only for an ask a key may have pressed (`by_key`). Pure.
pub fn asked_key(by_key: bool, trigger: Option<(String, std::time::Instant)>) -> Option<(String, std::time::Instant)> { trigger.filter(|_| by_key) }
/// An Edit acted on later, from a redraw (`edit_pending_due` up to 60 s after the press, the Boards menu's and Open in KiCad's
/// `edit_due`): no key pressed it, so no key is remembered for it, whatever was typed just before.
static DEFERRED_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn deferred_open() -> bool { DEFERRED_OPEN.load(std::sync::atomic::Ordering::SeqCst) }
/// Runs `f` as a deferred open (`deferred_open` true for its length).
pub fn as_deferred_open<R>(f: impl FnOnce() -> R) -> R {
    DEFERRED_OPEN.store(true, std::sync::atomic::Ordering::SeqCst);
    let r = f();
    DEFERRED_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
    r
}
/// The keystroke that triggered what is asking for the keyboard now (seen by the interceptor just before), if one did.
pub fn trigger_key() -> Option<(String, std::time::Instant)> {
    LAST_KEY.lock().ok()?.as_ref().filter(|(_, t)| t.elapsed().as_millis() < EDIT_KEY_TRIGGER_MS).cloned()
}
/// A new pane's `want_keys`: only a deliberate open asks for the keyboard.
pub fn opening_wants_keys(why: ShowBy) -> bool { why.takes_keys() }
/// The editor frame may receive keyboard focus only while its pane is on the page.
fn editor_focus_target(in_page: bool, frame: Option<u64>) -> Option<u64> {
    frame.filter(|_| in_page)
}

/// Result of a placement's keyboard hand-in decision: whether to hand focus to `show` now,
/// which frame `self.placed` should record, and which frame `self.last_show` should keep
/// across `placed = None` resets (#1362).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacementDecision {
    pub hand_in: bool,
    pub placed_show: Option<u64>,
    pub next_last_show: Option<u64>,
}

/// Whether this runtime needs the legacy macOS same-frame re-show repair (bp.13.2 and older,
/// lacking `embed-key-on-activate`). On macOS with `embed-key-on-activate` (bp.13.3+), Linux,
/// and Windows, Edit's initial hand-in works directly and a same-frame re-placement must never
/// re-hand keyboard focus (#1362).
pub fn needs_legacy_reshow(macos: bool, info: &Value) -> bool {
    macos && !info["embed_caps"].as_array().is_some_and(|a| a.iter().any(|c| c == "embed-key-on-activate"))
}

/// Whether a mouse press in Backplane's own window is under way right now.
fn press_in_backplane(top: u64, container: u64, w: u64) -> bool {
    #[cfg(target_os = "macos")]
    { let _ = (container, w); nc::mouse_down() && nc::window_at_pointer() == top }
    #[cfg(not(target_os = "macos"))]
    { nc::button_over(top, container, w) == Some(false) }
}

/// Decide whether a placement hands the keyboard to `show` and which frame to remember
/// in `placed` and across `placed = None` resets (`last_show`).
///
/// - Explicit user requests (`want_keys`: deliberate Edit, tab click, Ctrl+Tab, Full size/screen,
///   rehome, popped window close) hand in even for the same frame already on show.
/// - Without `want_keys`:
///   - On legacy macOS runtimes without `embed-key-on-activate` (`legacy_reshow`), keep `main`'s
///     `prev_show` reference so the frames-change re-show still repairs Edit focus, guarded by
///     `kicad_active_now && !press_in_backplane` so a click into Backplane cannot be undone.
///   - Otherwise (macOS `bp.13.3+` with `embed-key-on-activate`, Linux, Windows), re-placing the
///     same frame (`show == last_show`, e.g. `frames` `1 -> 2` during schematic pre-warm) never
///     hands in; switching to a different frame (`show != last_show`) hands in only if KiCad
///     already held focus (`keys`), is actively focused right now (`kicad_active_now`), and no
///     mouse press in Backplane is under way (`!press_in_backplane`).
/// - An inactive macOS window can draw without a hitbox (`!has_rect`): keep a requested on-page
///   hand-in pending by preserving `prev_show` and `last_show` until `has_rect`.
pub fn decide_placement_focus(
    in_page: bool,
    has_rect: bool,
    keys: bool,
    want_keys: bool,
    show: Option<u64>,
    prev_show: Option<u64>,
    last_show: Option<u64>,
    dialog_has_keys: bool,
    kicad_active_now: bool,
    press_in_backplane: bool,
    legacy_reshow: bool,
) -> PlacementDecision {
    let ref_show = if legacy_reshow { prev_show } else { last_show };
    let requested = hand_in_now(
        keys && kicad_active_now && !press_in_backplane,
        want_keys,
        show,
        ref_show,
        dialog_has_keys,
    );
    let can_focus = editor_focus_target(in_page, show).is_some();
    if requested && can_focus && !has_rect {
        return PlacementDecision { hand_in: false, placed_show: prev_show, next_last_show: last_show };
    }
    PlacementDecision { hand_in: requested && can_focus && has_rect, placed_show: show, next_last_show: show }
}

/// Whether the frame should receive the keyboard on placement. An explicit request works on the current frame too,
/// while a frame switch also carries over existing focus. A KiCad dialog with focus keeps it.
pub fn hand_in_now(keys: bool, want_keys: bool, show: Option<u64>, prev_show: Option<u64>, dialog_has_keys: bool) -> bool {
    show.is_some() && !dialog_has_keys && if show != prev_show { keys || want_keys } else { want_keys }
}
/// macOS (#1399): after a reserved chord from KiCad gave the keyboard back to Backplane (nc::hand_back), whether to ask for our activation
/// once more. Only the first check (one retry), only when it did not take, and only in the refused case itself: KiCad still the active
/// app. Never when the person moved on since (Backplane hidden by Cmd+H, another app in front, a new press anywhere) or a hand-in or
/// another focus of ours came since (`unchanged` false): the retry must never undo what the person just did.
#[cfg(target_os = "macos")]
pub fn hand_back_retry(attempt: u8, taken: bool, unchanged: bool, hidden: bool, kicad_active: bool, pressed_since: bool) -> bool {
    attempt == 0 && !taken && unchanged && !hidden && kicad_active && !pressed_since
}
/// macOS (#1198): whether a press of the person's hands the keyboard to KiCad's frame. Only when the window the press hit is the pane's
/// frame on show (not another app's window or a sheet of ours lying over that area), Backplane is the active app while KiCad is not
/// (macOS 15, where the click alone does not activate KiCad; on 26.5 KiCad is already active by then), nothing of Backplane's is drawn
/// over the pane, no dialog or lock question is up, and the pane is not leaving (View, another thread: its frame's last frames on screen).
/// Read at the button's down edge (what was hit) and again at its up edge (the click over: a held right click keeps its menu open).
#[cfg(any(target_os = "macos", test))]
pub fn press_hands_in(hit_frame: bool, backplane_active: bool, kicad_active: bool, covered: bool, dialog: bool, leaving: bool) -> bool {
    hit_frame && backplane_active && !kicad_active && !covered && !dialog && !leaving
}
/// How the person turned to Backplane while a hand-in to KiCad waited for its frame (`want_keys`, set by an Edit, the first Edit, a tab).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnedTo { Click, Typing, Overlay }
/// Whether a waiting hand-in is dropped: the person turned to Backplane before KiCad's frame came (an Edit pressed during a DRC, or under
/// the lock question, gives KiCad the keys only if the person is still waiting for it). Nothing to drop once KiCad has the keys. Pure.
pub fn hand_in_dropped(want_keys: bool, keys: bool, _how: TurnedTo) -> bool { want_keys && !keys }
/// Clear KiCad keyboard ownership and drop any pending hand-in (`want_keys`, `await_close`) on a Backplane click.
/// Returns `(had_keys, dropped_want_keys)`.
fn cancel_hand_in_on_click<T>(keys: &mut bool, want_keys: &mut bool, await_close: &mut Option<T>) -> (bool, bool) {
    *await_close = None;
    let had_keys = std::mem::take(keys);
    let dropped = hand_in_dropped(*want_keys, *keys, TurnedTo::Click);
    if dropped { *want_keys = false; }
    (had_keys, dropped)
}
/// Whether a GPUI mouse-down event landed on Backplane UI rather than on the bare KiCad pane
/// (or the pane's own inline buttons such as "Open anyway").
/// - `!pane_hovered`: click was outside the pane's bounds or blocked by an `.occlude()` overlay
///   (`HitboxBehavior::BlockMouse`, e.g. menus, modals, Settings, palette, context menus).
/// - `hit_overlay_after_pane`: click landed inside a non-occluding Backplane overlay painted
///   after the pane (e.g. floating terminal or context dialog cut out via `holes`).
pub fn click_is_in_backplane(pane_hovered: bool, hit_overlay_after_pane: bool) -> bool {
    !pane_hovered || hit_overlay_after_pane
}
/// How long a key that pressed what asked for the keyboard (an Edit chosen with Enter, a shortcut) is still taken for its own repeats: the
/// same keystroke again within this of its last sight. X11's repeat delay is ~660 ms on stock Xorg, and its repeats say no key is held
/// (`is_held` false), so the key is remembered, not asked.
pub const EDIT_KEY_REPEAT_MS: u128 = 700;
/// How recent the last keystroke must be, when a hand-in is asked for, to be taken for the key that asked (the interceptor sees it just
/// before the action it triggers runs).
pub const EDIT_KEY_TRIGGER_MS: u128 = 150;
/// The keystroke Backplane's interceptor saw last, and when (`ui.rs`): the key that pressed an Edit is read from it.
pub static LAST_KEY: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
/// A key typed in Backplane (`ui.rs`'s keystroke interceptor, before bindings and actions: the composer's Enter, Backspace, Ctrl+V too)
/// while a hand-in waits: the person typing in Backplane, unless it is the key that asked for the hand-in (`edit_key`: that keystroke and
/// `ms` since it was last seen) repeating: the same keystroke within EDIT_KEY_REPEAT_MS. KiCad's reserved chords it hands back are
/// dispatched into Backplane and pass the interceptor too; they come while KiCad has the keys, when no hand-in waits. Pure.
pub fn key_turns_to_backplane(edit_key: Option<(&str, u128)>, key: &str) -> Option<TurnedTo> {
    match edit_key { Some((k, ms)) if k == key && ms < EDIT_KEY_REPEAT_MS => None, _ => Some(TurnedTo::Typing) }
}
/// macOS: whether the pointer (global points from the top left, `nc::pointer_global`) is over the pane's rect as pushed to KiCad
/// (`host_sent`, the same coordinates), edges included.
#[cfg(any(target_os = "macos", test))]
pub fn pointer_over(p: (f64, f64), r: (i32, i32, i32, i32)) -> bool {
    let (x, y, w, h) = (r.0 as f64, r.1 as f64, r.2 as f64, r.3 as f64);
    w > 0. && h > 0. && p.0 >= x && p.0 <= x + w && p.1 >= y && p.1 <= y + h
}
/// An automatic pane's own attach, show and pre-warm say so (`auto`): the hub holds its checks off for them as for the person's, but does not
/// take them for the person's activity (checkrun `host_touched`)
/// The number of this client's last leave or back to the hub (`seq`), across panes: the hub takes them in this order.
static LEAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// How long the pane must stay off screen before the hub hears it left (#1345): a thread switch that comes straight back (its frames
/// in between) is no leave.
pub const LEAVE_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);
/// #1345: the pane's leave and back as the hub hears them: a leave once the pane has been off screen for `LEAVE_SETTLE`, once; a back at
/// once, and only after a leave was sent. Nothing else: a leave takes no keyboard, moves no window and asks nothing of KiCad.
#[derive(Default, Debug)]
pub struct LeaveState { since: Option<std::time::Instant>, why: &'static str, sent: bool }
#[derive(Debug, PartialEq, Eq)]
pub enum LeaveSend { Leave(&'static str), Back }
impl LeaveState {
    /// `in_page` changed to the value given (`why`: what took the pane off screen, "thread" or "viewer").
    pub fn on(&mut self, in_page: bool, why: &'static str, now: std::time::Instant) -> Option<LeaveSend> {
        if !in_page { if self.since.is_none() { self.since = Some(now); self.why = why; } return None }
        self.since = None;
        std::mem::take(&mut self.sent).then_some(LeaveSend::Back)
    }
    /// After an attach again (a reconnect, a fresh start): the leave once more if one was sent and the pane is still off screen.
    pub fn resend(&self) -> Option<LeaveSend> { (self.sent && self.since.is_some()).then_some(LeaveSend::Leave(self.why)) }
    /// The settle's end: the leave, if the pane is still off screen and it was not sent yet.
    pub fn due(&mut self, now: std::time::Instant) -> Option<LeaveSend> {
        if self.sent || !self.since.is_some_and(|t| now.saturating_duration_since(t) >= LEAVE_SETTLE) { return None }
        self.sent = true; Some(LeaveSend::Leave(self.why))
    }
}
pub fn mark_auto(name: &str, mut params: Value, why: ShowBy) -> Value {
    if why == ShowBy::Automatic && matches!(name, "editor.kicad.attach" | "editor.kicad.show" | "editor.kicad.prewarm") { params["auto"] = json!(true); }
    params
}
/// Whether the hub's runtime picture says the person has just closed this project's KiCad (`closedByPerson`: Close in Backplane, or KiCad
/// quit) where the last one said it was starting or live
pub fn person_closed_kicad(old: &Value, new: &Value) -> bool {
    new["runtime"]["session"] == "closedByPerson" && matches!(old["runtime"]["session"].as_str(), Some("live" | "starting"))
}
/// #1470: the hub is closing this pane's KiCad (`closing`: the idle close or the cap) while the pane is off screen: the pane goes at once,
/// as at its end (`closed_idle_away`), so coming back never shows a pane on a KiCad whose process is still ending (Linux under load, and
/// Windows, have kept one for minutes)
pub fn closing_away(info: &Value, in_page: bool) -> bool { !in_page && info["closing"] == true }
/// Whether a pane whose attach was answered `closing` waits and attaches again once that KiCad has ended (a fresh start): the person's
/// own Edit only. A pane Backplane opened by itself (`ShowBy::Automatic`) goes instead: nothing starts a KiCad on its own after a close.
pub fn waits_on_close(why: ShowBy) -> bool { why == ShowBy::Deliberate }
/// Whether the hub's picture `new` says this pane's KiCad was ended by a Close the pane had overtaken (`reopen`), the pane on show.
pub fn reopens(old: &Value, new: &Value, in_page: bool) -> bool {
    in_page && new["reopen"] == true && new["state"] == "stopped" && matches!(old["state"].as_str(), Some("ready" | "unresponsive"))
}
/// Whether the hub's picture `info` still has the closing KiCad `pid` live (the pane keeps waiting on it).
/// A KiCad whose Close KiCad refused (or that became unclean at the bound) is live again with `closing` false: the pane stops waiting
/// and attaches to it.
pub fn still_closing(pid: u64, info: &Value) -> bool {
    info["pid"].as_u64() == Some(pid) && info["closing"] == true && matches!(info["state"].as_str(), Some("ready" | "unresponsive" | "starting"))
}
/// #1345: the hub closed this pane's KiCad as idle (`idleStopped`, after it was starting or live) while the pane was off screen.
pub fn closed_idle_away(old: &Value, new: &Value, in_page: bool) -> bool {
    !in_page && new["runtime"]["session"] == "idleStopped" && matches!(old["runtime"]["session"].as_str(), Some("live" | "starting"))
}
/// How long a layout must rest before the frame follows it. A panel that came: soon. A panel that went: only when it stays away. KiCad hides
/// its left panels while the canvas is narrow and shows them again a quarter second after it is wide, and between two widths it flips by
/// itself for as long as it is left there; the frame that has room for the panel is the one where it comes to rest.
fn fit_rest(now: nc::Insets, seen: nc::Insets) -> std::time::Duration {
    std::time::Duration::from_millis(if seen.l > now.l || seen.t > now.t || seen.r > now.r || seen.b > now.b { 120 } else { 800 })
}
/// Whether a frame of `size` with a canvas of `canvas` is a frame KiCad has not laid out since it was resized: `last` is the frame's and the
/// canvas's size when it was last placed by its canvas.
fn fit_stale(last: Option<((i32, i32), (i32, i32))>, size: (i32, i32), canvas: (i32, i32)) -> bool {
    last.is_some_and(|(s, c)| (s.0 != size.0 && c.0 == canvas.0) || (s.1 != size.1 && c.1 == canvas.1))
}
/// Whether an attach may open `project`: the person's own (Deliberate) always; Backplane's (Automatic) not once the person has closed it
pub fn may_attach(closed: &std::collections::HashSet<String>, project: &str, why: ShowBy) -> bool { why == ShowBy::Deliberate || !closed.contains(project) }
/// What `kicad_attach` does with the pane already there.
#[derive(Debug, PartialEq, Eq)]
pub enum AttachStep { New, Promote, Again, Keys }
/// An attach for the design the pane already shows is never a second pane (the reconcile asks again and again): a deliberate one on an
/// automatic pane makes it deliberate (the keyboard to it); the person's Edit on their own pane gives KiCad the keyboard too (`edit_keys`,
/// #1403 step 2's end-a row: View during a DRC then Edit left the keys in Backplane, since `edit_again` alone does nothing while KiCad
/// still has the frame); an automatic ask only what Edit on its own pane did (`edit_again`).
pub fn attach_step(pane_is_this_design: bool, pane: ShowBy, why: ShowBy) -> AttachStep {
    if !pane_is_this_design { AttachStep::New }
    else if why == ShowBy::Deliberate && pane == ShowBy::Automatic { AttachStep::Promote }
    else if why == ShowBy::Deliberate { AttachStep::Keys }
    else { AttachStep::Again }
}

/// A chord KiCad handed back that the window acts on at once (the comment window: screens/kcomment.rs).
pub struct PaneKey(pub String);
impl EventEmitter<PaneKey> for KicadPane {}
/// Backplane-eCAD's comment key was pressed in this frame ("SCH" or "PCB"): it may show another than the pane's tab.
pub struct PaneComment(pub &'static str);
impl EventEmitter<PaneComment> for KicadPane {}
/// KiCad closed the editor frame the pane shows (Ctrl+W / Cmd+W, File > Close, its own quit of that frame; KiCad asked about unsaved
/// changes itself): its kind. The page leaves Edit for View, or moves to the page's own editor when it was one of the extra tabs.
pub struct PaneFrameClosed;
impl EventEmitter<PaneFrameClosed> for KicadPane {}
/// The person closed this project's KiCad (Close in Backplane, or KiCad's own quit: the runtime's `closedByPerson`), as opposed to a
/// detach, an idle stop or a crash: its owner shows the viewer and attaches it again only on the person's own Edit.
pub struct PaneKicadClosed;
impl EventEmitter<PaneKicadClosed> for KicadPane {}
/// The pane holds a container with no KiCad of its project in it (`adrift`): attached again by the app, through `kicad_attach`, with this `why`.
pub struct PaneAdrift(pub ShowBy);
impl EventEmitter<PaneAdrift> for KicadPane {}
/// The kind of the frame KiCad closed under the pane: the one it showed (`wanted`), in the old info and in the new one no longer, the
/// same KiCad (pid) still ready. None while KiCad starts, restarts or is gone (those say so themselves).
/// KiCad is up and has no frame of `kind` (closed in KiCad, or never opened).
pub fn missing_frame(info: &Value, kind: &str) -> bool {
    info["state"] == "ready" && !info["frames"].as_array().into_iter().flatten().any(|f| f["kind"] == kind)
}
pub fn closed_frame(old: &Value, new: &Value, wanted: &str) -> Option<String> {
    if old["pid"] != new["pid"] || new["state"] != "ready" || old["state"] != "ready" { return None }
    let has = |i: &Value| i["frames"].as_array().into_iter().flatten().any(|f| f["kind"] == wanted);
    (has(old) && !has(new)).then(|| wanted.to_string())
}
/// What the page does when the frame it showed closed: View (the board's or schematic's own page), or that page's editor (an extra tab
/// closed: the symbol or footprint editor, GerbView, the 3D viewer) when it is still open.
pub fn after_close(closed: &str, page_kind: &str, info: &Value) -> Option<String> {
    // (the Simulator is the rail's own entry, as the page's editor is: closed, the pane is back on View)
    if closed == page_kind || closed == SIM { return None }
    info["frames"].as_array().into_iter().flatten().any(|f| f["kind"] == page_kind).then(|| page_kind.to_string())
}
/// The pane's warm hand-over ended (`handoff`): the page draws it alone, without the viewer's picture under it.
pub struct PaneShown;
impl EventEmitter<PaneShown> for KicadPane {}
/// The pane's wanted editor frame changed (tab strip click, Ctrl+Tab, hub's active frame, rail, script).
/// Published on change only from `note_tab` so the parent window repaints the right rail at once.
/// Carries `wanted_kind()` (what the pane wants, which can be ahead of KiCad while `pending_show` is set);
/// subscribers only repaint and must never call back into `show_kind`.
pub struct PaneTab;
impl EventEmitter<PaneTab> for KicadPane {}
/// A runtime without `embed-frame-drawn` (bp.12.x): how long the viewer's picture stays under a warm KiCad's frame once it is mapped.
/// Measured on the GPU display (RTX 5080, Collar main, bp.12.4, Nov 14): from the frame's first pixels to the pane settled took 52.6, 54.4
/// and 58.7 ms (KiCad paints its toolbars, then the canvas; what it has not painted shows what is under it): 150 ms is about 2.5x the most.
/// With the capability the hold ends on KiCad's own word (ET_FRAME_DRAWN, the session's `drawn`)
const HANDOFF_PAINT: std::time::Duration = std::time::Duration::from_millis(150);
/// A warm hand-over that never sees its frame placed (the hub slow, the frame gone) ends after this: the pane says what it waits on
const HANDOFF_MAX: std::time::Duration = std::time::Duration::from_secs(3);

/// A dead X socket stays pollable forever. Retire its wake thread and let
/// the pane's regular timer keep ticking.
#[cfg(unix)]
fn x_socket_ready(fd: i32) -> Option<bool> {
    let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    // SAFETY: p is one writable pollfd and lives through the call.
    let r = unsafe { libc::poll(&mut p, 1, 1000) };
    if r < 0 {
        return (std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted).then_some(false)
    }
    if p.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 { return None }
    Some(p.revents & libc::POLLIN != 0)
}

// A default viewer key ends in "|". Its root can contain several designs.
// Use the same selection as BOM and Checks, including boards in subfolders.
#[cfg(feature = "kicad-blood")]
fn blood_project<'a>(viewer: &'a Value, project: &'a str, root: &str) -> &'a str {
    if project == root && !root.is_empty() {
        if let Some(pro) = viewer["designPanels"]["checks"]["project"].as_str()
            .filter(|p| is_abs_path(p) && p.ends_with(".kicad_pro")) {
            return pro;
        }
    }
    project
}

fn native_target(_data: &Value, _project: &str) -> bool {
    #[cfg(feature = "kicad-blood")]
    return _data["thread"]["viewer"]["kicadEngine"] != "legacy" && super::kicad_blood_embed::available(&_data["settings"], _project);
    #[cfg(not(feature = "kicad-blood"))]
    false
}

/// Look for the built-in editor's package at the next question, not when the last failure is old enough.
pub fn look_again() {
    #[cfg(feature = "kicad-blood")]
    super::kicad_blood_embed::look_again();
}

/// Whether the shown design can be edited in the built-in editor now, though its pane was opened without it (the package was installed since).
pub fn native_since(data: &Value, project: &str, root: &str) -> bool {
    #[cfg(feature = "kicad-blood")]
    let project = blood_project(&data["thread"]["viewer"], project, root);
    #[cfg(not(feature = "kicad-blood"))]
    let _ = root;
    !is_far_thread(&data["thread"]) && native_target(data, project)
}

/// What stops the built-in editor for this design, in words, when an installed package does (none installed: the hub's own words).
fn native_trouble(_data: &Value, _project: &str, _root: &str) -> Option<String> {
    #[cfg(feature = "kicad-blood")]
    {
        let viewer = &_data["thread"]["viewer"];
        if viewer["kicadEngine"] == "legacy" || is_far_thread(&_data["thread"]) { return None }
        return super::kicad_blood_embed::trouble(&_data["settings"], blood_project(viewer, _project, _root));
    }
    #[cfg(not(feature = "kicad-blood"))]
    None
}

impl KicadPane {
    pub fn new(cx: &mut Context<Self>, project: String, root: String, project_id: String, open: String, hub_open: String, hub: tokio::sync::mpsc::Sender<Command>, why: ShowBy, native: bool) -> Self {
        if !native {
        // the tick: adopt stock KiCad's new frames, read the container's frames, and give the editor the keyboard on a click over it
        // and at once when our X connection has something to read (a key KiCad hands back: the comment window opens on it with no 40 ms wait;
        // Linux: a thread waits on the connection's socket, native_child `conn_fd`)
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);
        // Only one wake can be outstanding. Coalesce idle timer ticks instead
        // of saving an acknowledgement every 40 ms until the next X event.
        let (drained_tx, drained_rx) = std::sync::mpsc::sync_channel::<()>(1);
        // the tick holds a sender: with no wake thread (Windows; Linux with no X socket or BACKPLANE_KICAD_NO_XWAKE) recv() then waits
        // instead of failing at once, which spun the tick on the UI thread and starved every timer (e2e drivers stalled on Windows)
        let hold_tx = wake_tx.clone();
        #[cfg(not(unix))]
        drop((wake_tx, drained_rx));
        #[cfg(unix)]
        if let Some(fd) = nc::conn_fd().filter(|_| std::env::var_os("BACKPLANE_KICAD_NO_XWAKE").is_none()) {
            std::thread::spawn(move || loop {
                let Some(ready) = x_socket_ready(fd) else { break };
                if wake_tx.is_closed() { break }
                // the socket is read here (nc::pump), so it is empty again after: only an event for the pane wakes the tick, and other X noise
                // never spins it (a wake per readable socket the tick did not read kept the main thread busy for seconds: every lane's stall)
                if ready && nc::pump() { while drained_rx.try_recv().is_ok() {} let _ = wake_tx.try_send(()); let _ = drained_rx.recv_timeout(std::time::Duration::from_millis(40)); }
            });
        }
        // one 40 ms timer at a time, kept across wakes (a new timer per pass was a queued entry each in gpui's timer thread: a loop that never
        // waited grew it without bound), and a wake that comes again within 2 ms of the last pass waits for the timer: the tick can never spin
        cx.spawn(async move |weak, cx| { let _hold = hold_tx; let mut timer = Box::pin(cx.background_executor().timer(std::time::Duration::from_millis(40))); let mut last = std::time::Instant::now() - std::time::Duration::from_secs(1); loop {
            let woke = if last.elapsed() < std::time::Duration::from_millis(2) { (&mut timer).await; false } else {
                match futures_util::future::select(&mut timer, Box::pin(wake_rx.recv())).await { futures_util::future::Either::Left(_) => false, futures_util::future::Either::Right(_) => true }
            };
            if !woke { timer = Box::pin(cx.background_executor().timer(std::time::Duration::from_millis(40))); }
            if weak.update(cx, |this, cx| this.tick(cx)).is_err() { break }
            last = std::time::Instant::now();
            let _ = drained_tx.try_send(());
        } }).detach();
        }
        KicadPane { fit: false, fit_seen: None, fit_looked: None, fit_last: None, fit_run: (None, 0), native, only: None, apart: Vec::new(), trouble: None, update_above: false,
            #[cfg(feature = "kicad-blood")]
            blood: None,
            born: std::time::Instant::now(), edit_key: asked_key(!deferred_open(), trigger_key()), handoff_placed: None, handoff_over: false, pressed: 0, host_sent: None, mac_show_held: None, mac_full: false, in_page: true, closing_pid: None, page_thread: String::new(), leave: LeaveState::default(), mac_raise: RaiseState::default(), mac_buried: false, mac_watching: false, mac_hot: None, mac_seen: (false, None), mac_pressed: false, mac_press: None, mac_looked: None, busy_sent: None, press_in: false, press_gave_keys: false, want_gerbers: Vec::new(), bound: String::new(), remote_rel: String::new(), remote_info: Value::Null, project, root, project_id, open, last_hub_open: hub_open, hub, container: None, toplevel: 0, attached: false, info: Value::Null, frames: Vec::new(), marker: Arc::default(), end_marker: Arc::default(), mac_covered: false, mac_settle: None, host_sends: Default::default(), host_unsent: false, last_root: (i32::MIN, 0), placed: None, last_place: None, last_show: None, screen_key: None,
            focus: cx.focus_handle(), keys: false, light: false, _subs: Vec::new(), kept: 0, press: Vec::new(), lent_at: None, poked: None, unmapped_since: None, remounts: None, unshown_since: None, unshown_asks: 0, reattached_for: None, adrift_held_at: None, override_kind: None, pending_show: None, chosen_at: 0, theme_sent: false, last_theme_sent: None, home: 0, conflicts: Vec::new(), coedit: Value::Null, save_failed: String::new(), coedit_dismissed_seq: 0, jobs: Vec::new(), ever_shown: Vec::new(), prewarm: Prewarm::default(), shown_once: false, at_px: None, markup_open: false, over_picture: false, menu_open: false, markup_request: None, dialogs_open: Vec::new(), took: None, await_close: None, press_focus: None, want_keys: opening_wants_keys(why), why, auto_taken_said: false, generation: None, mac_plan_said: String::new(), refocus: None, verify_handin: None, prewarm_guard: None, unexplained_reposted: false, focus_seen: (0, 0), focused_dialog: None, lifecycle: PaneLifecycleMachine::new(), popped_out: false, last_dpi_gen: nc::dpi_generation(), last_pane_px: None, mac_win_frame: None, cleared: Default::default(), starting_since: None, starting_said: 0, opening_timer: Arc::default() }
    }
    /// Edit pressed on this pane: KiCad ready but without a frame of the kind the pane wants: it is asked for one (a fresh frame).
    pub fn edit_again(&mut self, cx: &mut Context<Self>) {
        if self.native { return }
        let want = self.wanted_kind().to_string();
        if !missing_frame(&self.info, &want) { return }
        eprintln!("GPUI_LOG {}", json!({"kicad_edit_again": want}));
        self.placed = None; self.pending_show = Some(want.clone());
        self.show_rpc(json!({"project": self.project, "frame": want, "focus": true}));
        cx.notify();
    }
    /// The person's Edit on their own (deliberate) pane: the keyboard to KiCad's frame on show, as on the pane's first Edit. Nothing when
    /// KiCad has it already (no placement again, no geometry pushed). Placed again on the next frame: the hand-in is the placement's.
    pub fn edit_keys(&mut self, cx: &mut Context<Self>) {
        if self.keys { return }
        self.chose("edit"); self.ask_keys(true); self.placed = None; cx.notify(); // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_edit_keys": {"open": self.open}})); }
    }
    /// A key typed in Backplane (`ui.rs`): a waiting hand-in is dropped, past the Edit's own key (`key_turns_to_backplane`).
    pub fn typed_in_backplane(&mut self, key: &str) {
        if !self.want_keys { return }
        let edit = self.edit_key.as_ref().map(|(k, t)| (k.as_str(), t.elapsed().as_millis()));
        match key_turns_to_backplane(edit, key) {
            // the asking key repeating: seen again now (a held key keeps its grace for as long as it repeats)
            None => { if let Some((_, t)) = self.edit_key.as_mut() { *t = std::time::Instant::now(); } }
            Some(how) => { self.edit_key = None; self.turned_to_backplane(how); }
        }
    }
    /// The pane asks for the keyboard (an Edit, a tab, Full size, the popped window closing): `want_keys`, and the key that pressed it, if a
    /// key did, remembered so its repeats never drop this hand-in.
    /// `by_key`: a person's act a key may have pressed (an Edit, a tab, Ctrl+Tab); every other asker (a timer, a re-home, Full size by
    /// the mouse, the frame on show closing in KiCad) takes no key, so a key held in Backplane meanwhile still drops the hand-in.
    pub fn ask_keys(&mut self, by_key: bool) { self.want_keys = true; self.edit_key = asked_key(by_key && !deferred_open(), trigger_key()); }
    /// The person turned to Backplane (`how`) with a hand-in still waiting: dropped, the keyboard stays theirs in Backplane.
    pub fn turned_to_backplane(&mut self, how: TurnedTo) {
        if hand_in_dropped(self.want_keys, self.keys, how) {
            self.want_keys = false;
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_hand_in_dropped": format!("{how:?}")})); }
        }
    }
    /// An automatic pane the person asked for after all (Edit, Open in KiCad on it): the keyboard to its frame on show, as a deliberate open.
    pub fn deliberate(&mut self, cx: &mut Context<Self>) {
        // placed again on the next frame: the hand-in is the placement's (`after_frame` returns early on an unchanged placement, so
        // want_keys alone waited for the next layout change: the #1198 lane's row E, 9.2 s until the viewer closed)
        self.chose("deliberate"); self.ask_keys(true); self.placed = None; cx.notify(); // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
    }
    /// The person acted on the pane (`by`): an automatic pane is deliberate from now on.
    fn chose(&mut self, by: &str) {
        // the person's act in the pane: a frame still hidden is asked about again from the start of remount_wait's schedule
        self.remounts = None;
        if self.why == ShowBy::Automatic { self.why = ShowBy::Deliberate; eprintln!("GPUI_LOG {}", json!({"kicad_auto_to_deliberate": by})); }
    }
    fn rpc(&self, name: &str, mut params: Value) {
        // Backplane-eCAD is no program of the hub's to place or show: only what the person presses in the strip goes to it through the hub
        const PRESSED: [&str; 4] = ["editor.kicad.cancel", "editor.kicad.save_continue", "editor.kicad.coedit_keep", "editor.kicad.resolve"];
        if self.native && name.starts_with("editor.kicad.") && !PRESSED.contains(&name) { return }
        if self.only.is_some() && !PRESSED.contains(&name) && !super::kicad_parts::part_asks(name) { return }
        if !self.bound.is_empty() && params.get("project").and_then(|v| v.as_str()) == Some(self.project.as_str()) {
            params["project"] = json!(self.bound);
        }
        if name == "editor.kicad.attach" && !self.remote_rel.is_empty() && params.get("remote_rel").is_none() {
            params["remote_rel"] = json!(self.remote_rel);
        }
        let _ = self.hub.try_send(Command::Rpc(name.to_string(), Secret(mark_auto(name, params, self.why)), "kicad"));
    }
    /// Update the remote mirror sync/lock status for this pane.
    pub fn set_remote_info(&mut self, info: Value, cx: &mut Context<Self>) {
        if self.remote_info != info {
            self.remote_info = info;
            cx.notify();
        }
    }
    /// Reload the remote machine's canonical copy into the local mirror, discarding unpushed local edits.
    pub fn remote_reload(&mut self, cx: &mut Context<Self>) {
        self.rpc("editor.kicad.remote.reload", json!({"project": self.project}));
        cx.notify();
    }
    /// Push local mirror changes to a labelled copy on the remote machine without touching canonical files.
    pub fn remote_save_copy(&mut self, cx: &mut Context<Self>) {
        self.rpc("editor.kicad.remote.save_copy", json!({"project": self.project}));
        cx.notify();
    }
    /// The hub's `editor.kicad.<digest>` for this project changed.
    pub fn set_info(&mut self, info: Value, cx: &mut Context<Self>) {
        if info["remote"].is_object() {
            self.remote_info = info["remote"].clone();
        }
        if info == self.info { return }
        if info["pid"] != self.info["pid"] {
            self.prewarm.observe(info["pid"].as_u64());
            self.prewarm_guard = None;
        }
        // waiting on a KiCad that is closing: its own pictures change nothing here; once it is gone (stopped, failed, another process)
        // the pane attaches again, and the hub starts a fresh one
        // a Close of the hub's or an agent's that this pane had overtaken ended its KiCad (the hub's `reopen`): on show, the pane opens
        // KiCad again (a fresh one) rather than standing on one closed under it
        if reopens(&self.info, &info, self.in_page) {
            eprintln!("GPUI_LOG {}", json!({"kicad_reopen": self.project, "pid": self.info["pid"]}));
            self.info = info; self.placed = None; self.last_show = None; self.reattach(); cx.notify(); return
        }
        if let Some(pid) = self.closing_pid {
            if still_closing(pid, &info) {
                // what it waits on, if anything (a question KiCad asks before it closes): said in the pane
                if info["closing_ask"] != self.info["closing_ask"] { self.info["closing_ask"] = info["closing_ask"].clone(); cx.notify(); }
                return
            }
            self.closing_pid = None;
            eprintln!("GPUI_LOG {}", json!({"kicad_closing_over": pid, "state": info["state"], "pid": info["pid"], "project": self.project}));
            self.info = info; self.placed = None; self.last_show = None;
            self.reattach(); cx.notify();
            return
        }
        // (only a frame this pane has shown: a new pane, Edit pressed again, starts from the hub's last word, which may still list the
        // frame closed before it and not yet the one KiCad opens anew)
        // (macOS: KiCad places its own frames, nothing is mapped locally and the pre-warm timer stays unset; a frame on show is the mark there)
        let closed = closed_frame(&self.info, &info, self.wanted_kind()).filter(|_| self.prewarm.placed.is_some() || self.shown_once || self.placed.as_ref().is_some_and(|p| p.1.is_some())).map(|k| { let next = if self.only.is_some() { None } else { after_close(&k, frame_for(&self.open), &info) }; (k, next) });
        let kicad_closed = self.only.is_none() && person_closed_kicad(&self.info, &info);
        let was_tab = self.tab(); let mut cause = String::from("hub info"); // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
        if info["pid"] != self.info["pid"] { self.ever_shown.clear(); self.shown_once = false; }
        // shown once, or realized (bp.9: KiCad says the client may map it itself, e.g. a pre-warmed editor): the client's to map
        for f in info["frames"].as_array().into_iter().flatten().filter(|f| f["shown"] == true || f["realized"] == true) { if let Some(x) = f["xid"].as_u64() { if !self.ever_shown.contains(&x) { self.ever_shown.push(x); } } }
        // KiCad became ready (a launch, a restart): it is told Backplane's theme again
        if should_sync_theme_on_info(&self.info, &info) && !self.project.is_empty() {
            let pid = info["pid"].as_u64().unwrap_or(0);
            self.theme_sent = true;
            if should_send_theme_rpc(self.last_theme_sent, pid, self.light) {
                if pid != 0 { self.last_theme_sent = Some((pid, self.light)); }
                self.rpc("editor.kicad.theme", json!({"project": self.project, "mode": theme_mode_str(self.light)}));
            }
        }
        if info["pid"] != self.info["pid"] {
            let had_pid = !self.info["pid"].is_null();
            self.poked = None; self.unmapped_since = None; self.kept = 0; self.placed = None; self.last_place = None; self.last_show = None; if had_pid || self.override_kind.as_deref() != Some(SIM) { self.override_kind = None; } cause = format!("hub info: KiCad pid {} -> {}", self.info["pid"], info["pid"]); // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
            if had_pid { self.pending_show = None; }
            // another KiCad (a restart): its frames are new and are told their root position again (X may reuse a window id)
            #[cfg(target_os = "linux")]
            nc::told_reset();
        }
        if matches!(info["state"].as_str(), Some("failed" | "stopped")) { self.pending_show = None; }
        // macOS: a KiCad that became ready, or another one (a restart), has not had this pane's rect: pushed again on the next frame
        if info["state"] != self.info["state"] || info["pid"] != self.info["pid"] { self.host_sent = None; }
        #[cfg(target_os = "macos")]
        nc::note_kicad_pid(info["pid"].as_u64().unwrap_or(0) as u32);
        if let Some(act) = info["active"].as_str().filter(|a| !a.is_empty() && self.only.is_none() && !self.apart.contains(a)) {
            // a change of KiCad's active frame, or the one the pane waits for, and who made it (the hub's `active_by`, `on_active`)
            if self.pending_show.as_deref() == Some(act) || Some(act) != self.info["active"].as_str() {
                let waited = self.pending_show.clone();
                match on_active(&mut self.pending_show, act, &info["active_by"], &crate::hub::cid(), self.chosen_at) {
                    Echo::Pending => {}
                    Echo::Follow => {
                        self.override_kind = (act != frame_for(&self.open)).then(|| act.to_string());
                        // the hub publishes KiCad's switch before KiCad has shown the frame (a held ShowFrame waits): the stayed-unmapped
                        // check starts its wait afresh, no remount show for a frame KiCad is still being asked for
                        self.unmapped_since = None;
                        cause = format!("hub info active {} -> {act} (KiCad's active frame)", self.info["active"]); // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
                    }
                    // #1389's measurement: the hub's active frame changed and the pane does not follow it (a show of its own is pending)
                    Echo::Waiting => if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                        eprintln!("GPUI_LOG {}", json!({"kicad_active_not_followed": {"active": act, "prev_active": self.info["active"], "pending_show": waited, "tab": self.tab(), "override": self.override_kind}}));
                    },
                    // an echo of a show of ours the person has chosen past (a remount answered after their next tab) is not KiCad's choice
                    Echo::ChosenPast => if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                        eprintln!("GPUI_LOG {}", json!({"kicad_active_not_followed": {"active": act, "why": "the echo of a show of ours the person chose past", "tab": self.tab()}}));
                    },
                }
            }
        }
        if info["mode"] == "fork" && self.info["mode"] != "fork" { if let Some(c) = self.container { nc::grab_click(c, false); } }
        if info["frames"] != self.info["frames"] {
            if let Some(c) = self.container { self.frames = nc::frames(c); }
            self.placed = None; self.unmapped_since = None; self.remounts = None;
        }
        // macOS: the reserved chords pressed in KiCad come through the hub (its window cannot post to ours): queued as the events the
        // other platforms read from the window system; a session's earlier chords are never replayed
        #[cfg(target_os = "macos")]
        for k in info["keys"].as_array().into_iter().flatten().filter_map(|k| Some((k[0].as_u64()?, k[1].as_u64()?))) {
            if info["pid"] != self.info["pid"] || self.info["keys"].as_array().is_some_and(|old| old.iter().any(|o| o[0].as_u64() == Some(k.0))) { continue }
            if let Some(chord) = nc::reserved_chord_index(k.1 as usize) { nc::push_key(&nc::mac_chord(chord)); }
        }
        match (info["state"] == "starting", self.starting_since) {
            (true, None) => self.starting_since = Some(std::time::Instant::now()),
            (false, Some(_)) => { self.starting_since = None; self.starting_said = 0; }
            _ => {}
        }
        self.info = info;
        // the frame on show closed in KiCad: never a wait for it ("Starting KiCad…" for ever, lane M's Cmd+W)
        if let Some((k, next)) = closed {
            eprintln!("GPUI_LOG {}", json!({"kicad_frame_closed": k, "to": next}));
            match next {
                Some(to) => { self.override_kind = None; self.show_kind_inner(&to, ShowBy::Deliberate, cx); self.edit_key = None; cause = "the frame shown closed in KiCad: the page's own editor".into(); } // i18n-ok: a debug log cause
                None => cx.emit(PaneFrameClosed),
            }
        }
        if kicad_closed { eprintln!("GPUI_LOG {}", json!({"kicad_closed_by_person": self.project})); cx.emit(PaneKicadClosed); }
        self.note_tab(&was_tab, &cause, cx);
        cx.notify();
    }
    pub fn matches(&self, info: &Value) -> bool {
        let p = info["project"].as_str().unwrap_or("");
        // the hub's own name for this pane's project, from its attach reply: the .kicad_pro may sit below the folder the viewer named
        // (a repository whose board is in boards/<name>/), so the viewer's path alone did not match (Nov 11, SOT23_Card)
        if !self.bound.is_empty() && norm_path(p) == norm_path(&self.bound) { return true }
        let root = info["root"].as_str().unwrap_or("");
        (!p.is_empty() && norm_path(path_stem(p)) == norm_path(path_stem(&self.project)))
            || (!root.is_empty() && (norm_path(root) == norm_path(&self.project) || (!self.root.is_empty() && norm_path(root) == norm_path(&self.root))))
    }
    pub fn needs_sync_open(&self, hub_open: &str, pressed_open: Option<&str>) -> bool {
        pressed_open.map_or(hub_open != self.last_hub_open, |p| p != self.open)
    }
    pub fn sync_hub_open(&mut self, hub_open: &str, pressed_open: Option<&str>, cx: &mut Context<Self>) {
        if let Some(next) = hub_open_step(&self.open, &mut self.last_hub_open, hub_open, pressed_open).map(str::to_string) {
            self.set_open_by(&next, "hub open (sync_hub_open)", cx); // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
        }
    }
    /// The rail moved to another page: show its editor (the hub opens it when KiCad has not yet).
    pub fn set_open(&mut self, open: &str, cx: &mut Context<Self>) { self.set_open_by(open, "rail page (set_open)", cx) } // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
    pub fn set_open_by(&mut self, open: &str, cause: &str, cx: &mut Context<Self>) {
        // a page with no editor of its own never moves KiCad (rail_frame)
        if rail_frame(open).is_none() { return }
        let was_tab = self.tab(); self.set_open_inner(open, cx); self.note_tab(&was_tab, cause, cx);
    }
    fn set_open_inner(&mut self, open: &str, cx: &mut Context<Self>) {
        if self.open == open && self.override_kind.is_none() { return }
        self.chosen();
        self.open = open.to_string();
        self.override_kind = None;
        self.unmapped_since = None;
        let kind = frame_for(open);
        // KiCad was closed (or failed): the rail's page starts it again, instead of a "stopped" refusal from show
        if self.attached && matches!(self.info["state"].as_str(), Some("stopped" | "failed")) { self.reattach(); }
        else if self.attached && self.locally_shown(kind) {
            self.placed = None;
            // KiCad has it hidden (the hub's show of another frame hid it): told to show it too, or GTK can take the native map back
            if kicad_hides(&self.info, kind) { self.pending_show = pending_for(self.info["active"].as_str(), kind); self.show_rpc(json!({"project": self.project, "frame": kind, "focus": self.keys})); }
        }
        else if self.attached {
            self.pending_show = pending_for(self.info["active"].as_str(), kind);
            self.show_rpc(json!({"project": self.project, "frame": kind, "focus": self.keys}));
        }
        cx.notify();
    }
    /// The editor an attach asks KiCad for: the rail page's, or the Simulator when the pane was opened on it (the rail's Simulation):
    /// KiCad then opens only that (and the schematic it needs, hidden), not the page's board first.
    fn attach_kind(&self) -> &'static str { if self.override_kind.as_deref() == Some(SIM) { SIM } else { frame_for(&self.open) } }
    /// The rail's Simulation: the pane on KiCad's Simulator (before the pane is attached: its first editor).
    pub fn open_simulation(&mut self, cx: &mut Context<Self>) {
        // the built-in editor has no Simulator: never its schematic under that name
        if self.native { return }
        if self.container.is_none() { let was_tab = self.tab(); self.override_kind = Some(SIM.into()); self.note_tab(&was_tab, "rail Simulation", cx); cx.notify(); return } // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
        // (its attach is on its way with the page's editor: asked again, for the Simulator)
        if !self.attached { let was_tab = self.tab(); self.override_kind = Some(SIM.into()); self.note_tab(&was_tab, "rail Simulation", cx); self.placed = None; self.reattach(); cx.notify(); return } // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
        if self.tab() == SIM && !missing_frame(&self.info, SIM) { return }
        if self.tab() == SIM { self.edit_again(cx); return }
        self.show_kind_by(SIM, "rail Simulation", cx); // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
    }
    /// The passive grab that turns a click on the unfocused editor into the keyboard for it: stock KiCad only. The fork takes the keyboard on
    /// its own click (and says so with `_BACKPLANE_FOCUS`); a grab there froze the click until the pane's next tick replayed it, after the
    /// button was up, and KiCad dropped the keys until a second click (one click must do).
    fn grab_click(&self, c: u64, on: bool) {
        nc::grab_click(c, on && self.info["mode"] != "fork");
        // Windows, fork: the input shield over the pane while Backplane has the keys (F3)
        nc::shield(c, on && cfg!(windows) && self.info["mode"] == "fork");
    }
    /// KiCad's frames moved into a new container in the window `t` (and the hub told), before the window they were in goes away: a window's
    /// destruction takes its children with it, and KiCad's would be among them. Also how a pane goes back in from its own window.
    /// Reconcile the unified cross-platform lifecycle state machine and apply any transition side effects.
    fn sync_lifecycle(&mut self, host_visible: bool) -> lc::LifecycleTransition {
        let info = self.seen_info();
        let have_frame = self.want().is_some();
        let input = LifecycleInput {
            platform: Some(lc::Platform::current()),
            attached: self.attached,
            has_container: self.container.is_some(),
            popped_out: self.popped_out,
            in_page: self.in_page,
            host_visible,
            markup_open: self.markup_open,
            covered_by_overlay: self.mac_covered,
            mac_full: self.mac_full,
            mac_buried: self.mac_buried,
            lock_asked: lock_asked(&self.info),
            have_frame,
            adrift: self.is_adrift(),
            windows_unattached: embed_unattached(&info, have_frame, self.frames.is_empty(), self.unshown_asks, cfg!(windows)),
            stock_windows: cfg!(windows) && info["mode"] == "stock",
            closing_pid: self.closing_pid.is_some(),
            hub_state: info["state"].as_str().unwrap_or("").to_string(),
        };
        let t = self.lifecycle.reconcile(&input);
        if t.changed && std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
            eprintln!("GPUI_LOG {}", json!({"kicad_lifecycle": self.lifecycle.as_json(), "prev": t.prev.name(), "project": self.project}));
        }
        if t.cancel_pending_handin {
            self.want_keys = false;
        }
        if t.release_keyboard && self.keys {
            if t.focus_host {
                nc::focus(self.toplevel);
            }
            self.keys = false;
            nc::grab_escape(self.toplevel, false);
            self.note_keys(false);
            if let Some(c) = self.container {
                self.grab_click(c, true);
            }
        }
        t
    }

    pub fn rehome(&mut self, t: u64) {
        let Some(old) = self.container else { return };
        if t == self.toplevel { return }
        let Some(new) = nc::container_for(t, &self.project) else { return };
        // off screen for the Linux focus proxy before the old container goes: the old window would else redirect with no frame in it until
        // the next tick (as detach() does)
        if let Some((tk, k)) = self.screen_key.take() { nc::note_pane_on_screen(tk, k, false); }
        if new != old { nc::move_frames(old, new); nc::destroy(old); }
        self.toplevel = t; self.container = Some(new); self.placed = None; self.unmapped_since = None; self.last_root = (i32::MIN, 0);
        self.popped_out = self.home != 0 && t != self.home;
        self.host_sent = None; self.host_unsent = true; self.mac_raise = RaiseState::default(); self.mac_buried = false; self.mac_show_held = None; self.mac_win_frame = None; self.last_pane_px = None;
        // the editor in another window now (popped out, or back in): its keys are handed in when it is placed there
        // (bp9 Nov 15: set at open_window, the old window's next frame used the request before the move, and the editor
        // in the new window never got the keys)
        self.chose("rehome"); self.ask_keys(false); // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
        self.grab_click(new, !self.keys);
        self.sync_lifecycle(true);
        self.reattach();
    }
    /// The hub's `kicad.reload.<digest>`: this project's waiting files, if it is this pane's.
    pub fn set_reload(&mut self, v: Value, cx: &mut Context<Self>) {
        if !self.matches(&v) { return }
        let c: Vec<String> = v["conflicts"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect();
        if c != self.conflicts { self.conflicts = c; cx.notify(); }
    }
    /// The hub's `kicad.coedit.<digest>`: live agent editing state, waiting-on-unsaved prompt, and co-edit notices.
    pub fn set_coedit(&mut self, v: Value, cx: &mut Context<Self>) {
        if !self.matches(&v) { return }
        if v != self.coedit {
            if v["waiting_unsaved"] != true { self.save_failed.clear(); }
            self.coedit = v; cx.notify();
        }
    }
    /// Save the person's modified documents as `Who::Person`, immediately handing keyboard focus back to KiCad. The banner stays until the hub
    /// says that they are saved (`set_coedit`), or says why not (`save_refused`).
    pub fn save_continue(&mut self, cx: &mut Context<Self>) {
        self.save_failed.clear();
        self.rpc("editor.kicad.save_continue", json!({"project": self.project}));
        self.give_keys(cx);
    }
    /// The hub could not save them: the banner says so, as the file still has not what the person sees.
    pub fn save_refused(&mut self, why: String, cx: &mut Context<Self>) { self.save_failed = why; cx.notify(); }
    /// Keep editing without saving: dismiss the waiting-on-unsaved banner while preserving unsaved-edit protection, immediately handing keyboard focus back to KiCad.
    pub fn coedit_keep(&mut self, cx: &mut Context<Self>) {
        if let Some(o) = self.coedit.as_object_mut() { o.insert("waiting_unsaved".into(), json!(false)); }
        self.rpc("editor.kicad.coedit_keep", json!({"project": self.project}));
        self.give_keys(cx);
    }
    /// Dismiss the current co-edit notice chip in the strip.
    pub fn dismiss_coedit_notice(&mut self, seq: u64, cx: &mut Context<Self>) {
        self.coedit_dismissed_seq = seq;
        cx.notify();
    }
    /// The hub's `kicad.progress.<digest>`: this project's running jobs, if it is this pane's.
    pub fn set_progress(&mut self, v: Value, cx: &mut Context<Self>) {
        if !self.matches(&v) { return }
        let j = v["jobs"].as_array().cloned().unwrap_or_default();
        if j != self.jobs { self.jobs = j; cx.notify(); }
    }
    /// The jobs the strip draws: of an editor that is up. The hub has no state for Backplane-eCAD, which is up while the pane has it.
    fn jobs_now(&self) -> Vec<Value> {
        #[cfg(feature = "kicad-blood")]
        let blood = self.blood.is_some();
        #[cfg(not(feature = "kicad-blood"))]
        let blood = false;
        if blood || self.info["state"] == "ready" { self.jobs.clone() } else { Vec::new() }
    }
    /// The person dismissed KiCad's notice in the pane: hidden here (the hub keeps it for an agent that asks).
    pub fn dismiss_notice(&mut self, id: u64, cx: &mut Context<Self>) {
        #[cfg(feature = "kicad-blood")]
        if let Some(editor) = &self.blood { return editor.update(cx, |e, _| e.notice = None) }
        let _ = cx;
        self.rpc("editor.kicad.notice.dismiss", json!({"project": self.project, "id": id}));
    }
    /// The notice in the strip: KiCad's, from the hub, or Backplane-eCAD's own.
    pub fn notice(&self, cx: &gpui::App) -> Option<(u64, String)> {
        #[cfg(feature = "kicad-blood")]
        if let Some(editor) = &self.blood { return editor.read(cx).notice.clone().map(|text| (0, text)) }
        let _ = cx;
        open_notice(&self.info)
    }
    /// The × on a job's bar.
    pub fn cancel_job(&mut self, id: u64) { self.rpc("editor.kicad.cancel", json!({"project": self.project, "id": id})); }
    /// The person's answer to a file changed on disk (Keep yours / Reload), for every waiting file.
    pub fn resolve(&mut self, choice: &str, cx: &mut Context<Self>) {
        // the row stays until the hub says that the file is settled (`set_reload`)
        for f in self.conflicts.clone() { self.rpc("editor.kicad.resolve", json!({"project": self.project, "file": f, "choice": choice})); }
        cx.notify();
    }
    /// The main window's native handle (the pane's first home).
    pub fn home(&self) -> u64 { self.home }
    /// A tab pressed: that editor in the pane (KiCad opens it when it has not yet); the rail's page stays as it is.
    /// The embedded KiCad can show Gerbers in its GerbView (bp.13: `embed-gerbview`, from its GetCapabilities).
    pub fn can_gerbview(&self) -> bool { self.info["embed_caps"].as_array().is_some_and(|a| a.iter().any(|c| c == "embed-gerbview")) }
    /// Gerbers (a `.gbrjob` for all its layers, or Gerber and drill files) opened in the embedded GerbView and shown in the pane: the
    /// "Open in GerbView" entry point. Its tab then switches back to it like the editors'.
    pub fn open_gerbers(&mut self, files: &[String], cx: &mut Context<Self>) -> bool {
        #[cfg(feature = "kicad-blood")]
        if self.native {
            if files.is_empty() { return false }
            let was_tab = self.tab(); self.override_kind = Some(super::kicad_blood_embed::GERBERS.into()); self.note_tab(&was_tab, "open_gerbers", cx); // i18n-ok: a debug log cause
            self.want_gerbers = files.to_vec(); // sent when the editor is drawn (render): it may not be there yet
            cx.notify(); return true
        }
        if !self.attached || !self.can_gerbview() || files.is_empty() { return false }
        let was_tab = self.tab(); self.override_kind = Some("GERBVIEW".into()); self.note_tab(&was_tab, "open_gerbers", cx); self.placed = None; self.pending_show = Some("GERBVIEW".into()); // i18n-ok: wire frame kind
        self.show_rpc(json!({"project": self.project, "frame": "GERBVIEW", "document": files.join("\n")})); // i18n-ok: wire frame kind
        cx.notify(); true
    }
    /// The person is working in KiCad's canvas (a button down over it: a pan, a drag, a click): the hub hears it at most every 500 ms,
    /// so its automatic checks wait for the gesture to end rather than take KiCad's UI thread mid-way.
    fn busy_in_kicad(&mut self) {
        if self.busy_sent.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(500)) { return }
        self.busy_sent = Some(std::time::Instant::now());
        self.rpc("editor.kicad.touched", json!({"project": self.project}));
    }
    /// open_gerbers now if it can, else as soon as the pane is attached and KiCad ready (the tick); dropped if KiCad then has no GerbView.
    pub fn open_gerbers_soon(&mut self, files: &[String], cx: &mut Context<Self>) {
        if !self.open_gerbers(files, cx) { self.want_gerbers = files.to_vec(); cx.notify(); }
    }
    pub fn show_kind_by(&mut self, kind: &str, cause: &str, cx: &mut Context<Self>) { self.show_kind_as(kind, cause, ShowBy::Deliberate, cx) }
    /// The same show, saying who chose it: the person's (Deliberate: a tab, a key, the rail) hands KiCad the keyboard; the hub's or an
    /// agent's (Automatic: an agent's viewer_show, issue 1355) switches the frame and leaves the keyboard where it is (KiCad keeps it
    /// if it had it, as a rail page switch does). The same idea as the attach's `Deliberate` / `Automatic`.
    pub fn show_kind_as(&mut self, kind: &str, cause: &str, by: ShowBy, cx: &mut Context<Self>) {
        let was_tab = self.tab(); self.show_kind_inner(kind, by, cx); self.note_tab(&was_tab, cause, cx);
    }
    fn show_kind_inner(&mut self, kind: &str, by: ShowBy, cx: &mut Context<Self>) {
        if by.takes_keys() { self.chose("show_kind"); self.ask_keys(true); } // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
        self.chosen();
        // the person's own choice while KiCad opens a library editor: the hub does not put that editor on show over it when it comes
        // (another frame than the one on show: a re-click of the tab on show is no choice)
        if by.takes_keys() && opening_of(&self.info).is_some() && kind != self.tab() { self.rpc("editor.kicad.chose", json!({"project": self.project, "frame": kind})); }
        if kind == frame_for(&self.open) { self.override_kind = None; } else { self.override_kind = Some(kind.to_string()); }
        self.placed = None;
        if self.attached && matches!(self.info["state"].as_str(), Some("stopped" | "failed")) { self.reattach(); }
        else if self.attached && self.locally_shown(kind) {
            if kicad_hides(&self.info, kind) { self.pending_show = pending_for(self.info["active"].as_str(), kind); self.show_rpc(json!({"project": self.project, "frame": kind})); }
        }
        else if self.attached { self.pending_show = pending_for(self.info["active"].as_str(), kind); self.show_rpc(json!({"project": self.project, "frame": kind})); }
        cx.notify();
    }
    /// bp.10+ local map: `kind`'s frame is one KiCad has shown or pre-warmed, so the client maps it itself and asks KiCad nothing. A hub
    /// ShowFrame here hid the other frames in KiCad while the client was mapping them (a quick Board, 3D, Board left the board's Show a
    /// no-op until the hub's re-show ~0.9 s later).
    /// Not on Windows: there a frame shown only by the client (`ShowWindowAsync`) kept its canvas unpainted, showing the board's pixels
    /// under the Schematic Editor's toolbars (bp.10 and bp.12 alike), so the hub's ShowFrame still switches it.
    /// Every `editor.kicad.show` the pane sends goes through here: numbered (`seq`), and the hub says that number with the change of
    /// KiCad's active frame it makes (`active_by`, `on_active`).
    pub(super) fn show_rpc(&mut self, mut params: Value) {
        params["seq"] = json!(next_seq());
        self.rpc("editor.kicad.show", params);
    }
    /// The person chose a tab (the rail's page, a tab, a key): later than every show sent before it (`on_active`).
    fn chosen(&mut self) { self.chosen_at = next_seq(); }
    fn locally_shown(&self, kind: &str) -> bool {
        !cfg!(windows) && self.info["mode"] == "fork" && self.info["local_map"] == true
            && pick_local(kind, &self.info, &self.frames, &self.ever_shown).is_some_and(|x| self.ever_shown.contains(&x))
    }
    pub fn tab(&self) -> String { self.wanted_kind().to_string() }
    /// Publishes `PaneTab` on change only so the right rail lights the pane's wanted frame at once
    /// (which can be ahead of KiCad while `pending_show` is set), and under `BACKPLANE_KICAD_DEBUG`
    /// logs one line with its cause (click, shortcut, hub's active frame, rail, script).
    fn note_tab(&self, was: &str, cause: &str, cx: &mut Context<Self>) {
        let Some(now) = tab_change(was, self.wanted_kind()) else { return };
        cx.emit(PaneTab);
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_none() { return }
        let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
        eprintln!("GPUI_LOG {}", json!({"kicad_tab": {"epoch_ms": epoch, "from": was, "to": now, "cause": cause, "open": self.open, "override": self.override_kind, "hub_active": self.info["active"], "pending_show": self.pending_show}}));
    }
    /// Whether the pane needs `set_light(light, cx)` called (polarity changed or not yet synced).
    pub fn needs_theme_sync(&self, light: bool) -> bool { theme_sync_needed(self.light, light, self.theme_sent) }
    /// Backplane's theme: KiCad follows it (the fork switches live; stock KiCad keeps its own).
    pub fn set_light(&mut self, light: bool, cx: &mut Context<Self>) {
        if !theme_sync_needed(self.light, light, self.theme_sent) { return }
        self.light = light; self.theme_sent = true;
        #[cfg(feature = "kicad-blood")]
        if let Some(editor) = &self.blood { editor.update(cx, |view, cx| view.dress(light, cx)); }
        if self.attached || !self.project.is_empty() {
            let pid = self.info["pid"].as_u64().unwrap_or(0);
            if should_send_theme_rpc(self.last_theme_sent, pid, light) {
                if pid != 0 { self.last_theme_sent = Some((pid, light)); }
                self.rpc("editor.kicad.theme", json!({"project": self.project, "mode": theme_mode_str(light)}));
            }
        }
        cx.notify();
    }
    /// The hub's state with KiCad's dialogs as this window sees them on screen (a modal one stops KiCad's events, so the hub may not know yet).
    /// The first Edit on a KiCad already running (pre-warmed): until its frame is mapped here and has painted, the pane draws nothing of
    /// its own and the page keeps the viewer's picture under it (lane A, batch 8 undo runs; bp.12.4, batch 7 and 8 alike: the attach's round
    /// trip and KiCad's first paint showed the pane's navy for ~50 ms, one blank frame on every first Edit). A cold start says Starting KiCad…
    pub fn handoff(&self) -> bool {
        if self.native || self.handoff_over || self.info["state"] != "ready" { return false }
        // the hand-over e2e: BACKPLANE_GPUI_TEST_HANDOFF_MIN_MS holds it at least that long (a click and keys inside it, with KiCad mapped)
        if std::env::var("BACKPLANE_GPUI_TEST_HANDOFF_MIN_MS").ok().and_then(|v| v.parse::<u64>().ok()).is_some_and(|ms| self.born.elapsed() < std::time::Duration::from_millis(ms)) { return true }
        if self.born.elapsed() >= HANDOFF_MAX { return false }
        let Some((at, w)) = self.handoff_placed else { return true };
        let drawn_event = self.info["embed_caps"].as_array().is_some_and(|a| a.iter().any(|c| c == "embed-frame-drawn"));
        handoff_holds(drawn_event, self.info["drawn"].as_array().is_some_and(|d| d.iter().any(|x| x.as_u64() == Some(w))), at.elapsed())
    }
    fn end_handoff(&mut self, cx: &mut Context<Self>) {
        if self.handoff_over { return }
        self.handoff_over = true;
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
            let drawn = self.handoff_placed.is_some_and(|(_, w)| self.info["drawn"].as_array().is_some_and(|d| d.iter().any(|x| x.as_u64() == Some(w))));
            eprintln!("GPUI_LOG {}", json!({"kicad_handoff_end_ms": self.born.elapsed().as_millis() as u64, "placed_ms": self.handoff_placed.map(|(t, _)| t.duration_since(self.born).as_millis() as u64), "drawn_event": drawn}));
        }
        cx.emit(PaneShown); cx.notify();
    }
    pub fn seen_info(&self) -> Value {
        let mut i = self.info.clone();
        if let Some(t) = self.starting_since { i["starting_for_s"] = json!(t.elapsed().as_secs()); }
        if !self.dialogs_open.is_empty() && i["dialogs"].as_array().map_or(true, |d| d.is_empty()) { i["dialogs"] = json!(self.dialogs_open); }
        i
    }
    fn wanted_kind(&self) -> &str { self.only.unwrap_or_else(|| self.override_kind.as_deref().unwrap_or_else(|| frame_for(&self.open))) }
    /// The editor this pane is on has a window of its own: the pane says so and shows nothing of it.
    pub(super) fn is_away(&self) -> bool { self.apart.contains(&self.wanted_kind()) }
    /// The windows of KiCad's that this pane maps and unmaps: never one that another pane has.
    fn mine(&self) -> Vec<u64> { super::kicad_parts::mine(&self.ever_shown, &self.info, self.only, &self.apart) }
    /// Whether KiCad has the keyboard, for the whole client: in this pane or in another.
    fn note_keys(&self, on: bool) {
        static PANES: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        let mut panes = PANES.lock().unwrap_or_else(|e| e.into_inner());
        let me = self.container.unwrap_or(0);
        panes.retain(|p| *p != me);
        if on && me != 0 { panes.push(me); }
        nc::note_pane_keys(!panes.is_empty());
    }
    /// The keyboard is in a window of KiCad's that is no pane's: a dialog.
    fn keys_in_dialog(&self, c: u64) -> bool {
        self.info["mode"] == "fork" && super::kicad_parts::dialogs_of(c, self.only.is_some())
            && nc::focus_in_pid(self.info["pid"].as_u64().unwrap_or(0) as u32) && !nc::has_focus(c) && !nc::focus_in_other_part(c)
    }
    /// The person took the editor: the hub then refuses an agent's save while anything is unsaved (kicad/embed.rs `Unsaved`).
    fn touched(&self) { self.rpc("editor.kicad.touched", json!({"project": self.project})); }
    /// What a comment is made on: the project and the editor on show (PCB or SCH; the 3D view comments on its board), when one is.
    pub fn comment_target(&self) -> Option<(String, &'static str)> {
        if self.is_away() { return None }
        // Backplane-eCAD has no window of KiCad's to look for: it is here once it was drawn
        #[cfg(feature = "kicad-blood")]
        let here = self.blood.is_some();
        #[cfg(not(feature = "kicad-blood"))]
        let here = false;
        if !here { self.want()?; }
        let p = if self.bound.is_empty() { self.project.clone() } else { self.bound.clone() };
        Some((p, if self.wanted_kind() == "SCH" { "SCH" } else { "PCB" })) // i18n-ok: wire frame kinds
    }
    // The interactive markup plot owns the whole pane. A full-size overlay
    // is otherwise treated as a modal backdrop and cut out around its buttons.
    pub fn markup_overlay(&mut self, open: bool) {
        if self.markup_open == open { return }
        self.markup_open = open;
        if open {
            self.turned_to_backplane(TurnedTo::Overlay);
            self.hold_keys(true);
        } else {
            self.release_hold();
            // Placement gives focus back once the native frame is mapped.
            if self.in_page { self.ask_keys(false); }
        }
    }
    /// One of Studio's top menus opened or closed. Linux: KiCad stays on show round the menu (`menu_shows_board`) and takes no pointer
    /// meanwhile, so a press on the board is Backplane's and closes the menu. `others`: something else of Backplane's holds the keyboard now.
    /// Windows and macOS are as they were: there this is not tried yet.
    pub fn set_menu_open(&mut self, on: bool, others: bool, cx: &mut Context<Self>) {
        if !cfg!(target_os = "linux") || self.native { return }
        // (asked every frame: an editor that came while the menu was open is held too)
        if self.menu_open == on && !(on && self.container.is_some_and(|c| !nc::is_input_off(c))) { return }
        self.menu_open = on;
        if on { self.hold_keys(true); } else if !others && !self.markup_open { self.release_hold(); }
        cx.notify();
    }
    /// Backplane's window over the editor has the keyboard (`on`): the editor takes no pointer input meanwhile, so the keys typed with the pointer
    /// resting over it come to Backplane (native_child `input_off`).
    pub fn hold_keys(&mut self, on: bool) {
        let Some(c) = self.container else { return };
        nc::input_off(c, on);
        if on && self.keys { nc::focus(self.toplevel); self.keys = false; nc::grab_escape(self.toplevel, false); self.grab_click(c, true); }
    }
    /// Whether the keyboard came from KiCad just now: a reserved key pressed there went to Backplane's own action (an overlay it opens
    /// gives the keyboard back to KiCad when it is dismissed: `Backplane::kicad_lend`, `kicad_return`).
    pub fn lent_recently(&self) -> bool { self.lent_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(1500)) }
    /// The pointer's input given back to the editor (`hold_keys` took it), the keyboard left where it is.
    pub fn release_hold(&mut self) { if let Some(c) = self.container { nc::input_off(c, false); } }
    /// The keyboard back to the editor on show (a comment posted or cancelled), as a click on it gives it.
    pub fn give_keys(&mut self, cx: &mut Context<Self>) {
        // a view of this window: `render` focuses it
        if self.native { self.want_keys = true; return cx.notify() }
        self.release_hold();
        let Some(c) = self.container else { return };
        let Some(w) = editor_focus_target(self.in_page, self.want()) else { return };
        self.grab_click(c, false);
        #[cfg(not(target_os = "macos"))]
        nc::focus(w);
        // macOS: consent, then ShowFrame{focus}, so KiCad's canvas has the keys (activating KiCad from here focused a toolbar field)
        #[cfg(target_os = "macos")]
        self.mac_hand_in(w);
        self.keys = true; nc::grab_escape(self.toplevel, true); cx.notify();
    }
    /// macOS: the keyboard to KiCad's frame `w` (nc::yield_to), and KiCad's show of it with the focus where that is what gives it (`hand_in_shows`).
    #[cfg(target_os = "macos")]
    fn mac_hand_in(&mut self, w: u64) {
        nc::yield_to(w);
        if hand_in_shows(nc::linked(), self.info["active"].as_str(), self.wanted_kind()) { self.show_rpc(json!({"project": self.project, "frame": self.wanted_kind(), "focus": true})); }
    }
    /// BACKPLANE_KICAD_DEBUG: one line each time the pane places KiCad's native window (Linux and Windows; macOS says `kicad_host_push`):
    /// `kicad_place` the pane's rect (null: taken off screen), `visible`, `changed` (the rect differs from the last placement's; false: the
    /// same rect again), `frame` the window shown and `frame_changed`, its `kind`, `container`, `local` (the client maps the frames itself),
    /// `why` (layout, shown: a re-place at the same rect that only maps the frame (Linux), kept: an Edit back into the kept container,
    /// leave: View or another thread), `at_ms`. `changed` / `frame_changed` compare with the last placement actually made (`last_place`;
    /// before, with `placed`, which the pane resets to force a re-place: every such re-place read `changed: true` at an identical rect).
    /// A frame switch at the same rect is `changed: false, frame_changed: true`; `noop: true` a re-place that found the frame already on
    /// show and the others unmapped and sent nothing (a gate counts effective placements as those without it). The X11 side's own sends
    /// are `kicad_place_notify`.
    fn log_place(&self, why: &str, c: u64, at: Option<nc::R>, show: Option<u64>, prev: Option<(Option<nc::R>, Option<u64>)>, local: bool, noop: bool) {
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_none() { return }
        let (pr, ps) = prev.unwrap_or((None, None));
        let kind = show.and_then(|w| self.frames.iter().find(|f| f.window == w)).map(|f| f.kind);
        eprintln!("GPUI_LOG {}", json!({"kicad_place": at.map(|r| [r.x, r.y, r.w, r.h]), "visible": at.is_some() && show.is_some(), "changed": pr != at,
            "frame": show, "frame_changed": ps != show, "kind": kind, "container": c, "local": local, "why": why, "noop": noop, "at_ms": crate::screens::kcomment::epoch_ms() as u64}));
    }
    /// This pane's frame on screen or not, for the Linux focus proxy (nc::note_pane_on_screen), under (top-level, `container`): the key
    /// last reported is taken back first when it changes (a rehome, a pop-out)
    fn report_screen(&mut self, container: u64, on: bool) {
        let (off, key) = screen_rekey(self.screen_key, (self.toplevel, container));
        if let Some((t, k)) = off { nc::note_pane_on_screen(t, k, false); }
        self.screen_key = Some(key);
        nc::note_pane_on_screen(key.0, key.1, on);
    }
    /// A pop-out or a retained pane on another page cannot own this window's keys.
    pub fn has_keyboard_in(&self, window: &Window) -> bool {
        self.keys && self.in_page && top_of(window) == Some(self.toplevel)
    }
    fn want(&self) -> Option<u64> { if self.is_away() || self.info.is_null() || (cfg!(windows) && self.info["mode"] == "stock") { return None } pick_local(self.wanted_kind(), &self.info, &self.frames, &self.ever_shown) }
    /// The editor interface went on or off (ui.rs, before the page is drawn): KiCad's frame around the pane, or exactly over it again.
    pub fn set_fit(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.fit == on { return }
        self.fit = on; self.fit_seen = None; self.fit_last = None; self.fit_run = (None, 0);
        if nc::fit_switch(on) { self.placed = None; self.last_place = None; }
        cx.notify();
    }
    /// A press in the editor interface's own bars that runs in KiCad: the person's act on the pane, and the keyboard to the canvas with it.
    pub fn from_bar(&mut self, cx: &mut Context<Self>) {
        self.chose("a press in the editor interface"); // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
        if self.dialogs_open.is_empty() { self.give_keys(cx); } // a dialog of KiCad's keeps the keyboard it has
    }
    /// What the canvas fit has now, for the test drivers: the frame, its insets and size.
    pub fn fit_state(&self) -> Value { self.fit_seen.map_or(Value::Null, |(k, i, s, _)| json!({"frame": k, "insets": [i.l, i.t, i.r, i.b], "size": [s.0, s.1]})) }
    /// Where the canvas is in the frame on show, ten times a second: a layout KiCad settled on (the same answer twice, 120 ms apart, at the
    /// size we asked for) is what the frame is placed by. A frame caught between two layouts is never used: its answer would grow the frame,
    /// whose next answer would grow it again.
    fn fit_tick(&mut self, cx: &mut Context<Self>) {
        if !self.fit { return }
        let Some((c, r, Some(k))) = self.last_place else { return };
        if Some(c) != self.container { return }
        let now = std::time::Instant::now();
        if self.fit_looked.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(60)) { return }
        self.fit_looked = Some(now);
        let Some((i, size)) = nc::canvas_insets(k) else { return };
        let (_, _, w, h) = nc::fitted_at(k, (0, 0), (r.w.max(1) as u32, r.h.max(1) as u32));
        if size != (w as i32, h as i32) || !i.sane() {
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_fit_wait": {"insets": [i.l, i.t, i.r, i.b], "size": [size.0, size.1], "want": [w, h]}})); }
            self.fit_seen = None; return
        }
        // A notice can arrive during a resize or a burst of panel changes. Remove
        // the crop immediately, even while further enlargement is throttled.
        // After dismissal the usual stability checks restore the canvas fit.
        let crop = i.crop();
        if crop != i {
            self.fit_seen = Some((k, i, size, now));
            self.fit_last = None;
            if nc::fit_of(k) != crop && nc::fit_set(k, crop) {
                self.placed = None;
                self.last_place = None;
                cx.notify();
            }
            return;
        }
        // the frame has another size than at the last correction and its canvas has not: KiCad has not laid it out yet (busy, or the frame
        // hidden). Read now, the difference would be taken for a panel and the frame grown by it, again and again
        let canvas = (size.0 - i.l - i.r, size.1 - i.t - i.b);
        if fit_stale(self.fit_last.filter(|l| l.0 == k).map(|l| (l.1, l.2)), size, canvas) { self.fit_seen = None; return }
        // a layout that never comes to rest is left as it is for a while
        if self.fit_run.0.is_some_and(|t| now.duration_since(t) > std::time::Duration::from_secs(5)) { self.fit_run = (None, 0); }
        if self.fit_run.1 >= 6 { return }
        match self.fit_seen {
            Some((k0, i0, s0, since)) if (k0, i0, s0) == (k, i, size) => {
                if now.duration_since(since) >= fit_rest(nc::fit_of(k), i) && nc::fit_set(k, i) {
                    self.fit_last = Some((k, size, canvas)); self.fit_run = (self.fit_run.0.or(Some(now)), self.fit_run.1 + 1);
                    if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_fit": self.fit_state()})); }
                    self.placed = None; self.last_place = None; self.fit_seen = None; cx.notify();
                } else if nc::fit_of(k) == i && now.duration_since(since) >= std::time::Duration::from_millis(120) {
                    // at rest where it should be: the correction is over, and a later layout is judged by itself
                    self.fit_last = None;
                }
            }
            _ => self.fit_seen = Some((k, i, size, now)),
        }
    }
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.fit_tick(cx);
        // Windows: Per-Monitor V2 DPI change triggers immediate async container + holder re-placement.
        if cfg!(windows) {
            let dg = nc::dpi_generation();
            if dg != self.last_dpi_gen {
                self.last_dpi_gen = dg;
                self.placed = None;
                cx.notify();
            }
        }
        // Windows: Backplane in front with nothing holding the keyboard (a jump away from the editor it was lent from) gets it
        if cfg!(windows) && !self.keys && self.toplevel != 0 { nc::keep_focus(self.toplevel); }
        #[cfg(target_os = "macos")]
        let host_vis = self.toplevel == 0 || nc::host_visible(self.toplevel);
        #[cfg(not(target_os = "macos"))]
        let host_vis = true;
        self.sync_lifecycle(host_vis);
        if !self.handoff_over && !self.handoff() { self.end_handoff(cx); }
        // past STARTING_SAY the pane's words change each second (what KiCad is doing, for how long)
        if let Some(t) = self.starting_since {
            let s = t.elapsed().as_secs();
            if s >= STARTING_SAY && s != self.starting_said { self.starting_said = s; cx.notify(); }
        }
        if let Some((popped, at)) = self.await_close {
            let activated = nc::activated_after_close(self.toplevel, popped);
            if !self.in_page {
                self.await_close = None;
            } else if activated || at.elapsed() >= std::time::Duration::from_millis(1000) {
                self.await_close = None;
                self.chose("popped window closed"); self.ask_keys(false); self.placed = None; // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                    eprintln!("GPUI_LOG {}", json!({"kicad_close_handin": {"path": if activated { "activated" } else { "timeout" }, "after_ms": at.elapsed().as_millis() as u64}}));
                }
                cx.notify();
            }
        }
        if self.in_page { self.note_keys(self.keys); }
        // the Linux focus proxy only where this pane's frame is on screen (in the page, placed): another viewer on show leaves the focus to it
        let on = pane_shows(self.in_page, self.last_place.map(|(_, r, s)| (r, s)));
        self.report_screen(self.container.unwrap_or(0), on);
        // the shield never re-raises while the F5 guard is armed (pre-warm or a hand-in being verified)
        let f5_armed = self.prewarm_guard.is_some() || self.verify_handin.is_some();
        if let Some(c) = self.container { nc::shield_tick(c, if cfg!(windows) && self.info["mode"] == "fork" && !(f5_armed && self.keys) { editor_focus_target(self.in_page, self.want()) } else { None }); }
        if let (true, Some(c)) = (std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() && cfg!(windows), self.container) {
            let d = nc::focus_debug(c);
            let now = (d["foreground"].as_u64().unwrap_or(0), d["focus"].as_u64().unwrap_or(0));
            if now != self.focus_seen { self.focus_seen = now; eprintln!("GPUI_LOG {}", json!({"kicad_focus_timeline": d})); }
        }
        if let Some((started, done, last_stray)) = self.prewarm_guard {
            let shown = self.wanted_kind();
            let built = ["SCH", "PCB"].iter().filter(|k| **k != shown).all(|k| self.info["frames"].as_array().is_some_and(|a| a.iter().any(|f| f["kind"].as_str() == Some(*k)))); // i18n-ok: wire frame kind enum names
            let done = done.or_else(|| built.then(std::time::Instant::now));
            // the cap does not run out while the pre-warm waits on KiCad's check (task_wait): the guard follows the pre-warm itself
            let held = self.info["task_wait"].as_str().is_some_and(|w| !w.is_empty());
            if done.is_some_and(|d| d.elapsed() > std::time::Duration::from_secs(2)) || (started.elapsed() > std::time::Duration::from_secs(60) && !held) {
                self.prewarm_guard = None;
            } else {
                let mut last = last_stray;
                if let (true, Some(w)) = (self.keys, editor_focus_target(self.in_page, self.want())) {
                    if let Some((stray, title)) = nc::invisible_kicad_foreground(w).filter(|(s, _)| !(library_editor(&self.info, *s) || self.frames.iter().any(|f| f.window == *s && matches!(f.kind, "SYMBOL_EDITOR" | "FOOTPRINT_EDITOR")))) { // i18n-ok: wire frame kind enum names
                        if stray != last_stray {
                            last = stray;
                            eprintln!("GPUI_LOG {}", json!({"kicad_stray_foreground": {"frame": w, "stray": stray, "own_frame": self.info["frames"].as_array().into_iter().flatten().any(|f| f["xid"].as_u64() == Some(stray)) || self.frames.iter().any(|f| f.window == stray), "stray_kind": self.info["frames"].as_array().into_iter().flatten().find(|f| f["xid"].as_u64() == Some(stray)).map(|f| f["kind"].clone()).or_else(|| self.frames.iter().find(|f| f.window == stray).map(|f| json!(f.kind))), "hub_active": self.info["active"], "title": title, "during": "prewarm", "after_prewarm_request_ms": started.elapsed().as_millis() as u64}}));
                            nc::focus(w);
                        }
                    }
                }
                self.prewarm_guard = Some((started, done, last));
            }
        }
        if !self.want_gerbers.is_empty() && self.attached && self.info["state"] == "ready" {
            let f = std::mem::take(&mut self.want_gerbers);
            if !self.open_gerbers(&f, cx) { eprintln!("GPUI_LOG {}", json!({"gerbview": "not opened", "why": if self.can_gerbview() { "refused" } else { "no embed-gerbview" }})); }
        }
        // the pre-warm's 2 s are up: a frame drawn now sends it (after_frame), even when nothing else redraws the window
        // (not where the pre-warm waits for a placement: a redraw every tick would ask nothing and only cost frames)
        let idle_ok = idle_prewarm(cfg!(windows), self.info["embed_caps"].as_array().map(|a| a.iter().any(|c| c == "prewarm-keeps-focus")).unwrap_or(false));
        if idle_ok && on && self.info["pid"].is_u64() && self.prewarm.wake(std::time::Instant::now()) { cx.notify(); }
        let Some(c) = self.container else { return };
        self.gather(c, cx);
        // KiCad's dialogs come up over the window it was last used in: that pane looks after them
        let dialogs = super::kicad_parts::dialogs_here(c, self.keys, self.only.is_some());
        if !dialogs { self.dialogs_open.clear(); }
        if let Some(pid) = self.info["pid"].as_u64().filter(|p| *p > 0 && dialogs) {
            if self.info["mode"] == "fork" {
                nc::dialogs(pid as u32, c, self.toplevel);
                // what KiCad asks (a load-time notice, a question) comes up over its pane, not in the middle of the screen; and the hub is told
                // which are open (a modal one stops KiCad's API: no events, no pings), so the pane names it and KiCad is not called hung
                let over = match (&self.placed, self.last_root.0 != i32::MIN) { (Some((Some(at), _, _)), true) => nc::R { x: self.last_root.0, y: self.last_root.1, w: at.w, h: at.h }, _ => nc::R { x: 0, y: 0, w: 0, h: 0 } };
                let open = nc::centre_dialogs(pid as u32, over);
                // a dialog KiCad brought up while the keyboard was KiCad's (its frame, or another of its dialogs: a dialog of a dialog) is given
                // the keyboard; one that comes up while the person types in Backplane is left as the window manager places it (X11 only)
                if let Some(&w) = nc::take_new_dialogs().last() {
                    if nc::has_focus(c) || nc::focus_in_pid(pid as u32) { nc::activate(w); }
                    else if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_dialog_not_activated": w, "why": "the keyboard is not KiCad's"})); }
                }
                if open != self.dialogs_open { self.dialogs_open = open; self.rpc("editor.kicad.dialogs", json!({"project": self.project, "open": self.dialogs_open})); cx.notify(); }
            } else if self.only.is_none() && !cfg!(windows) && !nc::adopt(pid as u32, c, self.toplevel).is_empty() {
                self.placed = None; cx.notify();
            }
        }
        let f = nc::frames(c);
        if f != self.frames {
            let was_tab = self.tab();
            // If stock KiCad on Linux just opened Symbol Editor, Footprint Editor, or 3D Viewer from inside an editor, show it in the pane.
            if !cfg!(windows) && self.info["mode"] == "stock" {
                for nf in &f {
                    if !self.frames.iter().any(|of| of.window == nf.window)
                        && (matches!(nf.kind, "SYMBOL_EDITOR" | "FOOTPRINT_EDITOR") || (nf.kind == "PCB_3D" && self.open != "3d")) // i18n-ok: wire frame kind enum names
                    {
                        self.override_kind = Some(nf.kind.into());
                    }
                }
                let sync: Vec<Value> = f.iter().map(|nf| json!({
                    "kind": nf.kind,
                    "title": nf.title,
                    "modified": nf.title.trim_start().starts_with('*'),
                    "xid": nf.window,
                })).collect();
                self.rpc("editor.kicad.frames", json!({"project": self.project, "frames": sync}));
            }
            if let Some(ov) = &self.override_kind {
                let was_open = self.frames.iter().any(|x| x.kind == ov.as_str());
                if was_open && !f.iter().any(|x| x.kind == ov.as_str()) && !self.info["frames"].as_array().is_some_and(|a| a.iter().any(|x| x["kind"].as_str() == Some(ov.as_str()))) {
                    self.override_kind = None;
                }
            }
            self.frames = f; self.placed = None; self.remounts = None;
            self.note_tab(&was_tab, "X frames changed (stock new editor / overridden editor closed)", cx); // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
            cx.notify();
        }
        if let Some((Some(at), Some(show), _)) = &self.placed {
            nc::sync_root(c, *at, *show, &mut self.last_root);
        }
        let want = self.wanted_kind().to_string();
        // fork KiCad: if the placed frame stayed unmapped (e.g. cold-start wxGTK decor-extents deferral), ask the hub to remount it once cooldown passes.
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
            // what the check below sees, logged when it changes: one run names the precondition that keeps it from firing
            static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
            let placed = self.placed.as_ref().map(|(at, w, _)| json!({"at": at.is_some(), "window": w}));
            let visible = self.placed.as_ref().and_then(|(_, w, _)| *w).map(|w| json!({"mapped": nc::mapped(w), "frame_windows": self.frames.iter().map(|f| f.window).collect::<Vec<_>>()}));
            let line = json!({"kicad_unmapped_check": {"mode": self.info["mode"], "state": self.info["state"], "pending_show": self.pending_show, "placed": placed, "visible": visible, "want": &want, "hub_active": self.info["active"]}}).to_string();
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            if *last != line { eprintln!("GPUI_LOG {line}"); *last = line; }
        }
        if self.info["mode"] == "fork" && self.info["state"] == "ready" && self.pending_show.is_none() {
            if let Some((Some(_), Some(w), _)) = &self.placed {
                // (never while the pane itself is not on show: our window minimised or the pane's container hidden; that frame is hidden on
                // purpose, as are the pre-warm's frames, which are never the placed one)
                if nc::mapped(*w) == Some(false) && nc::mapped(c) == Some(true) { // visibility only, no pixel read (#1403)
                    let since = match self.unmapped_since {
                        Some((uw, t)) if uw == *w => t,
                        _ => { let now = std::time::Instant::now(); self.unmapped_since = Some((*w, now)); now }
                    };
                    // asked again on a backoff for as long as the frame stays hidden (remount_wait)
                    let asked = self.remounts.filter(|(rw, _)| rw == w).map_or(0, |(_, n)| n);
                    if since.elapsed() >= std::time::Duration::from_millis(800)
                        && self.poked.as_ref().map_or(true, |(k, t)| k != &want || t.elapsed() >= remount_wait(asked))
                    {
                        if asked == 3 && std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_remount_backoff": {"frame": &want, "window": w, "asked": asked}})); }
                        self.remounts = Some((*w, asked.saturating_add(1)));
                        self.poked = Some((want.clone(), std::time::Instant::now()));
                        self.unmapped_since = None;
                        self.placed = None;
                        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_remount": {"why": "placed frame stayed unmapped", "frame": &want, "asked": asked + 1, "hub_active": self.info["active"], "pending_show": self.pending_show}})); }
                        self.show_rpc(json!({"project": self.project, "frame": &want, "remount": true, "focus": self.in_page && self.keys}));
                    }
                } else {
                    // on show: a later hiding is asked about afresh
                    self.unmapped_since = None; self.remounts = None;
                }
            } else {
                self.unmapped_since = None;
            }
        } else {
            self.unmapped_since = None;
        }
        // fork KiCad: the wanted editor exists but KiCad never said it was shown (bp.10 deferred a frame's first show; the hub's frames were read
        // before it mapped), so there was nothing to place and nothing to remount: the pane stayed on the last editor (lane K: Schematic made
        // and never shown, the board left in the pane). Asked again after 1.2 s, then every 2 s while it lasts.
        let exists = self.info["frames"].as_array().is_some_and(|a| a.iter().any(|f| f["kind"].as_str() == Some(want.as_str())));
        if self.info["mode"] == "fork" && self.info["state"] == "ready" && self.pending_show.is_none() && exists && self.want().is_none() {
            let since = match &self.unshown_since { Some((k, t)) if *k == want => *t, _ => { let now = std::time::Instant::now(); self.unshown_since = Some((want.clone(), now)); now } };
            // KiCad started outside this pane (no container, or another one): attached again with the pane's container, once per KiCad;
            // a show would only show the frame in KiCad's own window (bp.13.3 first install: 750 shows in 21 minutes)
            let pid = self.info["pid"].as_u64().unwrap_or(0);
            // (the app sets reattached_for when it acts; one it held, its project not on screen, is asked again every 2 s until it acts)
            if self.is_adrift() && self.reattached_for != Some(pid) && since.elapsed() >= std::time::Duration::from_millis(1200)
                && self.adrift_held_at.map_or(true, |t| t.elapsed() >= std::time::Duration::from_secs(2)) {
                // the safety net never moves the keyboard (reattach_why); said once per KiCad (every ask with BACKPLANE_KICAD_DEBUG)
                let why = reattach_why(AdriftRoad::SafetyNet, true, false);
                if self.adrift_held_at.is_none() || std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                    eprintln!("GPUI_LOG {}", json!({"kicad_reattach": {"road": "adrift", "why": format!("{why:?}"), "pid": pid, "its_container": self.info["container"], "pane_container": self.container}}));
                }
                self.adrift_held_at = Some(std::time::Instant::now());
                cx.emit(PaneAdrift(why));
            // (never while adrift: a show cannot bring the frame into a pane its KiCad is not in; the re-attach above is the way)
            } else if !self.is_adrift() && since.elapsed() >= std::time::Duration::from_millis(1200)
                && self.poked.as_ref().map_or(true, |(k, t)| k != &want || t.elapsed() >= remount_wait(self.unshown_asks))
            {
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_unshown": want, "ms": since.elapsed().as_millis() as u64, "asked": self.unshown_asks})); }
                self.poked = Some((want.clone(), std::time::Instant::now()));
                self.unshown_asks = self.unshown_asks.saturating_add(1);
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_remount": {"why": "wanted frame exists but was never shown", "frame": &want, "hub_active": self.info["active"], "pending_show": self.pending_show}})); }
                self.show_rpc(json!({"project": self.project, "frame": &want, "remount": true, "focus": self.in_page && self.keys}));
            }
        } else {
            self.unshown_since = None; self.unshown_asks = 0;
        }
        // stock KiCad (Linux only): the wanted editor not open yet, asked for with its own shortcut (at most every 4 s; the fork opens it through ShowFrame)
        if !cfg!(windows) && self.info["mode"] == "stock" && pick(&want, &self.info, &self.frames).is_none() && self.poked.as_ref().map_or(true, |(k, t)| k != &want || t.elapsed().as_secs() >= 4) {
            if let Some((host, ks, m)) = nc::stock_opener(&want) {
                // the 3D viewer is the PCB editor's: open that first
                let (host, ks, m) = if host == "PCB" && !self.frames.iter().any(|f| f.kind == "PCB") { nc::stock_opener("PCB").unwrap() } else { (host, ks, m) }; // i18n-ok: wire frame kind enum names
                if let Some(w) = self.frames.iter().find(|f| f.kind == host).map(|f| f.window) { nc::poke(w, ks, m); self.poked = Some((want, std::time::Instant::now())); }
            }
        }
        // a click over the editor gives it the keyboard; a click anywhere else in the client's window gives it back
        // a KiCad dialog (its own top-level, outside the pane) has the keyboard: it stays there, Escape and all (lane D: Symbol Properties
        // could not be dismissed with Escape, the keyboard taken back to the frame and Backplane's window)
        #[cfg(target_os = "linux")]
        let dialog = if self.info["mode"] == "fork" {
            nc::focused_pid_window(self.info["pid"].as_u64().unwrap_or(0) as u32).filter(|_| dialogs && !nc::has_focus(c) && !nc::focus_in_other_part(c))
        } else { None };
        #[cfg(target_os = "linux")]
        let in_dialog = dialog.is_some();
        #[cfg(not(target_os = "linux"))]
        let in_dialog = self.keys_in_dialog(c);
        // a press on another top-level over the pane (a KiCad dialog, another program) is not the editor's: nothing is taken or given
        let target = editor_focus_target(self.in_page, self.want());
        let press = target.and_then(|w| nc::button_over(self.toplevel, c, w));
        let elsewhere = press.is_some() && target.is_some_and(nc::pointer_on_other_window);
        // a pane not in the page (another viewer on show: the Browser tab) takes no press: its frame's rectangle is where that viewer's
        // page now is, and a click there handed the keyboard to the hidden editor's frame, taking it from the page the person clicked
        // (the Browser's Chromium, a click in its page with a KiCad pane in the window: the keys went nowhere they were typed)
        if elsewhere || !self.in_page { self.press_focus = None; self.press_in = false; }
        if let (Some(w), false, false) = (target, in_dialog, elsewhere) {
            // BACKPLANE_KICAD_FOCUS_ON_PRESS: the old way (focus mid-press), to check a KiCad that must cope with it
            let fork = self.info["mode"] == "fork" && std::env::var_os("BACKPLANE_KICAD_FOCUS_ON_PRESS").is_none();
            match (press, nc::has_focus(c)) {
                (Some(true), false) if fork => { self.press_focus = Some(w); self.press_in = true; self.chose("press"); self.busy_in_kicad(); } // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
                (Some(true), false) => { nc::focus(w); self.press_in = true; self.chose("press"); self.busy_in_kicad(); } // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
                (Some(true), true) => { self.press_in = true; self.chose("press"); self.busy_in_kicad(); } // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
                // a press that began over the editor stays the editor's until it ends, however the layout moves under it: a drag in KiCad
                // that hits one of its DRC markers opens the Checks panel, the pane shrinks under the pointer, and the keyboard went to
                // Backplane mid-drag (lane B, Hubble: the person's next Escape closed the viewer and the editor with it)
                (Some(false), true) if !self.press_in && !self.press_gave_keys => nc::focus(self.toplevel),
                (None, false) => { self.press_in = false; self.press_gave_keys = false; if let Some(pw) = self.press_focus.take() { if pw == w { nc::restore_from_host(self.toplevel, w); } } }
                (None, true) => { self.press_in = false; self.press_gave_keys = false; self.press_focus = None; }
                _ => {}
            }
        }
        let mut has = nc::has_focus(c) || in_dialog;
        // Windows: focus outside KiCad is not Backplane taking the keys unless it is really Backplane's (its own thread
        // owns the foreground). The desktop or another app having it for a moment (runs S1w, S2w: SysListView32, the
        // desktop) flipped the pane to "Backplane has the keys" while KiCad still had them, and raised the shield.
        if cfg!(windows) && self.keys && !has && !nc::keys_really_backplanes(c) { has = true; }
        // Windows: while the pane pre-warms or a hand-in is being verified (the F5 windows), KiCad's keys moving to Backplane's
        // own window with no press in it is a pre-warmed frame's activation ending (Windows passes it on), not the person
        // taking them (run S7w): the hand-in is posted once more instead of flipping the state and raising the shield.
        // (a pane off the page takes no focus: #1470, the KiCad lead's rule, for this and the two below)
        if cfg!(windows) && self.in_page && self.keys && !has && (self.prewarm_guard.is_some() || self.verify_handin.is_some())
            && nc::backplane_press_ms_ago() > 600 && !self.unexplained_reposted {
            if let Some(w) = self.want() {
                self.unexplained_reposted = true;
                eprintln!("GPUI_LOG {}", json!({"kicad_unexplained_focus_loss": {"frame": w, "why": nc::focus_debug(c)}}));
                nc::focus(w);
                has = true;
            }
        }
        // Leaving a dialog for chat or another app is not a close. Restore only
        // when the previous dialog actually disappeared and the WM returned the
        // keys to this host. A Backplane click clears focused_dialog immediately.
        #[cfg(target_os = "linux")]
        if let Some(previous) = std::mem::replace(&mut self.focused_dialog, dialog.filter(|_| !self.dialogs_open.is_empty())) {
            if !has && self.in_page && nc::mapped(previous) != Some(true) {
                let parent = nc::open_dialogs(self.info["pid"].as_u64().unwrap_or(0) as u32).last().copied();
                if let Some(target) = parent.or_else(|| self.want()) {
                    has = nc::restore_from_host(self.toplevel, target);
                }
            }
        }
        // KiCad took the keyboard on a click (`_BACKPLANE_FOCUS`) and a window manager that focuses on click (i3) gave it straight back to
        // Backplane's window: the click was KiCad's, so is the keyboard (once, within moments of it)
        if !has && self.keys && self.in_page {
            if let Some((w, at)) = self.took.take() {
                if at.elapsed() < std::time::Duration::from_millis(600) && self.want() == Some(w) {
                    has = nc::restore_from_host(self.toplevel, w);
                }
            }
        }
        if has != self.keys && std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
            eprintln!("GPUI_LOG {}", json!({"kicad_keys_flip": {"to": has, "in_dialog": in_dialog, "has_focus": nc::has_focus(c), "why": nc::focus_debug(c)}}));
        }
        // an automatic pane: KiCad took the keyboard with no click, press or deliberate() of the person's. Said once, always (the rows fail on
        // this line; the trace is for the fork): never patched around here
        // macOS: a click in KiCad's frame goes to KiCad's window, never through ours (button_over has nothing to say there): KiCad
        // active within a second of a press, with the pointer over the pane, is the person's click, not KiCad taking the keyboard by
        // itself (#1198 lane's row C). A press anywhere else (Backplane's own window, another app) does not count.
        #[cfg(target_os = "macos")]
        if has && !self.keys && self.why == ShowBy::Automatic && nc::secs_since_press() < 1.0
            && nc::pointer_global().zip(self.host_sent).is_some_and(|((px, py), (x, y, w, h, _))| pointer_over((px, py), (x, y, w, h))) {
            self.chose("a press over the pane, macOS (KiCad's own window)"); // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
        }
        if has && !self.keys && self.why == ShowBy::Automatic && !self.auto_taken_said {
            self.auto_taken_said = true;
            eprintln!("GPUI_LOG {}", json!({"kicad_auto_keys_taken": {"frame": self.want(), "in_dialog": in_dialog, "has_focus": nc::has_focus(c), "why": nc::focus_debug(c), "after_ms": self.born.elapsed().as_millis() as u64}}));
        }
        if has != self.keys { self.keys = has; nc::grab_escape(self.toplevel, has); self.grab_click(c, !has); self.note_keys(has); if has { self.touched(); } cx.notify(); }
        if let Some(h) = self.info["holder"].as_u64().filter(|h| *h > 0 && *h != self.kept) { nc::keep(h); self.kept = h; }
        if self.in_page {
            for e in nc::events_for(c, self.toplevel) {
                // what reached Backplane from the editor (the e2e reads it: one click in KiCad, then a reserved chord, must arrive)
                eprintln!("GPUI_LOG {}", json!({"kicad_ev": match &e { nc::Ev::Escape => "escape".to_string(), nc::Ev::Click => "click".to_string(), nc::Ev::ShieldClick => "shield click".to_string(), nc::Ev::Key(k) => format!("key {k}"), nc::Ev::Focus(w) => format!("focus {w}") }}));
                match e {
                    // the keyboard back to the client's window; a reserved chord is then pressed in gpui (after_frame, which has the window)
                    nc::Ev::Escape => { self.refocus = None; nc::hand_back(self.toplevel); self.keys = false; nc::grab_escape(self.toplevel, false); self.grab_click(c, true); self.note_keys(false); cx.notify(); }
                    nc::Ev::Click => { self.chose("click"); self.pressed += 1; if let Some(w) = editor_focus_target(self.in_page, self.want()) { self.grab_click(c, false); nc::focus(w); self.keys = true; self.touched(); nc::grab_escape(self.toplevel, true); self.note_keys(true); cx.notify(); } } // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
                    // the shield did the hand-in itself and replays the press: the state only (no second focus call landing
                    // after the replayed press, which closed a right click's menu before it opened)
                    nc::Ev::ShieldClick => { self.chose("shield click"); self.pressed += 1; if self.want().is_some() { self.grab_click(c, false); self.keys = true; self.touched(); nc::grab_escape(self.toplevel, true); self.note_keys(true); cx.notify(); } } // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
                    // Ctrl+Tab / Ctrl+Shift+Tab pressed in KiCad: cycle only the tabs shown on the strip, keeping KiCad's keyboard.
                    // `have` is the pane's own frames chained with the hub's (the same list `strip` uses), and feeds both `strip_tabs` and `next_open_tab`'s Simulator rule.
                    nc::Ev::Key(k) if k == "ctrl-tab" || k == "ctrl-shift-tab" => {
                        let have: Vec<String> = self.frames.iter().map(|f| f.kind.to_string())
                            .chain(self.info["frames"].as_array().into_iter().flatten().filter_map(|f| f["kind"].as_str().map(String::from))).collect();
                        let mut shown = strip_tabs(self.wanted_kind(), &have);
                        shown.retain(|k| super::kicad_parts::places(k, self.only, &self.apart));
                        let to = next_open_tab(self.wanted_kind(), if k == "ctrl-tab" { 1 } else { -1 }, &shown, &have);
                        self.show_kind_by(to, &format!("host shortcut {k} (KiCad key hook)"), cx); // i18n-ok: a debug log cause (BACKPLANE_KICAD_DEBUG)
                    }
                    nc::Ev::Key(k) => { eprintln!("GPUI_LOG {}", json!({"kicad_key": k, "at_ms": crate::screens::kcomment::epoch_ms() as u64})); self.refocus = None; nc::hand_back(self.toplevel); self.keys = false; nc::grab_escape(self.toplevel, false); self.grab_click(c, true); self.note_keys(false);
                        // the comment chord (and bp.13's ';', KiCad's own comment key) opens the window now, from this event (no keystroke round trip through the next frame)
                        // the comment chord and the management panels' keys are acted on here, from the event: replayed as a keystroke after a
                        // comment window had the keyboard they reached no action (gpui's dispatch in this window found none), so they go by name
                        if k == "ctrl-;" || k == ";" || k.starts_with("alt-shift-") { cx.emit(PaneKey(k)); } else { self.press.push(k); } cx.notify(); }
                    nc::Ev::Focus(_) => { self.chose("KiCad's click focus (_BACKPLANE_FOCUS)"); self.pressed += 1; if let Some(w) = self.want() { self.took = Some((w, std::time::Instant::now())); } if !self.keys { self.keys = true; self.touched(); nc::grab_escape(self.toplevel, true); self.grab_click(c, false); self.note_keys(true); cx.notify(); } } // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
                }
            }
        } else {
            nc::discard_events_for(c);
        }
    }
    /// First render: the container in the client's window, and the hub asked to attach KiCad to it.
    fn decide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let top = top_of(window);
        // drawn in another window now (popped out into its own, or back): a new container there, KiCad's frames moved into it, the hub told
        if let (Some(_), Some(t)) = (self.container, top) {
            if t == self.toplevel { return }
            self.rehome(t);
            // macOS: observe bounds and activation on the new window too (pop-out / pop-in) so live moves/resizes track immediately.
            #[cfg(target_os = "macos")]
            { cx.observe_window_bounds(window, |_, _, cx| cx.notify()).detach(); cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach(); }
            let weak = cx.entity().downgrade();
            window.on_frame_drawn(move |window, cx| weak.update(cx, |this, cx| this.after_frame(window, cx)).is_ok());
            return
        }
        if self.container.is_some() || self.attached { return }
        let Some(top) = top else { self.info = json!({"state": "failed", "reason": crate::i18n::trs("this window cannot hold another program's (only X11 and XWayland for now)")}); self.attached = true; cx.emit(PaneKey("kicad-failed".into())); return };
        // home is the main window even when the editor is first drawn in the viewer's own window (screens/detach.rs): it goes back there
        self.toplevel = top; self.home = crate::screens::detach::main_top().unwrap_or(top);
        // the project's container kept from its last View (KiCad's frames still in it, attached): the editor is mapped in this very frame where
        // it was, with no round trip and no frame of the pane's background
        if let Some(kind) = self.only {
            // KiCad's one frame comes here from the pane that has the others (tick)
            self.home = top; self.handoff_over = true;
            self.container = nc::container_for(top, &format!("{}#{kind}", self.project)); // i18n-ok: a key
        } else if let Some(k) = take_kept(top, &self.project) {
            self.container = Some(k.container); self.ever_shown = k.ever_shown; self.frames = nc::frames(k.container);
            if let (Some(r), Some(w)) = (k.rect, self.want()) { self.report_screen(k.container, pane_shows(self.in_page, Some((r, Some(w))))); nc::place_local(k.container, Some(r), Some(w), &self.mine(), &mut self.last_root); self.log_place("kept", k.container, Some(r), Some(w), None, true, false); self.placed = Some((Some(r), Some(w), Vec::new())); self.last_place = Some((k.container, r, Some(w))); }
            self.handoff_over = true; // mapped in this very frame: nothing to hand over
        } else {
            self.container = nc::container_for(top, &self.project);
        }
        let Some(c) = self.container else {
            let why = if cfg!(windows) { crate::i18n::trs("could not create container window") } else { crate::i18n::trs("no X11 connection") };
            self.info = json!({"state": "failed", "reason": why});
            self.attached = true;
            cx.emit(PaneKey("kicad-failed".into()));
            return;
        };
        self.grab_click(c, true);
        self.attached = true;
        // macOS: a move or resize of our window, or its activation, redraws nothing by itself; KiCad's frame must follow (after_frame)
        #[cfg(target_os = "macos")]
        { cx.observe_window_bounds(window, |_, _, cx| cx.notify()).detach(); cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach(); }
        // macOS: and the order of the two windows is watched between our frames (mac_watch): for as long as this pane lives
        #[cfg(target_os = "macos")]
        if !self.mac_watching {
            self.mac_watching = true;
            cx.spawn(async move |v, cx| loop {
                let Ok(ms) = v.update(cx, |this: &mut Self, cx| this.mac_watch(cx)) else { break };
                cx.background_executor().timer(std::time::Duration::from_millis(ms)).await;
            }).detach();
        }
        let display = std::env::var("DISPLAY").unwrap_or_default();
        let kind = self.attach_kind();
        if self.only.is_none() { self.pending_show = Some(kind.to_string()); }
        let mut params = json!({"project": self.project, "container": c, "toplevel": top, "display": display, "frame": kind, "wait": false, "theme": if self.light { "light" } else { "dark" }, "apart": self.apart});
        if no_chrome(top, self.home) { params["no_chrome"] = json!(true); }
        if let Some(g) = self.generation { params["generation"] = json!(g); }
        // the Studio interface's own attach (nobody pressed Edit): the hub refuses it where KiCad is another window's or was closed
        if self.why == ShowBy::Automatic && crate::screens::viewer::SHELL.load(std::sync::atomic::Ordering::Relaxed) { params["shell"] = json!(true); }
        self.rpc("editor.kicad.attach", params);
        let weak = cx.entity().downgrade();
        window.on_frame_drawn(move |window, cx| weak.update(cx, |this, cx| this.after_frame(window, cx)).is_ok());
    }
    /// The hub answered this pane's attach `closing` (its KiCad, pid `pid`, is being closed and has not ended): said in the pane, and
    /// attached again once it has ended (`set_info`). Nothing of the closing KiCad is shown or mapped meanwhile.
    pub fn wait_close(&mut self, pid: u64, cx: &mut Context<Self>) {
        eprintln!("GPUI_LOG {}", json!({"kicad_attach_closing": pid, "project": self.project}));
        self.closing_pid = Some(pid);
        self.prewarm = Prewarm::default();
        self.prewarm_guard = None;
        self.info = json!({"state": "closing", "project": self.info["project"].as_str().unwrap_or(&self.project), "mode": self.info["mode"]});
        self.pending_show = None; self.placed = None; self.last_show = None;
        cx.notify();
    }
    /// Re-send `editor.kicad.attach` after a WebSocket reconnect so any info transition missed while disconnected is recovered.
    /// KiCad's start failed: the pane offers Try again.
    /// KiCad is on its way into the pane and there is nothing to ask the person: the pane has only words to show.
    pub fn starting(&self) -> bool {
        let i = self.seen_info();
        !self.native && !self.is_away() && !self.mac_full && !self.mac_buried && self.trouble.is_none() && waiting(&i, self.want().is_some()).is_some() && coming(&i, cfg!(windows))
    }
    /// The 3D page keeps Backplane's own view until KiCad's is there to take its place. Not after the person's own Edit.
    pub fn leaves_3d(&self, page: Option<&str>) -> bool { page == Some("3d") && self.why == ShowBy::Automatic && !self.native && (self.needs_sync_open("3d", None) || self.starting()) } // i18n-ok: a page kind
    /// The page draws the saved drawing under the pane while KiCad starts (Studio).
    pub fn set_over_picture(&mut self, on: bool, cx: &mut Context<Self>) { if self.over_picture != on { self.over_picture = on; cx.notify(); } }
    pub fn failed(&self) -> bool { let i = self.seen_info(); try_again(&i) && !no_kicad(&i) && !no_windows(&i) }
    pub fn is_native(&self) -> bool { self.native }
    pub(super) fn hub(&self) -> tokio::sync::mpsc::Sender<Command> { self.hub.clone() }
    /// The editor `kind` goes to a window of its own: this pane lets go of it, and shows `next` when that was the one on show.
    pub(super) fn part_leaves(&mut self, kind: &'static str, next: Option<&str>, cx: &mut Context<Self>) {
        self.apart.push(kind);
        self.say_apart();
        self.want_keys = false; self.placed = None;
        if let Some(next) = next { self.show_kind_as(next, "the editor on show went to its own window", ShowBy::Automatic, cx); } // i18n-ok: a debug log cause
        self.note_leave(self.in_page, "", cx);
        cx.notify();
    }
    /// The editor `kind` is this pane's again, on show. `closing`: its window, which goes now; the keyboard comes here when it is gone.
    pub(super) fn part_returns(&mut self, kind: &'static str, closing: Option<u64>, cx: &mut Context<Self>) {
        self.apart.retain(|k| *k != kind);
        self.say_apart();
        if let Some(c) = self.container { self.frames = nc::frames(c); }
        self.placed = None;
        self.show_kind_as(kind, "the editor came back from its own window", if closing.is_some() { ShowBy::Deliberate } else { ShowBy::Automatic }, cx); // i18n-ok: a debug log cause
        if let Some(window) = closing.filter(|_| !self.native) { self.want_keys = false; self.await_close = Some((window, std::time::Instant::now())); }
        self.note_leave(self.in_page, "viewer", cx); // i18n-ok: a wire word
        cx.notify();
    }
    /// The hub hides none of the editors that are out when it shows another one here.
    fn say_apart(&self) { self.rpc("editor.kicad.apart", json!({"project": self.project, "frames": self.apart})); }
    /// The built-in editor that this pane draws.
    #[cfg(feature = "kicad-blood")]
    pub(super) fn show_editor(&mut self, editor: Entity<super::kicad_blood_embed::KicadBloodEmbedView>, cx: &mut Context<Self>) {
        cx.subscribe(&editor, |_, _, told: &super::kicad_blood_embed::Told, cx| match told {
            super::kicad_blood_embed::Told::Comment(frame) => cx.emit(PaneComment(frame)),
            super::kicad_blood_embed::Told::Notice => cx.notify(),
            super::kicad_blood_embed::Told::Leaves => cx.emit(PaneFrameClosed),
        }).detach();
        // one kept from before may still wear the theme of then
        let light = self.light;
        editor.update(cx, |view, cx| view.dress(light, cx));
        self.blood = Some(editor);
    }
    /// The one frame of KiCad's a pane in a window of its own is for, as the hub names it.
    fn own_frame(&self) -> Option<u64> {
        self.info["frames"].as_array()?.iter().find(|f| f["kind"].as_str().is_some_and(|k| Some(k) == self.only))?["xid"].as_u64()
    }
    /// KiCad's frames where they belong: a pane in a window of its own has its one frame in its container, and asks KiCad for it when it
    /// is not open; the project's pane has the others in KiCad's holder (a client that died left a frame outside it).
    fn gather(&mut self, c: u64, cx: &mut Context<Self>) {
        if self.info["mode"] != "fork" || self.info["state"] != "ready" { return }
        let Some(holder) = self.info["holder"].as_u64().filter(|h| *h != 0) else { return };
        let Some(kind) = self.only else {
            if self.is_away() { return }
            let want = self.wanted_kind();
            let xid = self.info["frames"].as_array().into_iter().flatten().find(|f| f["kind"] == want && (f["realized"] == true || f["shown"] == true)).and_then(|f| f["xid"].as_u64());
            if xid.is_some_and(|x| !self.frames.iter().any(|f| f.window == x) && nc::give_frame(x, holder)) { self.placed = None; cx.notify(); }
            return
        };
        match self.own_frame() {
            Some(x) => if nc::take_frame(x, holder, c) {
                eprintln!("GPUI_LOG {}", json!({"kicad_part_frame": x, "kind": kind, "container": c}));
                self.placed = None; self.last_root = (i32::MIN, 0); cx.notify();
            },
            // not opened yet, or KiCad was started again
            None if self.poked.as_ref().is_none_or(|(_, t)| t.elapsed() >= std::time::Duration::from_secs(4)) => {
                self.poked = Some((kind.into(), std::time::Instant::now()));
                self.show_rpc(json!({"project": self.project, "frame": kind, "focus": self.want_keys}));
            }
            None => {}
        }
    }
    /// Whether this pane holds a container but no KiCad of the project is in it (`adrift`).
    /// `empty_pane` of this pane.
    pub fn is_empty(&self) -> bool { empty_pane(self.trouble.is_some(), &self.info) }
    pub fn is_adrift(&self) -> bool { self.only.is_none() && adrift(self.container, &self.info, &crate::hub::cid()) }
    pub fn reattach(&mut self) {
        if self.only.is_some() { return }
        let Some(c) = self.container else { return };
        let display = std::env::var("DISPLAY").unwrap_or_default();
        let kind = self.wanted_kind().to_string();
        self.pending_show = Some(kind.clone());
        let mut params = json!({"project": self.project, "container": c, "toplevel": self.toplevel, "display": display, "frame": kind, "wait": false, "theme": if self.light { "light" } else { "dark" }, "apart": self.apart});
        if no_chrome(self.toplevel, self.home) { params["no_chrome"] = json!(true); }
        self.rpc("editor.kicad.attach", params);
        // the attach makes the hub take it as on screen again: a pane still off screen says its leave once more (after the attach, in order)
        if let Some(l) = self.leave.resend() { self.send_leave(l); }
    }
    /// After every frame: the container over the pane (the marker's bounds) with the wanted editor mapped, holes where gpui drew over it.
    fn after_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // a window this pane left (popped out, or back in) places nothing
        if top_of(window) != Some(self.toplevel) { return }
        if !self.press.is_empty() { self.lent_at = Some(std::time::Instant::now()); }
        for k in std::mem::take(&mut self.press) { if let Ok(k) = Keystroke::parse(&k) { eprintln!("GPUI_LOG {}", json!({"kicad_key_dispatch": k.unparse(), "at_ms": crate::screens::kcomment::epoch_ms() as u64})); window.defer(cx, move |window, cx| { window.dispatch_keystroke(k, cx); }); } }
        let Some(c) = self.container else { return };
        let seen = self.marker.lock().unwrap().and_then(|id| window.hitbox_drawn_after(id));
        self.at_px = seen.as_ref().map(|(b, _)| *b);
        let scale = window.scale_factor();
        let win_dpi = nc::window_dpi(self.toplevel);
        let r = |b: &Bounds<Pixels>| match win_dpi {
            Some(dpi) => lc::win_dpi_rect(f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height), dpi),
            None => nc::pane_rect_from_f32(f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height), scale),
        };
        let at = seen.as_ref().filter(|_| !self.markup_open).and_then(|(b, _)| r(b));
        self.last_pane_px = at;
        let after = self.end_marker.lock().unwrap().and_then(|id| window.hitbox_drawn_after(id));
        // (cut out of a picture in our own window, what hangs over the pane's edge by a few px shows too; a panel's edge, 3 px, does not)
        #[cfg(target_os = "macos")] let linked = nc::linked();
        #[cfg(not(target_os = "macos"))] let linked = false;
        let least = if linked { 4. } else { 12. };
        let mut over: Vec<nc::R> = after.as_ref().map(|(_, o)| o.iter().filter(|b| f32::from(b.size.width) >= least && f32::from(b.size.height) >= least).filter_map(|b| r(b)).collect()).unwrap_or_default();
        // Centered modals (keysheet, improvements) draw a full-window dim backdrop plus a smaller card: cut out the card so the uncovered pane stays visible.
        if let Some(p) = after.as_ref().and_then(|(b, _)| r(b)).or(at) {
            if over.iter().any(|o| *o != p) || (linked && !self.end_marker.lock().unwrap().is_some_and(|id| window.occluded_after(id))) || menu_shows_board(self.menu_open, self.end_marker.lock().unwrap().is_some_and(|id| window.occluded_after(id))) { over.retain(|o| *o != p); }
        }
        if linked { over.extend(self.end_marker.lock().unwrap().and_then(|id| window.tooltip_drawn_over(id)).and_then(|b| r(&b))); }
        // the pane asks about another KiCad's lock: no editor over the question (KiCad's frame, mapped in its container, covered the
        // pane's own buttons: a click on Open anyway went to KiCad, P3)
        let show = if self.markup_open || lock_asked(&self.info) { None } else { self.want() };
        // (the pane's full-screen line comes and goes with our window's full screen: drawn again when it changes)
        #[cfg(target_os = "macos")]
        {
            let px = |b: &Bounds<Pixels>| (f32::from(b.size.width), f32::from(b.size.height));
            self.mac_covered = after.as_ref().is_some_and(|(e, o)| lc::mac_overlay_intersects(px(e), &o.iter().map(px).collect::<Vec<_>>()));
            // KiCad's canvas in our own window (kicad_link.rs): the other way begins or ends with the frame's place told anew
            // what takes the mouse from it is everything of ours drawn over the pane, a menu's backdrop and a panel's edge included
            let block: Vec<nc::R> = after.as_ref().map(|(_, o)| o.iter().filter_map(|b| r(b)).collect()).unwrap_or_default();
            use crate::screens::viewer::{KICAD_POPPED, SHELL, SHELL_PLAIN}; use std::sync::atomic::Ordering::Relaxed;
            let step = link_step(self.info["mode"] == "fork", self.toplevel != self.home || KICAD_POPPED.load(Relaxed), self.in_page, SHELL.load(Relaxed), SHELL_PLAIN.load(Relaxed));
            let pid = self.info["pid"].as_u64().unwrap_or(0) as u32;
            if nc::link(self.toplevel, at.filter(|_| self.in_page && self.fit), &over, &block, show, step, pid) { self.host_unsent = true; self.mac_buried = false; cx.notify(); }
            // the canvas came or went since the pane was painted: once more, cleared over it or not (only a pane painted in this frame can be)
            if at.is_none() { self.cleared.set(false); } else if self.cleared.get() != canvas_behind(self.toplevel) { cx.notify(); }
            if nc::linked() { self.mac_covered = false; }
            if self.mac_host(at, at.is_some(), show) { cx.notify(); }
        }
        #[cfg(target_os = "macos")]
        let host_vis = nc::host_visible(self.toplevel);
        #[cfg(not(target_os = "macos"))]
        let host_vis = true;
        self.sync_lifecycle(host_vis);
        // bp.9 local map: the frames shown once are the client's to map and unmap, the switch with no round trip (KiCad follows the map state)
        let local = self.info["mode"] == "fork" && self.info["local_map"] == true;
        let managed: Option<Vec<u64>> = if local { None } else { (self.info["mode"] == "fork").then(|| {
            self.info["frames"].as_array().into_iter().flatten()
                .filter(|f| f["shown"] != false && f["kind"].as_str().is_none_or(|k| super::kicad_parts::places(k, self.only, &self.apart)))
                .filter_map(|f| f["xid"].as_u64())
                .collect()
        }) };
        let mine = self.mine();
        if let Some((w, since)) = self.refocus {
            if !self.keys || editor_focus_target(self.in_page, show) != Some(w) || since.elapsed() > std::time::Duration::from_secs(3) { self.refocus = None; }
            else if nc::frame_visible(c, w) {
                self.refocus = None;
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_refocus_shown": {"frame": w, "after_ms": since.elapsed().as_millis() as u64}})); }
                nc::focus(w);
            } else { cx.notify(); }
        }
        if let Some((w, since)) = self.verify_handin {
            if !self.keys || editor_focus_target(self.in_page, show) != Some(w) || since.elapsed() > std::time::Duration::from_millis(1500) { self.verify_handin = None; }
            else if let Some((stray, title)) = nc::invisible_kicad_foreground(w).filter(|(s, _)| !(library_editor(&self.info, *s) || self.frames.iter().any(|f| f.window == *s && matches!(f.kind, "SYMBOL_EDITOR" | "FOOTPRINT_EDITOR")))) { // i18n-ok: wire frame kind enum names
                self.verify_handin = None;
                eprintln!("GPUI_LOG {}", json!({"kicad_stray_foreground": {"frame": w, "stray": stray, "own_frame": self.info["frames"].as_array().into_iter().flatten().any(|f| f["xid"].as_u64() == Some(stray)) || self.frames.iter().any(|f| f.window == stray), "stray_kind": self.info["frames"].as_array().into_iter().flatten().find(|f| f["xid"].as_u64() == Some(stray)).map(|f| f["kind"].clone()).or_else(|| self.frames.iter().find(|f| f.window == stray).map(|f| json!(f.kind))), "hub_active": self.info["active"], "title": title, "after_ms": since.elapsed().as_millis() as u64}}));
                nc::focus(w);
            } else { cx.notify(); }
        }
        // the first editor on show (bp.9+): the others pre-warmed at this pane's size, so their first switch is one paint with no relayout
        // (2 s after the first editor was placed: asked at once, KiCad's pre-warm sometimes hid the editor just shown, a rare race). Before the
        // unchanged-placement return: an idle pane is drawn again by tick's notify but placed the same, and the pre-warm waited for the next
        // re-place, the first tab switch (Nov 13: nothing asked 40 s after Edit, so that switch opened the schematic cold)
        // Windows: a runtime whose pre-warm takes the keyboard from the shown editor (no `prewarm-keeps-focus`) gave the hidden schematic the keys for
        // 350-476 ms on every open when it ran by itself (Carbon's idle_trace, 20/20 on c7fc906203): there it waits for the next placement, as
        // before 46343fe7e (a tab switch, a resize), where the F5 guard covers the hand-in
        let idle_ok = idle_prewarm(cfg!(windows), self.info["embed_caps"].as_array().map(|a| a.iter().any(|c| c == "prewarm-keeps-focus")).unwrap_or(false));
        let replace = !self.placed.as_ref().is_some_and(|(r, w, holes)| *r == at && *w == show && *holes == over);
        if let (true, Some(p), Some(_), Some(pid), true) = (local && self.only.is_none(), at, show, self.info["pid"].as_u64(), idle_ok || replace) {
            if self.prewarm.place(pid, std::time::Instant::now()) {
                let have: Vec<&str> = self.frames.iter().map(|f| f.kind).collect();
                self.rpc("editor.kicad.prewarm", json!({"project": self.project, "width": p.w, "height": p.h, "active": self.wanted_kind(), "have": have}));
                if cfg!(windows) { self.prewarm_guard = Some((std::time::Instant::now(), None, 0)); self.unexplained_reposted = false; }
            }
        }
        let prev_show = self.placed.as_ref().and_then(|(_, s, _)| *s);
        if !replace {
            if let (Some(at), Some(show)) = (at, show) { nc::sync_root(c, at, show, &mut self.last_root); }
            return;
        }
        let prev = self.last_place.filter(|(lc, _, _)| *lc == c).map(|(_, r, s)| (Some(r), s));
        let legacy = needs_legacy_reshow(cfg!(target_os = "macos"), &self.info);
        let ref_show = if legacy { prev_show } else { self.last_show };
        let check_live_switch = !self.want_keys && self.keys && show.is_some() && show != ref_show;
        // Read live focus/button state before placement unmaps the previous frame on X11/Windows.
        let kicad_active_now = if check_live_switch { nc::has_live_focus(c) } else { false };
        let press = if check_live_switch {
            show.is_some_and(|w| press_in_backplane(self.toplevel, c, w))
        } else {
            false
        };
        // Linux, the client mapping KiCad's frames: a re-place at the rect last placed (a tab switch, the frames poll, the hub's echo of
        // the switch) only maps the frame on show (raised, the others unmapped), with no configure and no synthetic ConfigureNotify; a
        // move of the pane on screen is still told by sync_root (rail-round4: three same-rect placements per Board<->Schematic switch)
        let shown_only = cfg!(target_os = "linux") && local && no_geometry(prev, at, show);
        // on screen for the Linux focus proxy before the frame is mapped (the tick's report came up to 40 ms after it: a key typed in
        // between, the pointer resting where the pane appeared, went to KiCad by the descendant rule)
        self.report_screen(c, pane_shows(self.in_page, at.map(|r| (r, show))));
        #[allow(unused_mut)] let mut noop = false;
        if shown_only {
            #[cfg(target_os = "linux")]
            { noop = !nc::show_local(c, show, &mine); if let (Some(at), Some(show)) = (at, show) { nc::sync_root(c, at, show, &mut self.last_root); } }
        } else if local { nc::place_local(c, at, show, &mine, &mut self.last_root); } else { nc::place(c, at, show, managed.as_deref(), &mut self.last_root); }
        self.log_place(if shown_only { "shown" } else { "layout" }, c, at, show, prev, local, noop);
        self.last_place = at.map(|r| (c, r, show));
        if let (Some(w), Some(_), false, None) = (show, at, self.handoff_over, self.handoff_placed) { self.handoff_placed = Some((std::time::Instant::now(), w)); }
        // a KiCad dialog with the keyboard keeps it: the shown frame can change under an open dialog (a dialog of a dialog, Change
        // Footprints over Footprint Properties, re-placed the frame twice), and the hand-in took the keyboard from the dialog to the frame
        let kicad_dialog_has_keys = self.keys_in_dialog(c);
        // #1343's probe (Windows, BACKPLANE_KICAD_DEBUG=1): each switch of the frame on show with what says KiCad is busy (its jobs, the
        // hub's task wait), so a freeze's run shows whether "busy" would have covered it
        if cfg!(windows) && show != prev_show && show.is_some() && std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
            eprintln!("GPUI_LOG {}", json!({"kicad_switch_busy": {"frame": show, "jobs": self.jobs.iter().map(|j| j["title"].clone()).collect::<Vec<_>>(), "task_wait": self.info["task_wait"], "keys": self.keys, "want_keys": self.want_keys, "epoch_ms": crate::screens::kcomment::epoch_ms() as u64}}));
        }
        // a pane off the page takes no input and no focus (#1470, the KiCad lead's rule): a hand-in waits for the page and the pane's rect
        let decision = decide_placement_focus(
            self.in_page,
            at.is_some(),
            self.keys,
            self.want_keys,
            show,
            prev_show,
            self.last_show,
            kicad_dialog_has_keys,
            kicad_active_now,
            press,
            legacy,
        );
        // a KiCad dialog has the keys: a waiting hand-in to the frame under it is over (not handed in late at the next placement change)
        if self.want_keys && kicad_dialog_has_keys && show.is_some() && (show == prev_show || show == self.last_show) {
            self.want_keys = false;
        }
        if decision.hand_in && lc::should_accept_kicad_focus(self.lifecycle.state(), self.markup_open, nc::is_input_off(c), self.in_page) {
            if let Some(w) = show {
                if self.want_keys && nc::button_over(self.toplevel, c, w) == Some(false) { self.press_gave_keys = true; }
                #[cfg(not(target_os = "macos"))]
                nc::focus(w);
                // macOS: consent, then ShowFrame{focus}: KiCad activates itself and puts the keyboard on its canvas (nc::yield_to)
                #[cfg(target_os = "macos")]
                self.mac_hand_in(w);
                if cfg!(windows) { self.verify_handin = Some((w, std::time::Instant::now())); self.unexplained_reposted = false; cx.notify(); }
                if cfg!(windows) && !nc::frame_visible(c, w) { self.refocus = Some((w, std::time::Instant::now())); cx.notify(); }
                if self.want_keys && !self.keys { self.keys = true; nc::grab_escape(self.toplevel, true); self.grab_click(c, false); self.touched(); cx.notify(); }
                self.want_keys = false;
            }
        }
        match at { Some(p) if !over.is_empty() => nc::holes(c, Some(&nc::cut(p, &over))), _ => nc::holes(c, None) }
        if show.is_some() { self.shown_once = true; }
        self.last_show = decision.next_last_show;
        self.placed = Some((at, decision.placed_show, over));
    }
    /// macOS: KiCad's frame follows the pane by itself once it knows where the pane is on screen and whether our window can be seen
    /// (native_child_mac.rs); pushed when either changes. The order (KiCad's frame above our window) is `mac_order`'s.
    #[cfg(target_os = "macos")]
    fn mac_host(&mut self, at: Option<nc::R>, hitbox: bool, show: Option<u64>) -> bool {
        let full = nc::host_full_screen(self.toplevel) && !nc::linked();
        let redraw = full != self.mac_full;
        if redraw { self.mac_full = full; eprintln!("GPUI_LOG {}", json!({"kicad_mac_full_screen": full})); }
        let was = self.host_sent.is_some_and(|s| s.4);
        let dialog = self.seen_info()["dialogs"].as_array().is_some_and(|d| !d.is_empty());
        let visible = mac_shown(show.is_some(), nc::host_visible(self.toplevel), hitbox, self.in_page, self.mac_covered, dialog, was);
        // a frame in which the pane's hitbox was not found (our window inactive while KiCad has the keyboard draws such frames) keeps
        // the last rect, and the frame on show while the page holds the editor (mac_shown); an unseen window goes through host_visible
        // (a show held for the layout: its rect, not the last one sent)
        let rect = at.and_then(|r| nc::screen_rect(self.toplevel, r)).or_else(|| self.mac_show_held.map(|(r, _)| r)).or_else(|| self.host_sent.map(|(x, y, w, h, _)| (x, y, w, h)));
        let now = rect.map(|(x, y, w, h)| (x, y, w, h, visible));
        let due = host_push_due(now, self.host_sent, self.host_unsent);
        // the canvas is in our window: KiCad hears the rect by the link alone. The hub's push is for its visibility: with the rect too it
        // resized KiCad's window to the pane, without what KiCad's own panels take, and the library put it right 60 ms later
        if nc::linked() && was && visible && !self.host_unsent {
            if let (true, Some(r)) = (due, rect) { crate::viewers::kicad_link::moved(r); self.host_sent = now; }
            self.mac_settle = None;
            return redraw;
        }
        let settled = due && now.is_some_and(|n| show_settled(n, self.host_sent, &mut self.mac_show_held, at.is_some(), std::time::Instant::now()));
        if due && !settled {
            // a show at a rect not yet seen twice: held for the next frame's layout (show_settled); drawn again so that frame comes
            eprintln!("GPUI_LOG {}", json!({"kicad_host_push_held": now.map(|(x, y, w, h, _)| [x, y, w, h]), "at_ms": crate::screens::kcomment::epoch_ms() as u64}));
            return true;
        }
        if due {
            self.host_unsent = false;
            if let Some((x, y, w, h, v)) = now {
                eprintln!("GPUI_LOG {}", json!({"kicad_host_push": [x, y, w, h], "visible": v, "raise": false, "changed": true, "pane_px": at.map(|r| [r.x, r.y, r.w, r.h]), "frame": show, "in_page": self.in_page, "covered": self.mac_covered, "hitbox": hitbox, "dialog": dialog, "at_ms": crate::screens::kcomment::epoch_ms() as u64}));
                self.host_rpc(json!({"project": self.project, "x": x, "y": y, "width": w, "height": h, "visible": v, "raise": false}));
                let ms = mac_settle_ms(std::env::var("BACKPLANE_KICAD_MAC_SETTLE_MS").ok().as_deref());
                self.mac_settle = (ms > 0 && !nc::linked()).then(|| std::time::Instant::now() + std::time::Duration::from_millis(ms));
                // the page let the editor go (#1199): the keyboard back to Backplane's window if KiCad had it, as detach does (a8bbdc74e);
                // the frame stays parked in KiCad, shown again at the next frame that draws the pane, and the keys go to it on a click
                // and whatever hid it (the hub closing the viewer too), a hand-in still waiting to fall back is void: KiCad is never
                // activated behind a frame that left the screen (nc::yield_to)
                if was && !v { nc::cancel_yield(); }
                if was && !v && (!self.in_page || self.mac_covered) && (self.keys || nc::has_focus(0)) {
                    nc::focus(self.toplevel); self.keys = false; self.want_keys = false; nc::grab_escape(self.toplevel, false);
                }
            }
            self.host_sent = now;
            // KiCad places (and may order) its frame when this arrives, some ms from now: watched
            self.mac_heat();
        }
        let said = self.mac_order(show, visible, "frame"); // i18n-ok: a log word
        redraw || said
    }
    /// A host push (`editor.kicad.host`): counted in flight and kept as the latest wanted (HostSends), then sent. A push the client's
    /// command queue refuses (try_send: full or closed) is still counted: it is never answered, and HOST_LOST_MS takes it as lost and
    /// sends the latest again.
    #[cfg(target_os = "macos")]
    fn host_rpc(&self, params: Value) { self.host_sends.borrow_mut().sent(params.clone(), std::time::Instant::now()); self.rpc("editor.kicad.host", params); }
    /// macOS: the watch looks every frame's time for the next while (something that can change the order just happened).
    #[cfg(target_os = "macos")]
    fn mac_heat(&mut self) { self.mac_hot = Some(std::time::Instant::now() + std::time::Duration::from_millis(1500)); }
    /// macOS: KiCad's frame must be above our window, by the window server's own list (never by what we last asked for, and never
    /// only when gpui happens to draw: `mac_watch` calls this on a timer too). Found behind, our window is ordered just below it again
    /// (ours to do whoever is active), KiCad is asked to order its own when that can help (`raise_also_kicad`), and it is checked
    /// again a frame later; an order that does not hold within KICAD_RAISE_BOUND is said in the pane, with Pop out, and tried on
    /// once a second. Each try is logged with the stacking before and after it. True when what the pane says changed (draw again).
    /// (The Mac mini gate, Nov 16: a 1900 pt window, the pane blank with the frame behind ours: our own list had shown the frame
    /// above after two orders, nothing was drawn after that, and the frame was behind a moment later.)
    #[cfg(target_os = "macos")]
    fn mac_order(&mut self, show: Option<u64>, visible: bool, by: &'static str) -> bool {
        let was = self.mac_buried;
        if nc::linked() { self.mac_raise = RaiseState::default(); self.mac_buried = false; return was }
        // our window became key or stopped being it, or another frame is on show: orders follow from both sides
        let seen = (nc::host_key(self.toplevel), show);
        if seen != self.mac_seen { self.mac_seen = seen; self.mac_heat(); }
        let (true, Some(f)) = (visible, show) else { self.mac_raise = RaiseState::default(); self.mac_buried = false; return was };
        let plan = order_plan(&nc::stack(self.toplevel, f));
        // what the order rule found, each time it changes (BACKPLANE_KICAD_DEBUG): a frame on show that never reaches the screen is Idle here
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() && format!("{plan:?}") != self.mac_plan_said {
            self.mac_plan_said = format!("{plan:?}");
            eprintln!("GPUI_LOG {}", json!({"kicad_mac_plan": self.mac_plan_said, "frame": f, "stack": nc::stacking(self.toplevel, f), "kicad_active": nc::has_focus(0), "at_ms": crate::screens::kcomment::epoch_ms() as u64}));
        }
        match raise_step(plan == OrderPlan::Above, plan != OrderPlan::Idle, &mut self.mac_raise, &mut self.mac_buried, std::time::Instant::now()) {
            RaiseStep::Retry(n) => {
                let before = nc::stacking(self.toplevel, f);
                // THE RULE (order_plan): ours goes below the frame only past our own and KiCad's windows; with another app's window
                // between, nothing of ours moves, and KiCad is asked to bring its own frame to just above ours
                let sunk = plan == OrderPlan::AskKicad;
                let ordered = plan == OrderPlan::OursBelow && nc::order_below(self.toplevel, f);
                let kicad_active = nc::has_focus(0);
                let also = sunk || raise_also_kicad(&std::env::var("BACKPLANE_KICAD_MAC_RAISE").unwrap_or_default(), kicad_active, n);
                if let (true, Some((x, y, w, h, v))) = (also, self.host_sent) {
                    self.host_rpc(json!({"project": self.project, "x": x, "y": y, "width": w, "height": h, "visible": v, "raise": true}));
                }
                let said = self.mac_buried && !was;
                if n <= 8 || n % 30 == 0 || said {
                    eprintln!("GPUI_LOG {}", json!({"kicad_mac_order": {"try": n, "by": by, "ms": self.mac_raise.since.map_or(0, |t| t.elapsed().as_millis() as u64), "top": self.toplevel, "frame": f,
                        "ordered": ordered, "others_between": sunk, "key": seen.0, "kicad_active": kicad_active, "raise_kicad": also, "before": before, "after": nc::stacking(self.toplevel, f), "at_ms": crate::screens::kcomment::epoch_ms() as u64}}));
                }
                if said { eprintln!("GPUI_LOG {}", json!({"kicad_mac_buried": {"tries": n, "top": self.toplevel, "frame": f, "stack": nc::stacking(self.toplevel, f)}})); }
                self.mac_heat();
            }
            RaiseStep::Verified(n) => eprintln!("GPUI_LOG {}", json!({"kicad_mac_order_verified": {"tries": n, "by": by, "was_said": was, "stack": nc::stacking(self.toplevel, f), "at_ms": crate::screens::kcomment::epoch_ms() as u64}})),
            RaiseStep::Above | RaiseStep::Holding | RaiseStep::Idle => {}
        }
        was != self.mac_buried
    }
    /// macOS: the watch's own look at the order, between gpui's frames (KiCad orders its windows when it handles a push, takes or loses
    /// the keyboard or shows a frame: none of it draws a frame of ours). Answers when to look again, in ms.
    #[cfg(target_os = "macos")]
    fn mac_watch(&mut self, cx: &mut Context<Self>) -> u64 {
        // BACKPLANE_KICAD_MAC_WATCH=off (the e2e's A/B only): no look between our frames, as before Nov 16
        if std::env::var("BACKPLANE_KICAD_MAC_WATCH").is_ok_and(|v| v == "off") { return 1000 }
        // a press brings our window in front of the frame, and one on the title bar or an edge draws no frame of ours (the gate's blank
        // pane: a press on the resize corner of a window that could not grow): the button going down is seen here within a frame's time
        // the last push of a burst, once more when the burst is over: whatever order the pushes reached KiCad in, the last it applies is
        // the pane's rect and visibility now (mac_settle)
        if nc::linked() { self.mac_settle = None; } // (kicad_link has KiCad's rect)
        if self.mac_settle.is_some_and(|t| t <= std::time::Instant::now()) {
            self.mac_settle = None;
            if let Some((x, y, w, h, v)) = self.host_sent {
                eprintln!("GPUI_LOG {}", json!({"kicad_host_push": [x, y, w, h], "visible": v, "raise": false, "changed": false, "settle": true, "at_ms": crate::screens::kcomment::epoch_ms() as u64}));
                self.host_rpc(json!({"project": self.project, "x": x, "y": y, "width": w, "height": h, "visible": v, "raise": false}));
            }
        }
        // a KiCad that has just started opens its side of the link a moment later: looked for from here (kicad_link::seeking says for how long)
        if self.fit && self.info["mode"] == "fork" && crate::viewers::kicad_link::seeking() { cx.notify(); }
        crate::viewers::kicad_link::let_go_again();
        // KiCad's first picture comes with no frame of ours; a right click of ours waits for whoever draws the menu
        if (self.at_px.is_some() && self.last_pane_px.is_some() && self.cleared.get() != canvas_behind(self.toplevel)) || (self.in_page && crate::viewers::kicad_link::context_click_waits()) { cx.notify(); }
        let pressed = nc::mouse_down();
        if pressed && !self.mac_pressed { self.mac_press = self.mac_press_target(true); }
        if !pressed && self.mac_pressed { self.mac_press_up(); }
        if pressed != self.mac_pressed { self.mac_pressed = pressed; self.mac_heat(); }
        // Live window move/resize/Retina-scale tracking: NSWindow frame changes during live drag or resize
        // push the updated pane screen rect immediately without waiting for GPUI's next paint frame (zero drift).
        let wf = nc::window_frame_sig(self.toplevel);
        if wf != self.mac_win_frame {
            let moved = only_moved(self.mac_win_frame, wf);
            self.mac_win_frame = wf;
            self.mac_heat();
            // the canvas in our window goes by the layout: at a new size the last pane is the old one's, and the frame about to be drawn has the new
            if nc::linked() && !moved { cx.notify(); }
            else if self.container.is_some() {
                let show = if self.markup_open || lock_asked(&self.info) { None } else { self.want() };
                let has_hb = self.at_px.is_some();
                if let Some(at) = lc::mac_watch_live_rect(has_hb, self.last_pane_px) {
                    if self.mac_host(Some(at), has_hb, show) { cx.notify(); }
                }
            }
        }
        let hot = self.mac_hot.is_some_and(|t| t > std::time::Instant::now());
        // the list itself is read at raise_watch_ms' pace; between its looks only the button is
        let due = raise_watch_ms(self.mac_raise.tries, self.mac_buried, hot);
        if self.mac_looked.is_some_and(|t| (t.elapsed().as_millis() as u64) + 5 < due) { return 33 }
        self.mac_looked = Some(std::time::Instant::now());
        // only a pane with its editor placed over it (not back in View, not before the first push)
        if let (Some(_), Some((.., sent_visible))) = (self.container, self.host_sent) {
            let show = if self.markup_open || lock_asked(&self.info) { None } else { self.want() };
            let dialog = self.seen_info()["dialogs"].as_array().is_some_and(|d| !d.is_empty());
            let visible = mac_shown(show.is_some(), nc::host_visible(self.toplevel), self.at_px.is_some(), self.in_page, self.mac_covered, dialog, sent_visible);
            // our window hidden or back (minimised, another Space, Cmd+H) or the page letting the editor go, with no frame of ours drawn
            // (a hidden app draws none): pushed from here at the last rect, and drawn again for the next frame's own placement
            if visible != sent_visible || self.host_unsent { self.mac_host(None, self.at_px.is_some(), show); cx.notify(); }
            else if self.mac_order(show, visible, "watch") { cx.notify(); } // i18n-ok: a log word
        }
        33
    }
    /// macOS 15 (#1198): a press of the person's on KiCad's frame while Backplane is the active app. macOS 15 does not activate KiCad on
    /// that mouse-down (26.5 does), and KiCad's own activate from its click (TakeFocusForClick) is refused unless the active app has
    /// yielded to it: after Cmd+H with Backplane focused and the unhide, the click selected nothing and the keyboard stayed with Backplane
    /// (e2e-macos 44735548017, b6's package; KiCad's trace: NSApp.active 0 a run-loop turn and 250 ms after the click). The press is the
    /// person's choice of KiCad (as `chose` reads it for an automatic pane): what it hit is read at the button's down edge, and the
    /// keyboard goes to the frame the usual way (nc::focus: yield, then activate) at its up edge, once the click is over (a held right
    /// click's menu stays open, a drag is not cut). No advance yield: an automatic attach, a re-show or typing in Backplane hand nothing in.
    #[cfg(target_os = "macos")]
    fn mac_press_target(&self, at_down: bool) -> Option<u64> {
        let (Some(c), Some((.., sent_visible))) = (self.container, self.host_sent) else { return None };
        if self.markup_open || nc::is_input_off(c) { return None }
        let f = self.want()?;
        let dialog = self.seen_info()["dialogs"].as_array().is_some_and(|d| !d.is_empty());
        let hit = !at_down || nc::window_at_pointer() == f;
        let leaving = !self.in_page || !sent_visible;
        press_hands_in(hit, nc::self_active(), nc::has_focus(c), self.mac_covered || lock_asked(&self.info), dialog, leaving).then_some(f)
    }
    #[cfg(target_os = "macos")]
    fn mac_press_up(&mut self) {
        let Some(f) = self.mac_press.take() else { return };
        if self.mac_press_target(false) != Some(f) { return }
        self.chose("a press over the pane, macOS (KiCad's own window)"); // i18n-ok: a debug log cause (kicad_auto_to_deliberate)
        eprintln!("GPUI_LOG {}", json!({"kicad_mac_press_hand_in": {"frame": f, "at_ms": crate::screens::kcomment::epoch_ms() as u64}}));
        nc::focus(f);
    }
    /// #1345: the page holds this pane this frame or no longer does (ui.rs, on a change only): `why` what took it off screen ("thread":
    /// the person moved to another thread or design; "viewer": the viewer closed or shows another page). The hub hears a leave once the
    /// pane has been off screen for LEAVE_SETTLE, and the back at once. Only `editor.kicad.leave` is sent: no keyboard, no window, no call
    /// that waits on KiCad.
    pub fn set_in_page(&mut self, in_page: bool, why: &'static str, cx: &mut Context<Self>) {
        self.in_page = in_page;
        if !in_page { self.markup_overlay(false); }
        if !in_page {
            self.want_keys = false;
            self.edit_key = None;
            self.await_close = None;
            self.press_focus = None;
            self.took = None; self.focused_dialog = None;
            #[cfg(target_os = "macos")]
            nc::cancel_yield();
        }
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_in_page": in_page, "why": why, "project": self.project})); }
        self.note_leave(in_page, why, cx);
    }
    /// An editor in a window of its own is on screen, whatever page the main window is on: the project is not left then.
    pub(super) fn note_leave(&mut self, in_page: bool, why: &'static str, cx: &mut Context<Self>) {
        match self.leave.on(in_page || !self.apart.is_empty(), why, std::time::Instant::now()) {
            Some(s) => self.send_leave(s),
            None if !in_page && self.apart.is_empty() => { cx.spawn(async move |this, cx| { cx.background_executor().timer(LEAVE_SETTLE).await; let _ = this.update(cx, |p, _| if let Some(s) = p.leave.due(std::time::Instant::now()) { p.send_leave(s) }); }).detach(); }
            None => {}
        }
    }
    fn send_leave(&self, s: LeaveSend) {
        let (left, why) = match s { LeaveSend::Leave(w) => (true, w), LeaveSend::Back => (false, "") };
        // numbered, not tied to a KiCad generation: a leave said again after a reattach (a new session) must apply, and a late one never
        // overrides a later back (the hub's leave_in_order)
        // (one count for the whole client: a pane made again, after a View, never numbers below the one before it)
        let seq = LEAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let params = json!({"project": self.project, "left": left, "why": why, "seq": seq});
        // always on, unlike the pane's debug lines: at most one per leave and one per back, and it is what the e2e counts (L2)
        eprintln!("GPUI_LOG {}", json!({"kicad_leave": left, "why": why, "project": self.project, "seq": seq, "at_ms": crate::screens::kcomment::epoch_ms() as u64}));
        self.rpc("editor.kicad.leave", params);
    }
    /// Back to the viewer: the editor's windows leave the pane (KiCad stays warm in the hub).
    pub fn detach(&mut self) {
        // the editor interface's fit goes with the pane: the next one starts with the frame as it is
        if std::mem::take(&mut self.fit) { nc::fit_switch(false); }
        if self.native { return }
        if let (Some(_), Some(x), Some(h)) = (self.only, self.own_frame(), self.info["holder"].as_u64()) { nc::give_frame(x, h); }
        // macOS: KiCad's frame leaves the screen with the pane (its windows are its own; nothing of ours to unmap)
        #[cfg(target_os = "macos")]
        nc::cancel_yield(); // the editor leaves the pane: a hand-in still waiting to fall back is void (nc::yield_to)
        #[cfg(target_os = "macos")]
        if let Some((x, y, w, h, true)) = self.host_sent.take() { self.host_rpc(json!({"project": self.project, "x": x, "y": y, "width": w, "height": h, "visible": false, "raise": false})); }
        // off screen for the Linux focus proxy, and the key forgotten: a pane taking this container over (take_kept) owns it from now, and
        // this pane's later tick or Drop must not take its entry away
        if let Some((t, k)) = self.screen_key.take() { nc::note_pane_on_screen(t, k, false); }
        self.last_show = None;
        self.last_pane_px = None;
        let Some(c) = self.container.take() else { return };
        let prev = self.last_place.filter(|(lc, _, _)| *lc == c).map(|(_, r, s)| (Some(r), s));
        nc::place(c, None, None, None, &mut self.last_root); self.log_place("leave", c, None, None, prev, false, false); self.last_place = None; nc::grab_escape(self.toplevel, false);
        // the keyboard back to Backplane's window on leaving the pane (View, another thread)
        if self.keys { nc::focus(self.toplevel); self.keys = false; }
        // (the container is taken above: its keyboard is taken off the list by hand)
        self.container = Some(c); self.note_keys(false); self.container = None;
        super::kicad_parts::part_gone(c);
        // kept, unmapped, with KiCad's frames in it (still attached in the hub): the next Edit of this project in this window maps it at once
        // (a fork that maps locally; the oldest kept beyond KEEP is let go as before)
        // BACKPLANE_GPUI_KICAD_NO_KEEP=1 (e2e): the other way, the container destroyed (as for another window, or a start not ready)
        if self.only.is_none() && self.info["mode"] == "fork" && self.info["local_map"] == true && self.info["state"] == "ready" && self.toplevel == self.home && std::env::var_os("BACKPLANE_GPUI_KICAD_NO_KEEP").is_none() {
            let rect = self.placed.as_ref().and_then(|(at, _, _)| *at);
            for old in keep(Kept { toplevel: self.toplevel, project: self.project.clone(), container: c, ever_shown: self.ever_shown.clone(), rect }) {
                self.rpc("editor.kicad.detach", json!({"project": old.project})); nc::destroy(old.container);
            }
            self.rpc("editor.kicad.detach", json!({"project": self.project, "keep": true}));
            return;
        }
        self.rpc("editor.kicad.detach", json!({"project": self.project})); nc::destroy(c);
    }
    /// Handle a mouse click in Backplane UI (outside the pane or on an overlay drawn over it):
    /// cancel any pending hand-in / yield fallback and reclaim focus when KiCad held the keys.
    fn on_backplane_click(&mut self, cx: &mut Context<Self>) {
        self.took = None;
        self.focused_dialog = None;
        self.press_focus = None;
        let (had_keys, dropped) = cancel_hand_in_on_click(&mut self.keys, &mut self.want_keys, &mut self.await_close);
        // (a press on the canvas gave KiCad the keys at once; `keys` hears of it at the next tick)
        #[cfg(target_os = "macos")]
        let had_keys = had_keys || crate::viewers::kicad_link::has_keys();
        if dropped {
            self.edit_key = None;
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                eprintln!("GPUI_LOG {}", json!({"kicad_hand_in_dropped": format!("{:?}", TurnedTo::Click)}));
            }
        }
        // macOS: a press on our window brings it in front of KiCad's frame: ordered back at once and watched (mac_order)
        #[cfg(target_os = "macos")]
        { nc::cancel_yield(); self.mac_heat(); cx.notify(); }
        if had_keys {
            nc::focus(self.toplevel);
            nc::grab_escape(self.toplevel, false);
            self.note_keys(false);
            if let Some(c) = self.container { self.grab_click(c, true); }
            cx.notify();
        }
    }
    /// The `{"kicad":{...}}` script step's answer: the container and every frame (geometry, mapped, painted), the hub's state, who has the keys.
    pub fn report(&self) -> Value {
        let live = self.container.map_or_else(Vec::new, nc::frames);
        let frames_src = if !live.is_empty() { &live } else { &self.frames };
        let shown = (!self.info.is_null() && !(cfg!(windows) && self.info["mode"] == "stock"))
            .then(|| pick_local(self.wanted_kind(), &self.info, frames_src, &self.ever_shown)).flatten();
        let top_depth = if self.toplevel != 0 { nc::window_meta(self.toplevel, None, self.toplevel).map(|(d, _, _, _)| d) } else { None };
        let g = |w: u64| nc::report(w).map_or(Value::Null, |(r, on, lit)| {
            let mut v = json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h, "shown": on, "painted": lit});
            if let Some((depth, (rx, ry), rects, in_tree)) = nc::window_meta(w, self.container, self.toplevel) {
                v["depth"] = depth.into(); v["root_x"] = rx.into(); v["root_y"] = ry.into(); v["shape_rects"] = rects.into(); v["in_tree"] = in_tree.into();
            }
            v
        });
        // the placement's rect; between a change of the hub's frames (which clears `placed`) and the next frame's placement, the last one the
        // container was given (embed_window run 41c280: a report read in that frame said no pane while the container was in place)
        let pane = self.placed.as_ref().and_then(|(at, _, _)| *at).or_else(|| self.last_place.filter(|(lc, _, _)| Some(*lc) == self.container).map(|(_, r, _)| r))
            .map_or(Value::Null, |p| json!({"x": p.x, "y": p.y, "w": p.w, "h": p.h}));
        let shown_meta = shown.and_then(|w| nc::window_meta(w, self.container, self.toplevel));
        json!({"ok": true, "project": self.project, "root": self.root, "open": self.open, "want": self.wanted_kind(), "say": waiting(&self.seen_info(), shown.is_some()), "dialogs": self.seen_info()["dialogs"], "notice": open_notice(&self.info).map(|(_, t)| t), "jobs": self.jobs, "local_map": self.info["local_map"], "ever_shown": self.ever_shown.len(), "conflicts": self.conflicts, "coedit": self.coedit,
            "state": self.info["state"], "reason": self.info["reason"], "mode": self.info["mode"], "pid": self.info["pid"],
            "holder": self.info["holder"], "cid": crate::hub::cid(), "sock": self.info["sock"], "pane": pane,
            "container": self.container.map_or(Value::Null, |c| { let mut v = g(c); v["xid"] = c.into(); v }),
            "toplevel": self.toplevel, "toplevel_depth": top_depth, "keys": self.keys, "handoff": self.handoff(),
            "frames": frames_src.iter().map(|f| { let mut v = g(f.window); v["xid"] = f.window.into(); v["kind"] = f.kind.into(); v["title"] = f.title.clone().into(); v }).collect::<Vec<_>>(),
            "shown": shown,
            "shown_root": shown_meta.map_or(Value::Null, |(_, (rx, ry), _, _)| json!({"x": rx, "y": ry})),
            "in_gpui_tree": shown_meta.map_or(false, |(_, _, _, ok)| ok),
            "platform": lc::Platform::current().as_str(),
            "lifecycle": self.lifecycle.as_json()})
    }
}
impl Drop for KicadPane { fn drop(&mut self) { if let Some((t, c)) = self.screen_key.take() { nc::note_pane_on_screen(t, c, false); } self.detach(); } }

/// At quit (the window's close, the app's quit): KiCad's holders out of every container of this window (nc::release_holders), before the
/// process ends and the X server destroys its windows with them.
pub fn release_all() { nc::release_holders(None); eprintln!("GPUI_LOG {}", json!({"kicad_release_at_quit": true})); }

impl Render for KicadPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prof!("ui.viewer.kicad");
        #[cfg(feature = "kicad-blood")]
        if self.native && self.is_away() && self.blood.is_some() {
            self.at_px = None;
            return crate::ui::with_rect(div().id("kicad-pane"), || "kicad:pane".to_string()).size_full().relative().bg(crate::theme::color(self.light, "bg")).child(self.away_card(cx));
        }
        #[cfg(feature = "kicad-blood")]
        if self.native {
            let kind = self.tab();
            if self.blood.is_none() {
                // the Gerber viewer has no document of the project: the page's own editor is under it
                let first = if kind == super::kicad_blood_embed::GERBERS { frame_for(&self.open) } else { kind.as_str() };
                let editor = super::kicad_blood_embed::acquire(&self.project, first, window, cx);
                self.show_editor(editor, cx);
            }
            let Some(editor) = self.blood.clone() else { unreachable!() };
            let focus = std::mem::take(&mut self.want_keys);
            let (gerbers, light) = (std::mem::take(&mut self.want_gerbers), self.light);
            editor.update(cx, |view, cx| { view.show(&kind, focus, window, cx); if !gerbers.is_empty() { view.open_gerbers(&gerbers, light, cx); } });
            let pane = cx.entity().downgrade();
            return crate::ui::with_rect(div().id("kicad-pane"), || "kicad:pane".to_string())
                .size_full().relative().overflow_hidden().child(editor)
                // here and not only in the main window: the editor may have a window of its own
                .on_action(cx.listener(|_, _: &crate::keys::CommentKicad, _, cx| cx.emit(PaneKey("ctrl-;".into())))) // i18n-ok: gpui keystroke
                // where the comment window goes
                .child(canvas(move |b, _, cx| { let _ = pane.update(cx, |p, _| p.at_px = Some(b)); }, |_, _, _, _| ()).absolute().size_full());
        }
        if let Some(words) = self.trouble.clone() {
            let c = |n: &str| crate::theme::color(self.light, n);
            return crate::ui::with_rect(div().id("kicad-pane"), || "kicad:pane".to_string()).size_full().relative().bg(c("panel")).px_6().flex().items_center().justify_center()
                .child(crate::ui::with_rect(div().id("kicad-trouble"), || "kicad:trouble".to_string()).max_w(px(460.)).text_center().text_color(c("dim")).child(trouble_words(&words, self.update_above)));
        }
        self.decide(window, cx);
        let light = self.light; let c = |n: &str| crate::theme::color(light, n);
        // a warm first Edit: nothing of the pane's own until KiCad's frame is up (the page draws the viewer's picture under it)
        let handoff = self.handoff();
        let say = if handoff { None } else { waiting(&self.seen_info(), self.want().is_some()) };
        // a notice during the start: said under "Starting KiCad…" (and in the strip, where it stays once the editor is up)
        let notice = say.as_ref().and_then(|_| open_notice(&self.info)).map(|(_, t)| t);
        let failed = self.failed();
        let unattached = embed_unattached(&self.seen_info(), self.want().is_some(), self.frames.is_empty(), self.unshown_asks, cfg!(windows));
        let app = app_instead(&self.seen_info(), cfg!(windows)) || unattached;
        let again = open_again(&self.seen_info()); let asked = lock_asked(&self.info);
        // no KiCad: the install row above (the person's Edit) or Edit, never a dead Try again
        let say = if no_kicad(&self.seen_info()) { Some(no_kicad_words(self.why == ShowBy::Deliberate)) }
            else if no_windows(&self.seen_info()) { Some(crate::i18n::t("gpui.c.kicad.nowindows")) } else { say };
        // Windows desktop / UIPI mismatch: KiCad is ready, but its window could not attach to our container HWND; explain + offer standalone app
        let say = if unattached { Some(crate::i18n::trs("KiCad started, but its window could not attach into this pane (the hub and Backplane may be running on different Windows desktops or privilege levels). Open KiCad as a separate app, or restart Backplane normally.")) } else { say };
        // macOS: in full screen KiCad's frame cannot be over the pane; it says so and offers the editor in a window of its own
        let say = if self.mac_full && self.info["state"] == "ready" { Some(crate::i18n::trs("KiCad cannot be shown here while Backplane is full screen on macOS. Pop it out into a window of its own, or leave full screen.")) } else { say };
        // macOS: KiCad's frame stays behind our window though we ordered it above (mac_host's bound): said, with Pop out, never a blank pane
        let buried = self.mac_buried && !self.mac_full && self.info["state"] == "ready";
        let say = if buried { Some(crate::i18n::t("gpui.c.kicad.mac.buried")) } else { say };
        let full = (self.mac_full || self.mac_buried) && self.info["state"] == "ready";
        let marker = self.marker.clone(); let end_marker = self.end_marker.clone(); let focus = self.focus.clone();
        let pane = cx.entity().downgrade();
        let keys = self.keys;
        let (top, cleared) = (self.toplevel, self.cleared.clone());
        let over_picture = self.over_picture && self.starting();
        let starting = say.is_some() && !failed && !again && !asked && !app && !full && !no_kicad(&self.seen_info()) && !no_windows(&self.seen_info());
        // its rect as `kicad:pane` (an e2e judges KiCad's frame against the pane as it is drawn now: a panel, Full size, Full screen change it)
        crate::ui::with_rect(div().id("kicad-pane"), || "kicad:pane".to_string()).size_full().relative().when(!handoff && !over_picture, |d| d.bg(c("panel"))).track_focus(&focus)
            // the keyboard's outline: always 2 px, coloured only while KiCad has the keyboard, so the editor's container keeps one size
            // (a border that came and went resized KiCad by 4 px at each hand-over: a relayout and repaint each time)
            // in a warm hand-over the outline is the pane's surface where it would be clear
            .when(!self.fit, |d| d.border_2()).border_color(if keys { c("accent") } else if handoff { c("panel") } else { Rgba { a: 0., ..c("accent") } })
            .child(canvas(
                move |b, window, _| {
                    let hb = window.insert_hitbox(b, HitboxBehavior::Normal);
                    *marker.lock().unwrap() = Some(hb.id);
                    hb
                },
                move |b, hb, window, _| {
                    // KiCad's canvas is behind our window's own layer: seen where that is clear, with all that is drawn after this blended over it.
                    // Without one the pane's ground stays.
                    let behind = canvas_behind(top);
                    if behind { window.paint_clear(b); }
                    cleared.set(behind);
                    let pane = pane.clone();
                    let end_marker = end_marker.clone();
                    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture { return }
                        let pane_hovered = hb.is_hovered(window);
                        let hit_after = if pane_hovered {
                            let after_id = end_marker.lock().unwrap().unwrap_or(hb.id);
                            window.hitbox_drawn_after(after_id).is_some_and(|(_, over)| {
                                over.iter().any(|b| b.contains(&ev.position))
                            })
                        } else {
                            false
                        };
                        if click_is_in_backplane(pane_hovered, hit_after) {
                            let _ = pane.update(cx, |this, cx| this.on_backplane_click(cx));
                        }
                    });
                },
            ).size_full())
            .when(self.is_away(), |d| d.child(self.away_card(cx)))
            // over the drawing: what KiCad does, small and along its foot
            .when_some(say.clone().filter(|_| over_picture), |d, s| d.child(div().absolute().left_0().right_0().bottom(px(16.)).px_6().flex().justify_center()
                .child(crate::ui::with_rect(div().id("kicad-starting"), || "kicad:starting".to_string()).max_w(px(460.)).px_3().py_2().flex().items_center().gap_2().bg(c("panel")).border_1().border_color(c("line")).rounded(crate::theme::round(3.)).text_size(crate::scale::tpx(12.)).text_color(c("text"))
                    .child(div().flex_none().child(crate::screens::kit::squinner(light, "kicad-pane", 16.))).child(div().min_w_0().child(s)))))
            .when_some(say.filter(|_| !self.is_away() && !over_picture), |d, s| d.child(div().absolute().inset_0().px_6().flex().flex_col().gap_3().items_center().justify_center().text_color(c("dim"))
                .when(starting, |d| d.child(crate::screens::kit::squinner(light, "kicad-pane", 24.)))
                .child(div().max_w(px(460.)).text_center().child(s))
                .when_some(notice, |d, n| d.child(crate::ui::with_rect(div().id("kicad-notice-start"), || "kicad:notice-start".to_string()).max_w(px(520.)).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(n)))
                .when(again, |d| d.child(crate::ui::with_rect(div().id("kicad-open-again"), || "kicad:open-again".to_string()).px_3().py_1().rounded_md().cursor_pointer()
                    .bg(c("accent")).text_color(c("text")).child(crate::i18n::t("gpui.c.kicad.open.again"))
                    .on_click(cx.listener(|this, _, _, cx| { this.reattach(); cx.notify(); }))))
                .when(asked, |d| d.child(div().flex().flex_row().gap_2()
                    .child(crate::ui::with_rect(div().id("kicad-lock-open"), || "kicad:lock-open".to_string()).px_3().py_1().rounded_md().cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Open anyway"))
                        .on_click(cx.listener(|this, _, _, cx| { this.rpc("editor.kicad.lock", json!({"project": this.project, "answer": "open"})); cx.notify(); })))
                    .child(crate::ui::with_rect(div().id("kicad-lock-cancel"), || "kicad:lock-cancel".to_string()).px_3().py_1().rounded_md().cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Cancel"))
                        .on_click(cx.listener(|this, _, _, cx| { this.rpc("editor.kicad.lock", json!({"project": this.project, "answer": "cancel"})); cx.notify(); })))))
                .when(failed, |d| d.child(crate::ui::with_rect(div().id("kicad-retry"), || "kicad:retry".to_string()).px_3().py_1().rounded_md().cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Try again"))
                    .on_click(cx.listener(|this, _, _, cx| { this.reattach(); cx.notify(); }))))
                .when(full, |d| d.child(crate::ui::with_rect(div().id("kicad-pop-full"), || "kicad:pop-full".to_string()).px_3().py_1().rounded_md().cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Pop out"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PaneKey("kicad-popout".into()))))))
                // the editor cannot be here: the same design in the KiCad app instead, by the person's own press (never by itself)
                .when(app, |d| d.child(crate::ui::with_rect(div().id("kicad-app"), || "kicad:app".to_string()).px_3().py_1().rounded_md().cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Open the KiCad app instead"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PaneKey("kicad-app".into()))))))))
            // Last of the pane's own hitboxes (after any inline `say` controls): everything drawn after it overlapping the pane
            // is a Backplane overlay (holes on Linux/Windows, covers_pane on macOS, and non-occluding overlay click cancellation).
            .child({ let end = self.end_marker.clone(); canvas(move |b, window, _| { *end.lock().unwrap() = Some(window.insert_hitbox(b, HitboxBehavior::Normal).id); }, |_, _, _, _| {}).absolute().inset_0() })
    }
}

#[cfg(test)]
mod tests {
    // KiCad's canvas in our own window (macOS): a pane at (710, 272), 2882 x 1704 px, on a 2x screen
    const PANE: super::nc::R = super::nc::R { x: 710, y: 272, w: 2882, h: 1704 };
    /// Whether a point (px, from the window's top left) shows KiCad: through the same two conversions as layer_host.rs, back from its layer.
    fn seen(over: &[super::nc::R], flipped: bool, x: f64, y: f64) -> bool {
        let (k, tall) = (2., 1000.); let (ax, ay, aw, ah) = super::layer_rect(PANE, k, tall, flipped);
        let (px, py) = (x / k - ax, if flipped { y / k } else { tall - y / k } - ay); // in the layer
        px >= 0. && py >= 0. && px < aw && py < ah && super::nc::cut(PANE, over).iter().any(|r| { let (x, y, w, h) = super::layer_rect(*r, k, ah, flipped); px > x && py > y && px < x + w && py < y + h })
    }
    #[test] fn with_nothing_over_it_the_whole_canvas_shows() {
        assert_eq!(super::nc::cut(PANE, &[]), vec![super::nc::R { x: 0, y: 0, w: 2882, h: 1704 }], "from the pane's own corner, not the window's");
        for f in [false, true] {
            assert_eq!(super::layer_rect(super::nc::cut(PANE, &[])[0], 2., 852., f), (0., 0., 1441., 852.));
            assert!(seen(&[], f, 711., 273.) && seen(&[], f, 3591., 1975.) && !seen(&[], f, 700., 273.));
        }
    }
    #[test] fn a_menu_over_the_panes_top_left_is_a_hole_just_there() {
        let menu = super::nc::R { x: 600, y: 100, w: 500, h: 700 }; // hangs over the pane's corner: down to (1100, 800)
        for f in [false, true] {
            assert!(!seen(&[menu], f, 720., 280.) && !seen(&[menu], f, 1090., 790.), "the menu, flipped {f}");
            assert!(seen(&[menu], f, 1110., 280.) && seen(&[menu], f, 720., 810.) && seen(&[menu], f, 3500., 1900.), "the canvas beside and below it, flipped {f}");
        }
        assert_eq!(super::layer_rect(super::nc::R { x: 0, y: 0, w: 390, h: 528 }, 2., 852., false), (0., 588., 195., 264.), "an unflipped layer counts from its bottom");
        assert_eq!(super::layer_rect(super::nc::R { x: 0, y: 0, w: 390, h: 528 }, 2., 852., true), (0., 0., 195., 264.));
    }
    #[test] fn a_press_belongs_to_where_it_went_down() {
        use super::{link_route as go, LinkEvent::*, Route::*};
        let (on, off) = ((1000., 1000.), (10., 10.));
        assert_eq!(go(on, PANE, &[], Down, true, false), (Kicad, true, true));
        assert_eq!(go(off, PANE, &[], Drag, true, true), (Kicad, true, true), "a drag from the canvas stays KiCad's outside it");
        assert_eq!(go(off, PANE, &[], Up, false, true), (Kicad, true, false), "and so does its end, though no button is down by then");
        assert_eq!(go(off, PANE, &[], Drag, false, true), (Kicad, true, true), "a drag read after the release: the release is still to come");
        assert_eq!(go(on, PANE, &[], Drag, true, false), (Ours, false, false), "a panel's edge dragged over the canvas");
        assert_eq!(go(on, PANE, &[], Up, false, false), (Ours, false, false));
        assert_eq!(go(on, PANE, &[], Other, false, false), (Kicad, true, false));
        assert_eq!(go(on, PANE, &[], Up, true, true), (Kicad, true, true), "another button is still held");
        // a release that a menu of KiCad's took: the next move lets go, and a press of ours is ours
        assert_eq!(go(off, PANE, &[], Other, false, true), (Ours, false, false));
        assert_eq!(go(off, PANE, &[], Down, true, true), (Ours, false, false));
    }
    #[test] fn a_backdrop_keeps_the_mouse_though_the_board_shows_through() {
        use super::{link_route as go, LinkEvent::*, Route::*};
        for e in [Down, Other] { assert_eq!(go((1000., 1000.), PANE, &[PANE], e, e == Down, false), (Ours, false, false)); }
        assert_eq!(go((0., 0.), super::nc::R { x: 0, y: 0, w: 0, h: 0 }, &[], Down, true, false).0, Ours, "a pane with no size");
    }
    #[test] fn the_canvas_stays_linked_while_another_page_is_on_show() {
        use super::{link_step as step, LinkStep::*};
        assert_eq!(step(true, false, true, true, false), Join, "a board in the editor interface");
        for (shell, plain) in [(true, false), (false, false), (true, true)] { for fork in [true, false] { assert_eq!(step(fork, false, false, shell, plain), Keep, "3D, Files, a thread with no design"); } }
        assert_eq!(step(true, false, true, false, false), Free, "Classic");
        assert_eq!(step(true, false, true, true, true), Free, "KiCad with its own bars");
        assert_eq!((step(true, true, true, true, false), step(true, true, false, true, false)), (Free, Free), "popped out");
        assert_eq!(step(false, false, true, true, false), Rest, "a project whose KiCad is not known yet: the others stay joined");
    }
    #[test] fn a_board_seen_before_is_still_joined() {
        let mut p = super::LinkPool::new();
        assert!(p.add(1, "a", 6).is_none()); p.switch(Some(1));
        assert!(p.add(2, "b", 6).is_none()); assert_eq!(p.active(), Some(1), "joined is not yet on show"); p.switch(Some(2));
        assert_eq!((p.active(), p.now().copied(), p.has(1)), (Some(2), Some("b"), true));
        p.switch(Some(1)); assert_eq!(p.now().copied(), Some("a"), "back on A with the link it had");
        p.switch(None); assert_eq!((p.active(), p.now().is_none(), p.has(1), p.has(2)), (None, true, true, true));
        p.switch(Some(9)); assert_eq!(p.active(), None, "one that is not here");
        assert_eq!(p.drain().iter().map(|l| l.0).collect::<Vec<_>>(), [2, 1]); assert!(!p.has(1));
    }
    #[test] fn the_longest_unused_board_goes_for_a_seventh() {
        let mut p = super::LinkPool::new();
        for i in 1..=6 { assert!(p.add(i, i, 6).is_none()); p.switch(Some(i)); }
        p.switch(Some(1)); // used again
        assert_eq!(p.add(7, 7, 6), Some((2, 2))); assert!(p.has(1) && p.has(7) && !p.has(2));
        assert_eq!(p.active(), Some(1));
        let mut one = super::LinkPool::new(); one.add(1, 1, 1); one.switch(Some(1));
        assert_eq!(one.add(2, 2, 1), None, "never the one on show, nor the new one"); assert!(one.has(1) && one.has(2));
    }
    #[test] fn a_kicad_that_ended_is_not_on_show() {
        let mut p = super::LinkPool::new(); p.add(1, "a", 6); p.add(2, "b", 6); p.switch(Some(1));
        assert_eq!(p.remove(2), Some("b")); assert_eq!(p.active(), Some(1));
        assert_eq!(p.remove(1), Some("a")); assert_eq!((p.active(), p.now().is_none(), p.remove(1)), (None, true, None));
        p.add(1, "new", 6); p.switch(Some(1)); assert_eq!(p.add(1, "newer", 6), None); assert_eq!(p.active(), None, "a process number used again is another KiCad");
    }
    #[test] fn a_right_click_is_ours_and_a_right_drag_is_kicads() {
        use super::{RightDo::*, RightEvent::*, RightPress};
        let some = |s: &str| { let s = s.to_string(); move || Some(s) };
        let mut r = RightPress::new();
        assert_eq!(r.step(Down { plain: true }, (100., 50.), some("down")), Keep);
        assert_eq!(r.step(Drag, (102., 52.), some("")), Keep, "a hand that shakes");
        assert_eq!(r.step(Up, (103., 52.), some("up")), Click((100., 50.), "down".into()), "where it went down");
        assert_eq!(r.step(Up, (103., 52.), some("up")), Pass, "once");
        // a pan: KiCad gets the press where it was, and everything after it as it comes, back within the slop too
        assert_eq!(r.step(Down { plain: true }, (100., 50.), some("down")), Keep);
        assert_eq!(r.step(Drag, (104., 50.), some("")), Keep, "4 points are not more than 4");
        assert_eq!(r.step(Drag, (104., 52.), some("")), PassBoth((100., 50.), "down".into()));
        assert_eq!((r.step(Drag, (100., 50.), some("")), r.step(Up, (100., 50.), some(""))), (Pass, Pass));
        // the release far off with no drag heard before it
        r.step(Down { plain: true }, (0., 0.), some("down")); assert_eq!(r.step(Up, (30., 0.), some("up")), PassBoth((0., 0.), "down".into()));
    }
    #[test] fn a_right_press_that_is_not_plain_is_kicads_at_once() {
        use super::{RightDo::*, RightEvent::*, RightPress};
        let mut r = RightPress::new();
        for e in [Down { plain: false }, Drag, Up, Free, Other] { assert_eq!(r.step(e, (1., 1.), || panic!("nothing to pack")), Pass, "{e:?}"); }
        assert_eq!(r.step(Down { plain: true }, (1., 1.), || None), Pass, "an event that cannot be packed is not held back");
        // the wheel or another button in the middle of it: KiCad gets the press first
        r.step(Down { plain: true }, (1., 1.), || Some("d".into())); assert_eq!(r.step(Other, (1., 1.), || None), PassBoth((1., 1.), "d".into()));
        // the release was lost (another app took it): no button left down in KiCad, and no click
        r.step(Down { plain: true }, (1., 1.), || Some("d".into())); assert_eq!((r.step(Free, (1., 1.), || None), r.step(Up, (1., 1.), || None)), (Pass, Pass));
    }
    #[test] fn a_linked_hand_in_asks_kicad_only_for_a_frame_not_on_show() {
        assert!(!super::hand_in_shows(true, Some("PCB"), "PCB"));
        assert!(super::hand_in_shows(true, Some("PCB"), "SCH") && super::hand_in_shows(true, None, "PCB") && super::hand_in_shows(false, Some("PCB"), "PCB"));
    }
    #[test] fn a_window_made_larger_has_not_only_moved() {
        let w = (100, 100, 1500, 900, 200);
        assert!(super::only_moved(Some(w), Some((40, 60, 1500, 900, 200))));
        assert!(!super::only_moved(Some(w), Some((0, 25, 1800, 1100, 200))) && !super::only_moved(Some(w), Some((100, 100, 1500, 900, 100))) && !super::only_moved(None, Some(w)));
    }
    #[test] fn a_panel_that_went_is_followed_only_when_it_stays_away() {
        let i = |l| super::nc::Insets { l, t: 1, r: 234, b: 38 };
        assert_eq!(super::fit_rest(i(1), i(306)).as_millis(), 120);
        assert!(super::fit_rest(i(306), i(1)).as_millis() > 500, "KiCad brings its left panel back after about 300 ms");
        assert_eq!(super::fit_rest(i(306), super::nc::Insets { l: 1, t: 40, r: 234, b: 38 }).as_millis(), 120, "one went and one came: the frame has to grow");
    }
    #[cfg(feature = "kicad-blood")]
    #[test]
    fn blood_folder_uses_panel_project_and_respects_explicit_file() {
        use super::blood_project;
        use serde_json::{json, Value};
        let viewer = json!({"designPanels":{"checks":{"project":"/repo/boards/a/a.kicad_pro"}}});
        assert_eq!(blood_project(&viewer, "/repo", "/repo"), "/repo/boards/a/a.kicad_pro");
        assert_eq!(blood_project(&viewer, "/repo/b.kicad_pcb", "/repo"), "/repo/b.kicad_pcb");
        assert_eq!(blood_project(&Value::Null, "/repo", "/repo"), "/repo");
    }

    #[test] fn a_package_without_windows_offers_no_button_that_does_nothing() {
        use serde_json::json;
        let info = json!({"state": "failed", "reason": "KiCad has no windows of its own in the installed package"});
        assert!(super::no_windows(&info) && !super::app_instead(&info, false) && !super::app_instead(&info, true));
        let other = json!({"state": "failed", "reason": "it did not start in 30 s"});
        assert!(!super::no_windows(&other) && super::app_instead(&other, false));
    }
    #[test] fn an_open_menu_leaves_the_board_and_a_dialog_covers_it() {
        assert!(super::menu_shows_board(true, false));
        assert!(!super::menu_shows_board(true, true), "a dialog over menu and board");
        assert!(!super::menu_shows_board(false, false), "any other layer is cut out as before");
    }
    #[test] fn only_what_comes_by_itself_is_waited_for_over_the_drawing() {
        use serde_json::json;
        for i in [json!({"state": "starting"}), json!({"state": "ready", "mode": "fork", "frames": []}), json!({})] { assert!(super::coming(&i, false), "{i}"); }
        for i in [json!({"state": "failed"}), json!({"state": "closed_unexpectedly"}), json!({"state": "starting", "lock_ask": {"path": "a"}})] { assert!(!super::coming(&i, false), "{i}"); }
        assert!(super::coming(&json!({"mode": "stock"}), false) && !super::coming(&json!({"mode": "stock"}), true));
    }
    #[test] fn embed_unattached_flags_windows_ready_fork_with_zero_holder_after_remounts() {
        use serde_json::json;
        let stuck = json!({"mode": "fork", "state": "ready", "holder": 0, "frames": [{"kind": "PCB", "shown": true, "window": 42}]});
        assert!(super::embed_unattached(&stuck, false, true, 3, true));
        assert!(!super::embed_unattached(&stuck, false, true, 2, true), "wait for 3 remount tries");
        assert!(!super::embed_unattached(&stuck, true, true, 5, true), "already have frame");
        assert!(!super::embed_unattached(&stuck, false, false, 5, true), "local container already has frames");
        assert!(!super::embed_unattached(&stuck, false, true, 5, false), "Windows-only guard");
        let attached = json!({"mode": "fork", "state": "ready", "holder": 999, "frames": [{"kind": "PCB", "shown": true, "window": 42}]});
        assert!(!super::embed_unattached(&attached, false, true, 5, true), "non-zero holder means attached");
        let starting = json!({"mode": "fork", "state": "starting", "holder": 0, "frames": []});
        assert!(!super::embed_unattached(&starting, false, true, 5, true), "still starting");
    }
    #[test] fn an_edits_waiting_hand_in_is_dropped_by_a_click_in_backplane() {
        assert!(super::hand_in_dropped(true, false, super::TurnedTo::Click));
        assert!(!super::hand_in_dropped(true, true, super::TurnedTo::Click), "KiCad has the keys already: nothing waits");
        assert!(!super::hand_in_dropped(false, false, super::TurnedTo::Click), "nothing waiting");
    }
    #[test] fn an_edits_waiting_hand_in_is_dropped_by_typing_in_backplane() {
        // every key, bound ones included (Enter, Backspace, Ctrl+V are the composer's actions): the interceptor runs before them
        let how = super::key_turns_to_backplane(None, "a").expect("an Edit pressed with the pointer: any key typed after drops");
        assert!(super::hand_in_dropped(true, false, how));
        assert_eq!(super::key_turns_to_backplane(Some(("enter", 0)), "enter"), None, "the Edit's own key (Enter from a menu) drops nothing");
        assert_eq!(super::key_turns_to_backplane(Some(("enter", 660)), "enter"), None, "nor its repeat after X11's ~660 ms delay");
        assert!(super::key_turns_to_backplane(Some(("enter", 800)), "enter").is_some(), "Enter again after a pause: the person typing");
        assert!(super::key_turns_to_backplane(Some(("enter", 30)), "backspace").is_some(), "another key at once: the person typing");
        assert!(!super::hand_in_dropped(true, true, how), "KiCad's forwarded reserved keys come while KiCad has the keys: nothing dropped");
    }
    /// #1199: on macOS KiCad's frame leaves the screen when the page lets the editor go (the viewer closed, another thread or page), not
    /// on a frame that only missed the pane's hitbox (our window inactive while KiCad has the keyboard, d563d8a5ab), and never while
    /// KiCad has a dialog open; it comes back only once the pane is drawn again.
    /// An automatic attach (the rail's design mode, a thread opened on its Board page) never hands the keyboard to KiCad by itself: not at
    /// the first show, not at the frames-change re-show (the pre-warm at 2 s, the checks' hidden schematic), not when the frame is placed
    /// again. KiCad gets it on the person's act (a click: `keys` true; `deliberate`: `want_keys` true), as on a deliberate pane.
    #[test] fn an_automatic_attach_never_hands_the_keyboard_in_until_the_person_acts() {
        use super::{hand_in_now, opening_wants_keys, ShowBy};
        let (board, other) = (Some(7_u64), Some(9_u64));
        let want = opening_wants_keys(ShowBy::Automatic);
        assert!(!want, "an automatic pane does not want the keyboard");
        // first show, the same frame placed again (a resize), the frames change's re-placement (another xid), back: nothing, with KiCad not holding the keys
        for (show, prev) in [(board, None), (board, board), (other, board), (board, other), (None, board)] {
            assert!(!hand_in_now(false, want, show, prev, false), "{show:?} after {prev:?}: no hand-in on an automatic pane");
        }
        // the person's click gave KiCad the keys (keys true): a new frame on show gets them, as on any pane
        assert!(hand_in_now(true, false, other, board, false));
        // deliberate() (Edit on the automatic pane): want_keys, the frame already on show gets them now
        assert!(hand_in_now(false, true, board, board, false));
        // a deliberate open: the first show hands in, as every pane always has
        assert!(opening_wants_keys(ShowBy::Deliberate) && hand_in_now(false, opening_wants_keys(ShowBy::Deliberate), board, None, false));
        // a KiCad dialog with the keys keeps them across a re-placement
        assert!(!hand_in_now(true, true, other, board, true));
        assert!(!hand_in_now(false, true, board, board, true), "an Edit never takes the keys from under KiCad's dialog");
    }
    /// The reconcile asks again and again for the design on show: one pane, a deliberate ask makes an automatic pane deliberate, and an
    /// automatic ask never takes a deliberate pane's keyboard state away.
    /// macOS: a press counts as the person's click on an automatic pane only with the pointer over the pane (#1400 review)
    #[test] fn only_a_press_over_the_pane_is_the_persons_click() {
        use super::pointer_over;
        let pane = (430, 158, 496, 517);
        assert!(pointer_over((600.0, 400.0), pane));
        assert!(pointer_over((430.0, 158.0), pane) && pointer_over((926.0, 675.0), pane), "edges count");
        assert!(!pointer_over((429.0, 400.0), pane) && !pointer_over((600.0, 676.0), pane), "outside");
        assert!(!pointer_over((200.0, 900.0), pane), "the composer, left and below the pane");
        assert!(!pointer_over((0.0, 0.0), (0, 0, 0, 0)), "no rect pushed yet");
    }
    /// macOS 15 (#1198): a press hands KiCad the keyboard only when it hit KiCad's frame with Backplane active and KiCad not, nothing
    /// drawn over the pane, no dialog, and the pane not leaving.
    #[test] fn only_the_persons_press_on_kicads_frame_with_backplane_active_hands_kicad_the_keys() {
        use super::press_hands_in;
        // #1198 (macOS 15): a press that hit KiCad's frame while Backplane is active and KiCad is not hands in
        assert!(press_hands_in(true, true, false, false, false, false));
        // a press that hit anything else (the composer, Backplane's own window, another app's window over the pane's area) never does
        assert!(!press_hands_in(false, true, false, false, false, false));
        // KiCad already active (26.5 activates it on the mouse-down; or it had the keys): nothing to do
        assert!(!press_hands_in(true, true, true, false, false, false));
        // Backplane not the active app (another app in front): not ours to hand over
        assert!(!press_hands_in(true, false, false, false, false, false));
        // Backplane drawing over the pane (a sheet, the palette, a lock question), or a dialog up: never
        assert!(!press_hands_in(true, true, false, true, false, false));
        assert!(!press_hands_in(true, true, false, false, true, false));
        // the pane leaving (View, a thread switch: the frame's last frames on screen): never brings KiCad back with the keyboard
        assert!(!press_hands_in(true, true, false, false, false, true));
    }
    #[test] fn frames_change_reshow_never_steals_focus_while_preserving_initial_edit() {
        use super::{decide_placement_focus, PlacementDecision};
        let board = Some(7632);
        let sym = Some(7633);
        let new_board = Some(9001);
        // 1. Deliberate Edit initial placement hands in focus.
        let d = decide_placement_focus(true, true, false, true, board, None, None, false, false, false, false);
        assert_eq!(d, PlacementDecision { hand_in: true, placed_show: board, next_last_show: board });
        let last_show = d.next_last_show;

        // 2. Schematic pre-warm changes frames (1 -> 2), resetting `placed` so `prev_show` is None while `last_show` keeps `board`.
        // Neither while KiCad is still active nor when the user clicks into Backplane (`!kicad_active_now` or `press`) does it re-hand focus.
        for (kicad_active_now, press) in [(true, false), (false, false), (true, true), (false, true)] {
            let d = decide_placement_focus(true, true, true, false, board, None, last_show, false, kicad_active_now, press, false);
            assert_eq!(
                d,
                PlacementDecision { hand_in: false, placed_show: board, next_last_show: board },
                "same-frame re-show after frames change must not hand in (active={kicad_active_now}, press={press})"
            );
        }

        // 3. Explicit user request on the same frame (`want_keys = true`, e.g. Edit again / Full size / tab click) still hands in.
        assert_eq!(
            decide_placement_focus(true, true, false, true, board, board, last_show, false, false, true, false),
            PlacementDecision { hand_in: true, placed_show: board, next_last_show: board }
        );

        // 4. Switching to a different frame (`sym != board`) with `want_keys = false`:
        // hands in only when KiCad held keys, is actively focused now, and no Backplane mouse press is under way.
        assert_eq!(
            decide_placement_focus(true, true, true, false, sym, board, last_show, false, true, false, false),
            PlacementDecision { hand_in: true, placed_show: sym, next_last_show: sym }
        );
        for (kicad_active_now, press) in [(false, false), (true, true), (false, true)] {
            assert_eq!(
                decide_placement_focus(true, true, true, false, sym, board, last_show, false, kicad_active_now, press, false),
                PlacementDecision { hand_in: false, placed_show: sym, next_last_show: sym },
                "frame switch must not steal focus back when Backplane is active or clicked (active={kicad_active_now}, press={press})"
            );
        }

        // 5. Automatic attach (`want_keys = false, keys = false`) never hands in on initial show, frames change, or frame switch.
        for (show, prev, last) in [(board, None, None), (board, None, board), (sym, board, board)] {
            assert_eq!(
                decide_placement_focus(true, true, false, false, show, prev, last, false, true, false, false),
                PlacementDecision { hand_in: false, placed_show: show, next_last_show: show }
            );
        }

        // 6. New KiCad restart clears `last_show` to None: deliberate open hands in; active KiCad with `keys` also hands in.
        assert_eq!(
            decide_placement_focus(true, true, false, true, new_board, None, None, false, false, false, false),
            PlacementDecision { hand_in: true, placed_show: new_board, next_last_show: new_board }
        );
        assert_eq!(
            decide_placement_focus(true, true, true, false, new_board, None, None, false, true, false, false),
            PlacementDecision { hand_in: true, placed_show: new_board, next_last_show: new_board }
        );

        // 7. Inactive window (`!has_rect`):
        // - Implicit switch while active defers and keeps `next_last_show` as `board` until `has_rect` becomes true.
        let deferred = decide_placement_focus(true, false, true, false, sym, board, last_show, false, true, false, false);
        assert_eq!(deferred, PlacementDecision { hand_in: false, placed_show: board, next_last_show: board });
        assert_eq!(
            decide_placement_focus(true, true, true, false, sym, deferred.placed_show, deferred.next_last_show, false, true, false, false),
            PlacementDecision { hand_in: true, placed_show: sym, next_last_show: sym }
        );
        // - Implicit switch while KiCad is inactive does not leave a pending focus steal when `has_rect` returns.
        let inactive_switch = decide_placement_focus(true, false, true, false, sym, board, last_show, false, false, false, false);
        assert_eq!(inactive_switch, PlacementDecision { hand_in: false, placed_show: sym, next_last_show: sym });
        assert_eq!(
            decide_placement_focus(true, true, true, false, sym, inactive_switch.placed_show, inactive_switch.next_last_show, false, true, false, false),
            PlacementDecision { hand_in: false, placed_show: sym, next_last_show: sym }
        );
        // - Explicit request (`want_keys = true`) without a rect while KiCad is inactive defers and hands in once `has_rect` returns.
        let explicit_deferred = decide_placement_focus(true, false, false, true, sym, board, last_show, false, false, false, false);
        assert_eq!(explicit_deferred, PlacementDecision { hand_in: false, placed_show: board, next_last_show: board });
        assert_eq!(
            decide_placement_focus(true, true, false, true, sym, explicit_deferred.placed_show, explicit_deferred.next_last_show, false, false, false, false),
            PlacementDecision { hand_in: true, placed_show: sym, next_last_show: sym }
        );
    }
    #[test] fn click_on_overlay_over_pane_cancels_pending_hand_in() {
        use super::{cancel_hand_in_on_click, click_is_in_backplane, decide_placement_focus, PlacementDecision};
        // Outside pane or blocked by an .occlude() overlay over the pane (menu, modal, Settings, palette):
        assert!(click_is_in_backplane(false, false));
        assert!(click_is_in_backplane(false, true));
        // Non-occluding Backplane overlay painted after `end_marker` (even while inline `say` status UI is visible):
        assert!(click_is_in_backplane(true, true));
        // Bare pane or the pane's own inline buttons before `end_marker`:
        assert!(!click_is_in_backplane(true, false));

        // Both occluded and non-occluding overlay clicks drop pending `want_keys` and `await_close` before the next placement.
        for (pane_hovered, hit_after) in [(false, false), (true, true)] {
            assert!(click_is_in_backplane(pane_hovered, hit_after));
            let (mut keys, mut want_keys, mut await_close) = (false, true, Some(77_u64));
            assert_eq!(cancel_hand_in_on_click(&mut keys, &mut want_keys, &mut await_close), (false, true));
            assert!(!keys && !want_keys && await_close.is_none());
            let board = Some(100_u64);
            assert_eq!(
                decide_placement_focus(true, true, keys, want_keys, board, board, board, false, false, false, false),
                PlacementDecision { hand_in: false, placed_show: board, next_last_show: board }
            );
        }
    }

    #[test] fn a_pane_waits_on_a_closing_kicad_until_its_process_is_gone() {
        use super::{still_closing, waiting_on};
        assert!(still_closing(41, &json!({"state": "ready", "pid": 41, "closing": true})));
        assert!(still_closing(41, &json!({"state": "unresponsive", "pid": 41, "closing": true})));
        assert!(!still_closing(41, &json!({"state": "ready", "pid": 41, "closing": false})), "its close refused: live again, the pane attaches to it");
        assert!(!still_closing(41, &json!({"state": "stopped", "pid": null})), "stopped: attach again (a fresh start)");
        assert!(!still_closing(41, &json!({"state": "failed", "pid": null})));
        assert!(!still_closing(41, &json!({"state": "starting", "pid": 57})), "another KiCad started: attach to it");
        assert!(waiting_on(&json!({"state": "closing"}), false, false).is_some_and(|w| w.contains("KiCad")), "the pane says KiCad is closing");
        assert_eq!(waiting_on(&json!({"state": "starting", "waits_previous": true}), false, false), waiting_on(&json!({"state": "closing"}), false, false), "a start held for the KiCad before it says the same");
        assert!(waiting_on(&json!({"state": "closing", "closing_ask": "Save Changes?"}), false, false).is_some_and(|w| w.contains("Save Changes?")), "and what it waits on");
        assert!(super::waits_on_close(super::ShowBy::Deliberate), "the person's Edit waits and starts fresh");
        assert!(!super::waits_on_close(super::ShowBy::Automatic), "an automatic pane goes: no KiCad started by itself after a close");
        assert!(super::closing_away(&json!({"state": "ready", "closing": true}), false), "off screen: the pane goes at the close");
        assert!(!super::closing_away(&json!({"state": "ready", "closing": true}), true), "on screen: the pane waits (wait_close)");
        assert!(!super::closing_away(&json!({"state": "ready", "closing": false}), false));
    }
    /// PR B: the person closing KiCad (the runtime's closedByPerson after starting or live) is told apart from an idle stop, a crash or a
    /// detach; once closed, only the person's own Edit opens that project again
    #[test] fn the_persons_close_is_its_own_event_and_holds_automatic_attaches_off() {
        use super::{may_attach, person_closed_kicad, ShowBy};
        let rt = |s: &str| json!({"runtime": {"session": s}});
        assert!(person_closed_kicad(&rt("live"), &rt("closedByPerson")));
        assert!(person_closed_kicad(&rt("starting"), &rt("closedByPerson")));
        assert!(!person_closed_kicad(&rt("closedByPerson"), &rt("closedByPerson")), "said once");
        for other in ["idleStopped", "failed", "cold"] { assert!(!person_closed_kicad(&rt("live"), &rt(other)), "{other}"); }
        let mut closed = std::collections::HashSet::new();
        assert!(may_attach(&closed, "/p/a.kicad_pro", ShowBy::Automatic));
        closed.insert("/p/a.kicad_pro".to_string());
        assert!(!may_attach(&closed, "/p/a.kicad_pro", ShowBy::Automatic));
        assert!(may_attach(&closed, "/p/a.kicad_pro", ShowBy::Deliberate), "the person's Edit always");
        assert!(may_attach(&closed, "/q/b.kicad_pro", ShowBy::Automatic), "another project");
    }
    #[test] fn a_repeated_attach_for_the_design_on_show_is_one_pane() {
        use super::{attach_step, ShowBy::*, AttachStep};
        assert_eq!(attach_step(false, Deliberate, Automatic), AttachStep::New, "another design (or none): a pane");
        assert_eq!(attach_step(true, Automatic, Automatic), AttachStep::Again);
        assert_eq!(attach_step(true, Deliberate, Automatic), AttachStep::Again, "an automatic ask on a deliberate pane changes nothing");
        assert_eq!(attach_step(true, Deliberate, Deliberate), AttachStep::Keys, "the person's Edit on their own pane: the keyboard to KiCad, and edit_again");
        assert_eq!(attach_step(true, Automatic, Deliberate), AttachStep::Promote);
    }
    /// #1199: a host push KiCad refuses (a DRC running past 300 ms) is sent again, the latest one, until taken; a newer push (a hide)
    /// replaces a waiting retry; an earlier push's answer decides nothing; an answer never coming is taken as lost.
    #[test] fn a_refused_host_push_is_sent_again_until_taken_and_a_newer_one_wins() {
        use super::{HostSends, HOST_RETRY_MS, HOST_RETRY_CAP_MS, HOST_LOST_MS};
        use serde_json::json;
        let ms = std::time::Duration::from_millis; let t0 = std::time::Instant::now();
        let show = json!({"x": 430, "width": 496, "height": 500, "visible": true, "raise": false}); let hide = json!({"x": 430, "width": 496, "height": 500, "visible": false, "raise": false});
        // a DRC well past 300 ms: refused, refused, refused, then taken; each retry the latest push, the wait growing to its cap
        let mut s = HostSends::default();
        s.sent(show.clone(), t0);
        let at = s.reply(false, t0 + ms(10)).expect("refused: a retry"); assert_eq!(at, t0 + ms(10 + HOST_RETRY_MS));
        assert_eq!(s.due(t0 + ms(100)), None, "not before its time");
        let mut now = at; let mut waits = vec![];
        for _ in 0..6 { assert_eq!(s.due(now), Some(show.clone()), "the latest push, again"); s.sent(show.clone(), now); let next = s.reply(false, now + ms(5)).unwrap(); waits.push((next - (now + ms(5))).as_millis() as u64); now = next; }
        assert_eq!(waits, vec![2 * HOST_RETRY_MS, 4 * HOST_RETRY_MS, HOST_RETRY_CAP_MS, HOST_RETRY_CAP_MS, HOST_RETRY_CAP_MS, HOST_RETRY_CAP_MS], "bounded, never a tight loop");
        assert_eq!(s.due(now), Some(show.clone())); s.sent(show.clone(), now); assert_eq!(s.reply(true, now + ms(5)), None, "taken: nothing more");
        assert_eq!(s.due(now + ms(60_000)), None);
        // a newer hide replaces a waiting retry of a show: the show is never sent again
        let mut s = HostSends::default();
        s.sent(show.clone(), t0); s.reply(false, t0).unwrap();
        s.sent(hide.clone(), t0 + ms(50));
        assert_eq!(s.due(t0 + ms(400)), None, "the hide in flight: no retry of the show");
        assert_eq!(s.reply(true, t0 + ms(60)), None);
        assert_eq!(s.due(t0 + ms(5_000)), None, "the hide taken: the closed viewer stays closed");
        // the same with the hide refused too: what is sent again is the hide
        let mut s = HostSends::default();
        s.sent(show.clone(), t0); s.reply(false, t0).unwrap(); s.sent(hide.clone(), t0 + ms(50)); let at = s.reply(false, t0 + ms(60)).unwrap();
        assert_eq!(s.due(at), Some(hide.clone()), "the latest wanted: the hide");
        // two in flight: the earlier one's refusal decides nothing, the latest's answer does
        let mut s = HostSends::default();
        s.sent(show.clone(), t0); s.sent(hide.clone(), t0 + ms(5));
        assert_eq!(s.reply(false, t0 + ms(10)), None, "an earlier push refused, the latest still to answer");
        assert_eq!(s.reply(true, t0 + ms(20)), None); assert_eq!(s.due(t0 + ms(5_000)), None, "the latest taken");
        // an answer that never comes (the hub reconnected): the latest push is due again once it is that late
        let mut s = HostSends::default();
        s.sent(show.clone(), t0); assert_eq!(s.next_look(), Some(t0 + ms(HOST_LOST_MS)));
        assert_eq!(s.due(t0 + ms(HOST_LOST_MS - 1)), None); assert_eq!(s.due(t0 + ms(HOST_LOST_MS)), Some(show.clone()));
    }
    /// #1199 (lane B): the watch's own path, from the first push with no answer at all to the push sent again; every push wakes it;
    /// a retry never raises; a new hub drops what the old one refused.
    #[test] fn the_watch_sends_an_unanswered_first_push_again_without_a_raise() {
        use super::{HostSends, HostStep, HOST_RETRY_MS, HOST_LOST_MS};
        use serde_json::json;
        let ms = std::time::Duration::from_millis; let t0 = std::time::Instant::now();
        let mut s = HostSends::default();
        let (tx, rx) = async_channel::bounded::<()>(1); s.set_wake(tx);
        assert_eq!(s.watch_step(t0), HostStep::Idle, "nothing sent: asleep");
        // the first push (a show with a raise), never answered (KiCad stopped)
        let show = json!({"x": 430, "width": 496, "height": 500, "visible": true, "raise": true});
        s.sent(show.clone(), t0);
        assert!(rx.try_recv().is_ok(), "the first push wakes the watch");
        assert_eq!(s.watch_step(t0 + ms(10)), HostStep::Look(ms(HOST_RETRY_MS)), "an answer outstanding: looked at again, bounded");
        let mut now = t0 + ms(10); let mut looks = 0;
        let sent = loop { match s.watch_step(now) { HostStep::Look(d) => { assert!(d <= ms(HOST_RETRY_MS) && d > ms(0)); now += d; looks += 1; } HostStep::Send(p) => break p, HostStep::Idle => panic!("asleep with an answer outstanding") } };
        assert!(now >= t0 + ms(HOST_LOST_MS) && looks <= (HOST_LOST_MS / HOST_RETRY_MS) as usize + 1, "sent again once the answer is that late ({looks} looks)");
        assert_eq!(sent["raise"], json!(false), "a retry never raises"); assert_eq!(sent["visible"], json!(true)); assert_eq!(sent["width"], json!(496));
        assert!(rx.try_recv().is_ok(), "the retry is a push of its own");
        // a refused retry: sent again, without a raise, until taken; then asleep
        let at = s.reply(false, now + ms(5)).unwrap();
        assert!(matches!(s.watch_step(now + ms(5)), HostStep::Look(_)));
        let HostStep::Send(again) = s.watch_step(at) else { panic!("due") }; assert_eq!(again["raise"], json!(false));
        s.reply(true, at + ms(5)); assert_eq!(s.watch_step(at + ms(6)), HostStep::Idle, "taken: asleep again");
        // a new hub: what the old one refused is not sent again
        s.sent(show.clone(), at + ms(10)); s.reply(false, at + ms(20)).unwrap(); assert_eq!(s.rejoined().map(|p| p["visible"].clone()), Some(json!(true)));
        assert_eq!(s.watch_step(at + ms(10_000)), HostStep::Idle, "rejoined: nothing of the old hub's is due");
        // the same KiCad after a reconnect, the pane's rect unchanged: pushed again (lane B), and not again once pushed
        use super::host_push_due;
        let r = Some((430, 153, 496, 500, true));
        assert!(!host_push_due(r, r, false), "unchanged: nothing");
        assert!(host_push_due(r, r, true), "unchanged, but the connection was made again: pushed");
        assert!(host_push_due(Some((430, 153, 496, 524, true)), r, false) && !host_push_due(None, r, true), "a new rect; no rect at all");
    }
    /// #1199 (e2e-macos 44314267887 leave a): a hand-in's fallback acts only while nothing came after it.
    #[test] fn a_hand_in_fallback_is_void_once_backplane_takes_the_keyboard_or_the_frame_leaves() {
        use super::yield_current;
        let mut g = 0u64; let mut next = || { g += 1; g };
        let click = next(); // the canvas click: yield_to takes generation 1
        assert!(yield_current(click, click), "nothing since: the fallback activates KiCad, as before");
        let x = next(); // the viewer's Close: focus of our window (cancel_yield)
        assert!(!yield_current(click, x), "Backplane took the keyboard: the fallback is skipped");
        let hide = next(); assert!(!yield_current(click, hide), "the frame left the screen: skipped");
        let again = next(); assert!(yield_current(again, again) && !yield_current(click, again), "a newer hand-in voids the older one only");
    }
    /// e2e-macos 44465483071 leave (b): the page's first layout 496x524, a frame later 496x500; one push, at 500 (#1199).
    #[test] fn a_show_waits_for_its_layout_to_settle() {
        use super::{show_settled, MAC_SHOW_HOLD_MS};
        let t0 = std::time::Instant::now(); let ms = |n| t0 + std::time::Duration::from_millis(n);
        let old = Some((430, 153, 496, 500, false));
        let mut held = None;
        assert!(!show_settled((430, 153, 496, 524, true), old, &mut held, true, ms(0)), "a show at a new rect waits a frame");
        assert!(show_settled((430, 153, 496, 500, true), old, &mut held, true, ms(22)) && held.is_none(), "settled at the rect last sent: sent");
        let mut held = None;
        assert!(!show_settled((430, 153, 496, 524, true), None, &mut held, true, ms(0)));
        assert!(!show_settled((430, 153, 496, 500, true), None, &mut held, true, ms(22)), "the layout changed: waits again");
        assert!(!show_settled((430, 153, 496, 500, true), None, &mut held, false, ms(40)), "the watch's look is not a second layout");
        assert!(show_settled((430, 153, 496, 500, true), None, &mut held, true, ms(44)) && held.is_none(), "the same rect twice: sent");
        let mut held = None;
        assert!(show_settled((430, 153, 496, 500, true), old, &mut held, true, ms(0)), "back at the rect last sent (a covering sheet closed): at once");
        assert!(show_settled((1, 2, 3, 4, true), Some((430, 153, 496, 500, true)), &mut held, true, ms(0)), "while shown every rect goes at once");
        assert!(show_settled((1, 2, 3, 4, false), old, &mut held, true, ms(0)), "a hide goes at once");
        let mut held = None;
        for (i, h) in [524, 510, 505, 502].iter().enumerate() { assert!(!show_settled((0, 0, 496, *h, true), None, &mut held, true, ms(i as u64 * 20))); }
        assert!(show_settled((0, 0, 496, 501, true), None, &mut held, true, ms(MAC_SHOW_HOLD_MS)), "a layout that keeps moving goes at the hold's end");
        let mut held = None;
        assert!(!show_settled((0, 0, 496, 524, true), None, &mut held, true, ms(0)));
        assert!(show_settled((0, 0, 496, 524, false), None, &mut held, true, ms(10)) && held.is_none(), "hidden again before it went: the held show is dropped");
    }
    /// THE RULE: the client orders its own window only, and never over or under another app's.
    #[test] fn the_client_orders_only_its_own_window_and_never_past_another_apps() {
        use super::{order_plan, OrderPlan::*, Who::*};
        // the frame above ours, KiCad's dialogs over it or between: well
        assert_eq!(order_plan(&[Frame, Ours]), Above);
        assert_eq!(order_plan(&[Kicad, Frame, Kicad, Ours, Other]), Above);
        // behind ours (a press brought ours up), nothing or only our own and KiCad's windows between: ours goes below the frame
        assert_eq!(order_plan(&[Ours, Frame]), OursBelow);
        assert_eq!(order_plan(&[Other, Ours, OurOther, Kicad, Frame, Other]), OursBelow);
        // another app's window between ours and the frame: ours would sink under it. Never: KiCad's to bring its frame up
        assert_eq!(order_plan(&[Ours, Other, Frame]), AskKicad);
        assert_eq!(order_plan(&[Ours, Kicad, Other, OurOther, Frame]), AskKicad);
        // the frame above another app's window that is above ours: ours would jump over that window. Never: KiCad's to bring it down
        assert_eq!(order_plan(&[Frame, Other, Ours]), AskKicad);
        // one of our own other windows between the frame and ours: not ours to reorder under it by moving the main window; KiCad's
        assert_eq!(order_plan(&[Frame, OurOther, Ours]), AskKicad);
        // the frame or our window not on screen: nothing
        assert_eq!(order_plan(&[Ours, Other]), Idle);
        assert_eq!(order_plan(&[Other, Frame]), Idle);
        assert_eq!(order_plan(&[]), Idle);
        // every arrangement of five windows: ours is moved only when no other app's window lies between it and the frame, so the
        // move (to just below the frame) crosses none
        let all = [Ours, Frame, Kicad, OurOther, Other];
        for a in 0..5 { for b in 0..5 { for c in 0..5 { for d in 0..5 { for e in 0..5 {
            let st = [all[a], all[b], all[c], all[d], all[e]];
            if st.iter().filter(|w| **w == Ours).count() != 1 || st.iter().filter(|w| **w == Frame).count() != 1 { continue }
            let (u, f) = (st.iter().position(|w| *w == Ours).unwrap(), st.iter().position(|w| *w == Frame).unwrap());
            if order_plan(&st) == OursBelow { assert!(u < f && !st[u + 1..f].contains(&Other), "{st:?}"); }
        } } } } }
    }
    /// The only window the macOS module ever orders is our own: one call site, on our own NSWindow, below the frame.
    #[test] fn the_macos_module_orders_no_window_but_ours() {
        let src = include_str!("native_child_mac.rs");
        let code: Vec<&str> = src.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
        let orders: Vec<&&str> = code.iter().filter(|l| l.contains("orderWindow:") || l.contains("orderFront") || l.contains("orderBack") || l.contains("orderOut") || l.contains("setLevel")).collect();
        assert_eq!(orders.len(), 1, "{orders:?}");
        assert!(orders[0].contains("ns_window(top)") && orders[0].contains("NSWindowBelow"), "{orders:?}");
        // and it reaches a window only through our own app's table (windowWithWindowNumber: answers nil for anyone else's)
        assert!(src.contains(r#"fn ns_window(n: u64) -> *mut c_void { unsafe { send_isize_arg(app(), c"windowWithWindowNumber:", n as isize) } }"#));
    }
    #[test] fn an_echo_of_our_show_never_overrides_a_later_choice_of_the_person() {
        use super::{on_active, Echo};
        use serde_json::json;
        let me = "gpui-1-2";
        let ours = |n: u64| json!({"cid": me, "seq": n});
        let mut none: Option<String> = None;
        // the bounce (run 0ec3f8): the remount's `show PCB` (5), the person's local Schematic after it (6), the change to PCB by show 5
        assert_eq!(on_active(&mut none, "PCB", &ours(5), me, 6), Echo::ChosenPast, "the remount's echo after the person's Schematic");
        // KiCad's own switch, an agent's, another window's: followed as before
        assert_eq!(on_active(&mut none, "SYMBOL_EDITOR", &json!("kicad"), me, 6), Echo::Follow, "KiCad's own editor request");
        assert_eq!(on_active(&mut none, "PCB", &json!("agent"), me, 6), Echo::Follow, "an agent's show");
        assert_eq!(on_active(&mut none, "PCB", &json!({"cid": "gpui-9-9", "seq": 2}), me, 6), Echo::Follow, "another app's show");
        assert_eq!(on_active(&mut none, "PCB", &json!({"cid": me, "seq": null}), me, 6), Echo::Follow, "our attach (no seq)");
        assert_eq!(on_active(&mut none, "PCB", &Value::Null, me, 6), Echo::Follow, "an older hub (no active_by)");
        assert_eq!(on_active(&mut none, "PCB", &ours(5), "", 6), Echo::Follow, "no cid of ours known");
        // our show with no choice of the person's since: followed
        assert_eq!(on_active(&mut none, "SCH", &ours(7), me, 6), Echo::Follow, "our show, nothing chosen after it");
        // the show the pane waits for, and another kind meanwhile (#1389)
        let mut p = Some("SCH".to_string());
        assert_eq!(on_active(&mut p, "PCB", &ours(5), me, 6), Echo::Waiting);
        assert_eq!(on_active(&mut p, "SCH", &ours(7), me, 6), Echo::Pending); assert!(p.is_none());
        assert_eq!(on_active(&mut p, "PCB", &json!("kicad"), me, 6), Echo::Follow, "then KiCad's own switch to the board: followed");
        // refused (review round 3): the hub set active=PCB for show 5 and kept it when KiCad refused, and publishes it at once with who
        // set it; whenever that info comes, the person's Schematic (6) after it wins
        assert_eq!(on_active(&mut none, "PCB", &ours(5), me, 6), Echo::ChosenPast, "a refused show's change, after the person's choice");
        // coalesced: Board (2) then 3D (4) quicker than the hub's publish, only the 3D's change seen; the person chose at 5; nothing of
        // ours is kept to swallow KiCad's own Board later
        assert_eq!(on_active(&mut none, "PCB_3D", &ours(4), me, 5), Echo::ChosenPast);
        assert_eq!(on_active(&mut none, "PCB", &json!("kicad"), me, 5), Echo::Follow);
        // lagging: the pane's info still said PCB as its Board show (6) went out; the hub's change says seq 6; the person's local
        // Schematic (7) after it
        assert_eq!(on_active(&mut none, "PCB", &ours(6), me, 7), Echo::ChosenPast);
        // Board (2), Schematic (4), Board (6) quicker than the hub, then a local Schematic (7): each change by an older show of ours is
        // not followed, in any order and however the hub folds them
        for (k, n) in [("PCB", 2), ("SCH", 4), ("PCB", 6)] { assert_eq!(on_active(&mut none, k, &ours(n), me, 7), Echo::ChosenPast); }
    }
    #[cfg(unix)]
    #[test] fn x_wake_thread_stops_on_hangup_even_with_unread_data() {
        use std::{io::Write, os::{fd::AsRawFd, unix::net::UnixStream}};
        let (reader, mut writer) = UnixStream::pair().unwrap();
        writer.write_all(b"x").unwrap();
        assert_eq!(super::x_socket_ready(reader.as_raw_fd()), Some(true));
        drop(writer);
        // another test that starts a program right now holds a copy of the writer until that program runs
        let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while super::x_socket_ready(reader.as_raw_fd()).is_some() && std::time::Instant::now() < end { std::thread::sleep(std::time::Duration::from_millis(5)); }
        assert_eq!(super::x_socket_ready(reader.as_raw_fd()), None);
    }
    #[test] fn prewarm_survives_partial_info_but_restarts_for_a_new_pid() {
        let mut warm = super::Prewarm::default();
        let t = std::time::Instant::now();
        let delay = std::time::Duration::from_secs(2);
        assert!(!warm.place(7, t));
        assert!(warm.place(7, t + delay));
        warm.observe(None);
        warm.observe(Some(7));
        assert!(!warm.place(7, t + delay * 2));
        assert!(!warm.place(7, t + delay * 3), "same process already warmed");
        warm.observe(Some(8));
        assert!(!warm.place(8, t + delay * 4), "restart gets its own delay");
        assert!(warm.place(8, t + delay * 5));
    }
    #[test] fn a_start_nobody_asked_for_that_fails_gives_the_drawing_back() {
        use super::{back_to_viewer, failed_words, no_kicad_words, ShowBy::{Automatic, Deliberate}};
        let none = json!({"state": "failed", "reason": "KiCad was not found: set its path in Settings > Editors"});
        let bare = json!({"state": "failed", "reason": "KiCad has no windows of its own in the installed package"});
        let slow = json!({"state": "failed", "reason": "no window in 60 s"});
        for i in [&none, &bare, &slow] {
            assert!(back_to_viewer(true, Automatic, i), "{i}");
            assert!(!back_to_viewer(true, Deliberate, i) && !back_to_viewer(false, Automatic, i), "the person's Edit and Classic keep the pane: {i}");
            assert!(!failed_words(i).is_empty(), "{i}");
        }
        assert_eq!(failed_words(&none), no_kicad_words(false)); assert!(failed_words(&slow).contains("no window in 60 s"));
        for i in [json!({"state": "starting"}), json!({"state": "ready"}), json!({"state": "closed_unexpectedly"}), json!({"state": "failed", "lock_ask": {"file": "a", "holder": "b"}}), Value::Null] { assert!(!back_to_viewer(true, Automatic, &i), "{i}"); }
    }
    #[test] fn a_package_that_cannot_open_the_design_leaves_the_drawing_until_edit() {
        use super::{empty_pane, trouble_words, unasked_trouble, ShowBy::{Automatic, Deliberate}};
        let other = Some("The installed KiCad package (18.6) is not the one this Backplane needs.");
        assert!(unasked_trouble(true, Automatic, other).is_some_and(|w| !w.is_empty() && w != "gpui.c.kicad.package.open"));
        assert_eq!(unasked_trouble(true, Deliberate, other), None, "the person's Edit has the pane, with the words and the update row");
        assert_eq!(unasked_trouble(false, Automatic, other), None, "Classic is as it was");
        assert_eq!(unasked_trouble(true, Automatic, None), None);
        let (above, none) = (trouble_words("It is 18.6.", true), trouble_words("It is 18.6.", false));
        assert!(above.starts_with("It is 18.6. ") && none.starts_with("It is 18.6. ") && above != none && !above.contains("gpui.") && !none.contains("gpui."), "{above} / {none}");
        assert!(none.contains("Backplane") && !none.contains("above"), "nothing is above: {none}");
        for (trouble, info, empty) in [(true, Value::Null, true), (false, json!({"state": "failed", "reason": "KiCad was not found"}), true), (false, json!({"state": "starting"}), false),
            (false, json!({"state": "ready"}), false), (false, Value::Null, false), (false, json!({"state": "failed", "lock_ask": {"file": "a", "holder": "b"}}), false)] {
            assert_eq!(empty_pane(trouble, &info), empty, "{trouble} {info}");
        }
    }
    #[test] fn an_early_edit_press_waits_for_the_viewer_then_edits() {
        use std::time::Duration;
        let p = |t, s| Some((t, Duration::from_secs(s)));
        assert_eq!(super::pending_edit_now(None, "t1", true), None, "nothing kept");
        assert_eq!(super::pending_edit_now(p("t1", 6), "t1", false), None, "still no file: keep waiting");
        assert_eq!(super::pending_edit_now(p("t1", 8), "t1", true), Some(true), "the file came: Edit now");
        assert_eq!(super::pending_edit_now(p("t1", 8), "t2", true), Some(false), "another thread: dropped");
        assert_eq!(super::pending_edit_now(p("t1", 61), "t1", true), Some(false), "a minute later: dropped");
    }
    use super::{belongs_to, hub_open_step, same_design_root};
    use serde_json::{json, Value};
    #[test] fn a_frame_kicad_closed_under_the_pane_is_noticed_and_the_page_goes_back_to_view_or_its_own_editor() {
        use super::{after_close, closed_frame};
        let i = |pid: u64, st: &str, kinds: &[&str]| json!({"pid": pid, "state": st, "frames": kinds.iter().map(|k| json!({"kind": k})).collect::<Vec<_>>()});
        assert_eq!(closed_frame(&i(7, "ready", &["PCB", "SCH"]), &i(7, "ready", &["SCH"]), "PCB").as_deref(), Some("PCB"), "Ctrl+W on the board");
        assert_eq!(closed_frame(&i(7, "ready", &["PCB", "SCH"]), &i(7, "ready", &["PCB"]), "PCB"), None, "another frame closed");
        use super::missing_frame; assert!(missing_frame(&i(7, "ready", &["SCH"]), "PCB") && !missing_frame(&i(7, "ready", &["PCB"]), "PCB") && !missing_frame(&i(7, "starting", &[]), "PCB"), "Edit asks again only for a frame KiCad no longer has");
        assert_eq!(closed_frame(&i(7, "ready", &["PCB"]), &i(8, "ready", &[]), "PCB"), None, "a new KiCad: its own wait");
        assert_eq!(closed_frame(&i(7, "ready", &["PCB"]), &i(7, "stopped", &[]), "PCB"), None, "KiCad gone: said as such");
        assert_eq!(closed_frame(&i(7, "starting", &[]), &i(7, "ready", &[]), "PCB"), None, "not open yet");
        assert_eq!(after_close("PCB", "PCB", &i(7, "ready", &["SCH"])), None, "the page's own editor closed: View");
        assert_eq!(after_close("FOOTPRINT_EDITOR", "PCB", &i(7, "ready", &["PCB"])).as_deref(), Some("PCB"), "an extra tab closed: the page's editor");
        assert_eq!(after_close("PCB_3D", "PCB", &i(7, "ready", &["SCH"])), None, "and View when that one is gone too");
    }
    /// Windows QA F2 (0.17): KiCad opened from a thread's worktree board (`E:\…\first-board\.backplane\worktrees\w`); the project became
    /// hardware and the page moved to the main checkout (`0|E:/…/first-board|`). The pane is that page's, not another thread's.
    #[test] fn a_pane_opened_on_the_worktree_twin_belongs_to_the_main_checkouts_page() {
        let wt = r"E:\bpqa\home\Backplane\first-board\.backplane\worktrees\backplane-42b232ed";
        let pcb = format!(r"{wt}\boards\ecc83\ecc83-pp.kicad_pcb");
        assert!(belongs_to(&pcb, wt, "p1", "0|E:/bpqa/home/Backplane/first-board|", "p1"));
        assert!(belongs_to(&pcb, wt, "p1", r"0|E:\bpqa\home\Backplane\first-board\|", "p1"), "however the root is written");
        assert!(same_design_root("/p/first-board/.backplane/worktrees/w", "/p/first-board"));
        assert!(same_design_root("/p/first-board/.backplane/worktrees/w/boards", "/p/first-board/boards"));
        assert!(!same_design_root("/p/first-board/.backplane/worktrees/w", "/p/other"), "another project's main checkout");
        assert!(!same_design_root("/p/first-board", "/p/first-board/.backplane/worktrees/w"), "main to a worktree is not the hub's move");
        assert!(!belongs_to(&pcb, wt, "p1", "0|E:/bpqa/home/Backplane/second-board|", "p2"), "another project");
    }
    #[test] fn switching_rail_pages_in_same_project_keeps_the_editor_pane() {
        assert!(belongs_to("/p/amp/amp.kicad_pcb", "/p/amp", "p1", "1|/p/amp|/p/amp/amp.kicad_sch", "p1"), "board -> schematic");
        assert!(belongs_to("/p/amp/amp.kicad_pcb", "/p/amp", "p1", "1|/p/amp|/p/amp/power.kicad_sch", "p1"), "board -> subsheet");
        assert!(belongs_to("/p/amp/amp.kicad_pcb", "/p/amp", "p1", "", "p1"), "3d page before STEP/GLB exists");
        assert!(!belongs_to("/p/amp/amp.kicad_pcb", "/p/amp", "p1", "0|/p/other|/p/other/b.kicad_pcb", "p2"), "another project");
    }
    #[test] fn only_board_schematic_and_3d_presses_move_kicad_never_files_diff_review_or_browser() {
        use super::rail_frame;
        use serde_json::json;
        // 0.17.0 QA (macOS): Schematic open in the pane, New thread, Files: the press asked KiCad for "PCB" and its board editor covered Files
        for page in ["files", "diff", "review", "browser", "mech", "split", "gerbers", "image", "pdf", "text", ""] { // i18n-ok: rail page kinds
            assert_eq!(rail_frame(page), None, "a {page:?} press must not set the KiCad pane open");
            assert_ne!(rail_frame(page), Some("PCB"), "a {page:?} press must never ask KiCad for its PCB editor");
        }
        assert_eq!(rail_frame("board"), Some("PCB"));
        assert_eq!(rail_frame("schematic"), Some("SCH"));
        assert_eq!(rail_frame("3d"), Some("PCB_3D"));
        // the hub-sync path keeps to the same pages: a pending Files press never re-opens the pane's editor
        let _ = crate::screens::viewer::rail_command(&json!({"open": ""}), false, None, "files");
        assert_eq!(crate::screens::viewer::editor_press(&json!({"open": ""})), None);
        crate::screens::viewer::forget_press();
    }
    #[test] fn stale_hub_open_never_reverts_a_rail_switch_while_svg_plots() {
        let mut last = "board".to_string();
        // Person clicked rail:Schematic (`cur_open` became "schematic"); hub's `viewer.open` is still "board" even after PRESSED expires.
        assert_eq!(hub_open_step("schematic", &mut last, "board", Some("schematic")), None);
        assert_eq!(hub_open_step("schematic", &mut last, "board", None), None, "stale board must not revert schematic");
        assert_eq!(last, "board");
        // Hub finishes plotting schematic and updates `viewer.open` -> "schematic": `last_hub_open` catches up with no duplicate switch.
        assert_eq!(hub_open_step("schematic", &mut last, "schematic", None), None);
        assert_eq!(last, "schematic");
        // Agent or remote client later changes `viewer.open` -> "3d": editor switches.
        assert_eq!(hub_open_step("schematic", &mut last, "3d", None), Some("3d"));
        assert_eq!(last, "3d");
    }
    #[test] fn remote_edit_target_and_strip_state_behave_safely() {
        use serde_json::json;
        assert!(super::hub_is_local(None));
        assert!(super::hub_is_local(Some("127.0.0.1:3797")));
        assert!(!super::hub_is_local(Some("desk.tail9e0cf2.ts.net:8451")));
        assert!(super::can_embed(Some("127.0.0.1:3797"), &json!({"id": "desk~t1", "mark": {"name": "desk"}})));
        assert!(!super::can_embed(Some("desk.tail9e0cf2.ts.net:8451"), &json!({"id": "t1"})));
        assert!(super::is_far_thread(&json!({"id": "desk~t1"})));
        assert!(super::is_far_thread(&json!({"id": "t1", "mark": {"name": "desk"}})));
        assert!(!super::is_far_thread(&json!({"id": "t1"})));

        let data = json!({
            "projects": [
                {"id": "desk~p1", "root": "/remote/home/amp"},
                {"id": "desk~p2", "root": "/remote/home/other"}
            ]
        });
        assert_eq!(
            super::remote_edit_target(&data, "0|/remote/home/amp|/remote/home/amp/boards/power/power.kicad_pcb", "desk~p1"),
            Some(("desk~p1".into(), "/remote/home/amp".into(), "boards/power/power.kicad_pcb".into()))
        );
        assert_eq!(
            super::remote_edit_target(&data, "0|/remote/home/amp|/etc/passwd", "desk~p1"),
            Some(("desk~p1".into(), "/remote/home/amp".into(), String::new()))
        );
        assert!(super::belongs_to("desk~p1", "/remote/home/amp", "desk~p1", "0|/remote/home/amp|b.kicad_pcb", "desk~p1"));
        assert!(!super::belongs_to("desk~p1", "/remote/home/amp", "desk~p1", "0|/remote/home/amp|b.kicad_pcb", "desk~p2"));

        let rs = super::remote_strip_state(&json!({
            "link": "desk",
            "state": "conflict",
            "locked": true,
            "lockHolder": "pid:remote-desk-p1-9",
            "conflicts": [{"rel": "board.kicad_pcb", "baseSha256": "a", "remoteSha256": "b"}],
            "lastError": ""
        })).unwrap();
        assert_eq!(rs.link, "desk");
        assert_eq!(rs.state, "conflict");
        assert!(rs.locked);
        assert_eq!(rs.conflicts, vec!["board.kicad_pcb"]);
        assert_eq!(rs.short, None);
        assert_eq!(super::remote_strip_state(&Value::Null), None);
        let short = |v: Value| super::remote_strip_state(&v).unwrap().short;
        assert_eq!(short(json!({"link": "desk", "cut": true, "here": 2048, "found": 2100})).unwrap(), "2048 of 2100 files here");
        assert_eq!(short(json!({"link": "desk", "cut": true, "here": 2048, "found": null})).unwrap(), "The first 2048 files are here");
        assert_eq!(short(json!({"link": "desk", "empty": true, "here": 12})).unwrap(), "The folder is empty on the other machine");
    }
    #[test] fn theme_sync_fires_on_initial_dark_attach_ready_restart_and_live_toggle() {
        use super::{should_sync_theme_on_info, theme_mode_str, theme_sync_needed};
        assert_eq!(theme_mode_str(false), "dark");
        assert_eq!(theme_mode_str(true), "light");

        // Regression (#2371): initial dark mode (pane_light=false, target_light=false, theme_sent=false)
        // must still trigger sync instead of being skipped because pane_light == target_light.
        assert!(theme_sync_needed(false, false, false), "initial dark mode must sync once");
        assert!(theme_sync_needed(true, true, false), "initial light mode must sync once");
        assert!(!theme_sync_needed(false, false, true), "already-synced dark mode needs no resend");
        assert!(!theme_sync_needed(true, true, true), "already-synced light mode needs no resend");
        assert!(theme_sync_needed(false, true, true), "live toggle dark -> light must sync");
        assert!(theme_sync_needed(true, false, true), "live toggle light -> dark must sync");

        // Ready transitions (initial launch or restart with new pid) must re-sync theme regardless of theme_sent.
        assert!(should_sync_theme_on_info(&Value::Null, &json!({"state": "ready", "pid": 100})));
        assert!(should_sync_theme_on_info(&json!({"state": "starting", "pid": 100}), &json!({"state": "ready", "pid": 100})));
        assert!(should_sync_theme_on_info(&json!({"state": "ready", "pid": 100}), &json!({"state": "ready", "pid": 200})), "restart pid change must re-sync");
        assert!(!should_sync_theme_on_info(&json!({"state": "ready", "pid": 100}), &json!({"state": "ready", "pid": 100})), "steady ready state must not spam");
        assert!(!should_sync_theme_on_info(&json!({"state": "starting", "pid": 100}), &json!({"state": "starting", "pid": 100})));
        assert!(!should_sync_theme_on_info(&json!({"state": "ready", "pid": 100}), &json!({"state": "stopped", "pid": 0})));

        // Deduplicating duplicate RPCs for the same (pid, light) while allowing unknown pid (0), restarts, and toggles.
        use super::should_send_theme_rpc;
        assert!(should_send_theme_rpc(None, 100, false));
        assert!(!should_send_theme_rpc(Some((100, false)), 100, false), "same pid + polarity must not resend");
        assert!(should_send_theme_rpc(Some((100, false)), 100, true), "polarity flip must resend");
        assert!(should_send_theme_rpc(Some((100, false)), 200, false), "new pid must resend");
        assert!(should_send_theme_rpc(Some((100, false)), 0, false), "unknown pid 0 always sends");
    }
}

/// Pure strip state derived from `kicad.coedit.<digest>` (priority: waiting_unsaved > active agent > undismissed notice).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoeditChip {
    WaitingUnsaved { doc_name: String },
    Active { paused: bool, label: String },
    Notice { seq: u64, kind: String, text: String },
}

/// Extract the strip chip to render for `kicad.coedit.<digest>`.
pub fn coedit_strip_state(coedit: &Value, dismissed_seq: u64) -> Option<CoeditChip> {
    if coedit["waiting_unsaved"] == true {
        let doc_name = coedit["waiting_doc"]
            .as_str()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Some(CoeditChip::WaitingUnsaved { doc_name });
    }
    if let Some(act) = coedit.get("active").filter(|v| v.is_object()) {
        let state = act["state"].as_str().unwrap_or("");
        if matches!(state, "working" | "paused") {
            let paused = state == "paused";
            let task = act["task"].as_str().unwrap_or("").trim();
            let prefix = if paused { "Agent paused" } else { "Agent editing" };
            let label = if task.is_empty() { format!("{prefix}\u{2026}") } else { format!("{prefix}: {task}") };
            return Some(CoeditChip::Active { paused, label });
        }
    }
    let seq = coedit["seq"].as_u64().unwrap_or(0);
    let text = coedit["text"].as_str().unwrap_or("").trim();
    if seq > 0 && seq != dismissed_seq && !text.is_empty() {
        return Some(CoeditChip::Notice {
            seq,
            kind: coedit["kind"].as_str().unwrap_or("").to_string(),
            text: text.to_string(),
        });
    }
    None
}

/// Summary of remote mirror sync/lock/conflict state for the pane's strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteStripState {
    pub link: String,
    pub state: String,
    pub locked: bool,
    pub lock_holder: String,
    pub conflicts: Vec<String>,
    pub last_error: String,
    /// What it says when the mirror does not have every file.
    pub short: Option<String>,
}

/// "2048 of 2100 files here" for a mirror that does not have every file (`cut`, `here`, `found` of the hub's state), that the folder is empty there (`empty`), else None.
pub fn files_here(sync: &Value) -> Option<String> {
    if sync["empty"] == true { return Some(crate::i18n::t("mirror.empty")) }
    let n = |k: &str| sync[k].as_u64().map(|n| n.to_string());
    if sync["cut"] != true { return None }
    let here = n("here")?;
    Some(match n("found") { Some(of) => crate::i18n::tf("mirror.short", &[("here", here.into()), ("of", of.into())]), None => crate::i18n::tf("mirror.short.unknown", &[("here", here.into())]) })
}

/// Extract `RemoteStripState` from `kicad.remote.<digest>` (or `attach["remote"]`).
pub fn remote_strip_state(remote_info: &Value) -> Option<RemoteStripState> {
    let link = remote_info["link"].as_str().filter(|s| !s.is_empty())?.to_string();
    let conflicts = remote_info["conflicts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["rel"].as_str().map(str::to_string))
        .collect();
    Some(RemoteStripState {
        link,
        state: remote_info["state"].as_str().unwrap_or("synced").to_string(),
        locked: remote_info["locked"] == true,
        lock_holder: remote_info["lockHolder"].as_str().unwrap_or("").to_string(),
        conflicts,
        last_error: remote_info["lastError"].as_str().unwrap_or("").to_string(),
        short: files_here(remote_info),
    })
}

/// Whether `hub_addr` points to a hub on this local machine.
pub fn hub_is_local(hub_addr: Option<&str>) -> bool {
    match hub_addr.map(|a| a.rsplit_once(':').map_or(a, |(h, _)| h)) {
        Some(h) => h.is_empty() || matches!(h, "127.0.0.1" | "localhost" | "[::1]"),
        None => true,
    }
}

/// Whether `thread` belongs to a linked remote machine rather than this hub.
pub fn is_far_thread(thread: &Value) -> bool {
    thread["mark"]["name"].as_str().is_some_and(|m| !m.is_empty())
        || thread["id"].as_str().is_some_and(|id| id.contains('~'))
}

/// Whether this window can hold an embedded KiCad pane (hub runs on this local machine, including remote-project mirrors).
pub fn can_embed(hub_addr: Option<&str>, _thread: &Value) -> bool {
    hub_is_local(hub_addr)
}

/// Whether this window can hold the thread's KiCad: the hub is on this machine (the editor runs beside it) and the thread is not another machine's.
pub fn local(hub_addr: Option<&str>, thread: &Value) -> bool {
    !is_far_thread(thread) && hub_is_local(hub_addr)
}

/// A pane's container after View, kept for its next Edit (detach, decide).
struct Kept { toplevel: u64, project: String, container: u64, ever_shown: Vec<u64>, rect: Option<nc::R> }
static KEPT: std::sync::Mutex<Vec<Kept>> = std::sync::Mutex::new(Vec::new());
const KEEP: usize = 3;
/// Keep `k` (replacing one of the same window and project); answers those let go to stay within KEEP.
fn keep(k: Kept) -> Vec<Kept> {
    let mut m = KEPT.lock().unwrap();
    let mut out: Vec<Kept> = Vec::new();
    if let Some(i) = m.iter().position(|x| x.toplevel == k.toplevel && x.project == k.project) { out.push(m.remove(i)); }
    m.push(k);
    while m.len() > KEEP { out.push(m.remove(0)); }
    out.retain(|o| !m.iter().any(|x| x.container == o.container));
    out
}
fn take_kept(toplevel: u64, project: &str) -> Option<Kept> {
    let mut m = KEPT.lock().unwrap();
    m.iter().position(|x| x.toplevel == toplevel && x.project == project).map(|i| m.remove(i))
}

/// Whether this hub's KiCad runtime has GerbView in process (a session said `embed-gerbview`).
pub static GERBVIEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether "Open in GerbView" is offered on this page: by that runtime, or by the built-in editor, whose Gerber viewer it then is.
pub fn gerbview_offered(_viewer: &Value) -> bool {
    #[cfg(feature = "kicad-blood")]
    if _viewer["kicadEngine"] != "legacy" && super::kicad_blood_embed::found() { return true }
    GERBVIEW.load(std::sync::atomic::Ordering::Relaxed)
}
/// A Gerber set asked for while its design's page was still on the way (EDIT_PENDING): opened with the pane (edit_pending_due), in the thread it was asked in.
static GERBERS_PENDING: std::sync::Mutex<Option<(String, Vec<String>)>> = std::sync::Mutex::new(None);
/// The project last asked warm (kicad_warm), so each project shown in a row is asked once.
static WARM_LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
/// The early-Edit e2e: BACKPLANE_GPUI_TEST_KEY_HOLD_MS=N keeps the viewer's file key out of the pictures for the client's first N ms (a
/// slow first preview, as on bp-win after an update), and with it the project, so Edit has nothing to open until then. Off unless set.
pub fn test_hold_key(data: &mut Value) {
    if !test_holding() { return }
    let v = &mut data["thread"]["viewer"];
    if v.is_object() { v["key"] = json!(""); if let Some(ps) = v["panes"].as_array_mut() { for p in ps { p["key"] = json!(""); } } }
}
/// Within BACKPLANE_GPUI_TEST_KEY_HOLD_MS of the client's first picture: Edit finds nothing to open (the project's folder too).
fn test_holding() -> bool {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let Some(ms) = std::env::var("BACKPLANE_GPUI_TEST_KEY_HOLD_MS").ok().and_then(|v| v.parse::<u64>().ok()) else { return false };
    T0.get_or_init(std::time::Instant::now).elapsed() < std::time::Duration::from_millis(ms)
}
/// The editor the next Edit opens the pane on, when not the page's own (the rail's Simulation: SIM); taken by kicad_edit when it acts.
static EDIT_TAB: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// An Edit pressed before the viewer knew its file: the thread, and when (kept 60 s).
static EDIT_PENDING: std::sync::Mutex<Option<(String, std::time::Instant, Option<String>)>> = std::sync::Mutex::new(None);
/// The kept open's kind (an automatic attach before the viewer had a file stays automatic when it is acted on)
static EDIT_PENDING_WHY: std::sync::Mutex<ShowBy> = std::sync::Mutex::new(ShowBy::Deliberate);
/// BACKPLANE_KICAD_DEBUG: each change of what the Edit button says ("edit", "opening", "view"), as drawn (a screenshot's timing cannot
/// prove the "Opening…" of an early press: Carbon, bp-win key-hold runs, Nov 14).
pub fn log_edit_label(kind: &str) {
    static LAST: std::sync::Mutex<&'static str> = std::sync::Mutex::new("");
    if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_none() { return }
    let k: &'static str = match kind { "opening" => "opening", "view" => "view", _ => "edit" };
    let mut l = LAST.lock().unwrap();
    if *l != k { *l = k; eprintln!("GPUI_LOG {}", json!({"kicad_edit_label": k})); }
}
/// Whether an Edit press waits on this thread's first picture (the button says Opening…).
pub fn edit_pending(thread: &str) -> bool { EDIT_PENDING.lock().unwrap().as_ref().is_some_and(|(t, at, _)| t == thread && at.elapsed() < std::time::Duration::from_secs(60)) }
/// What to do with a kept press on a picture: Edit now (the viewer has a target), keep waiting, or drop it (another thread, or stale).
pub fn pending_edit_now(pending: Option<(&str, std::time::Duration)>, thread: &str, has_target: bool) -> Option<bool> {
    let (t, age) = pending?;
    if t != thread || age > std::time::Duration::from_secs(60) { return Some(false) }
    has_target.then_some(true)
}

impl crate::Backplane {
    /// The hub's `editor.kicad.<digest>` (JSON text; "" when the editor went away): kept, and given to the pane when it is this project's.
    pub(crate) fn kicad_info(&mut self, digest: String, text: &str, cx: &mut Context<Self>) {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        // the runtime has GerbView in process (any of its sessions says embed-gerbview): Backplane's Gerbers page offers "Open in GerbView"
        if v["embed_caps"].as_array().is_some_and(|a| a.iter().any(|c| c == "embed-gerbview")) { GERBVIEW.store(true, std::sync::atomic::Ordering::Relaxed); }
        if v.is_null() { self.screens.kicad_infos.remove(&digest); } else { self.screens.kicad_infos.insert(digest.clone(), v.clone()); }
        let (has_pane, matched, pane_proj) = match self.screens.kicad.clone() {
            Some(p) => {
                let (m, prj) = { let pr = p.read(cx); (pr.matches(&v), pr.project.clone()) };
                let idle_away = m && (closed_idle_away(&p.read(cx).info, &v, p.read(cx).in_page) || closing_away(&v, p.read(cx).in_page));
                if m { for p in self.kicad_panes() { p.update(cx, |p, cx| p.set_info(v.clone(), cx)); } }
                // #1345: closed as idle while the person was away: coming back shows Backplane's viewer, never a pane on a KiCad that is gone
                if idle_away { eprintln!("GPUI_LOG {}", json!({"kicad_idle_closed_away": prj, "by": "stopped"})); self.kicad_view(cx); }
                else if m { self.kicad_auto_failed(cx); }
                (true, m, prj)
            }
            None => (false, false, String::new()),
        };
        eprintln!("GPUI_LOG {}", json!({"kicad_info": digest, "gone": text.is_empty(), "state": v["state"], "mode": v["mode"], "pid": v["pid"], "active": v["active"], "frames": v["frames"].as_array().map_or(0, Vec::len), "dialogs": v["dialogs"], "project": v["project"], "root": v["root"], "has_pane": has_pane, "matched": matched, "pane_project": pane_proj}));
    }
    /// A start of KiCad that Studio asked for failed: the viewer comes back with the reason under it (`back_to_viewer`).
    fn kicad_auto_failed(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.screens.kicad.clone() else { return };
        let (why, info) = { let p = p.read(cx); (p.why, p.info.clone()) };
        if self.screens.kicad_window.is_some() || !back_to_viewer(self.screens.shell.on, why, &info) { return }
        eprintln!("GPUI_LOG {}", json!({"kicad_attach": "failed", "automatic": true, "reason": info["reason"]}));
        // (on another thread's page, where the person may be by now, nothing is said)
        if self.kicad_for(&self.data["thread"], cx).is_some() { crate::screens::shell::gave_up(self, failed_words(&info)); }
        self.kicad_view(cx);
    }
    /// Direct reply from an `editor.kicad.*` RPC: surface synchronous attach refusals on the pane and seed initial info if `KicadEditor` has not arrived yet.
    pub(crate) fn kicad_reply(&mut self, method: String, reply: Value, cx: &mut Context<Self>) {
        // the hub builds no pre-warmed frame (refused for memory, no GUI route, a runtime without it, or an error): nothing will
        // take the foreground, so the pane's pre-warm guard stops instead of watching to its 60 s cap (lane B, 676b72333)
        if method == "editor.kicad.prewarm" && prewarm_builds_nothing(&reply) {
            if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, _| p.prewarm_guard = None); }
        }
        if reply["ok"] != true {
            let why = crate::hub::rpc_error(&reply);
            // macOS: KiCad refused a host push (a task running: "SetHostGeometry: a task is running: DRC", e2e-macos 44274808579, the
            // frame then never shown): the latest push is sent again until KiCad takes it or a newer one replaces it (HostSends)
            if method == "editor.kicad.host" {
                let at = self.screens.host_sends.borrow_mut().reply(false, std::time::Instant::now());
                eprintln!("GPUI_LOG {}", json!({"kicad_host_refused": why, "id": reply["id"], "retry_ms": at.map(|t| t.saturating_duration_since(std::time::Instant::now()).as_millis() as u64), "at_ms": crate::screens::kcomment::epoch_ms() as u64}));
                self.host_retry_watch(cx);
            }
            if method == "editor.kicad.save_continue" {
                for p in self.kicad_panes() { p.update(cx, |p, cx| p.save_refused(why.clone(), cx)); }
            }
            if method == "editor.kicad.attach" {
                if let Some(p) = self.screens.kicad.clone() {
                    p.update(cx, |p, cx| p.set_info(json!({"state": "failed", "reason": why}), cx));
                }
                self.kicad_auto_failed(cx);
            }
            return;
        }
        // a late automatic attach or show, for a KiCad session that is gone (the hub's `stale`): the pane it made goes, nothing reopens
        if matches!(method.as_str(), "editor.kicad.attach" | "editor.kicad.show") && reply["stale"] == true {
            eprintln!("GPUI_LOG {}", json!({"kicad_stale": method, "generation": reply["generation"], "session": reply["session"]}));
            if self.screens.kicad.as_ref().is_some_and(|p| p.read(cx).why == ShowBy::Automatic) { crate::screens::shell::refused(self, reply["held"] == true); self.kicad_view(cx); }
            return;
        }
        if method == "editor.kicad.host" { self.screens.host_sends.borrow_mut().reply(true, std::time::Instant::now()); eprintln!("GPUI_LOG {}", json!({"kicad_host_reply": reply["applied"], "why": reply["why"], "error": reply["error"], "id": reply["id"], "at_ms": crate::screens::kcomment::epoch_ms() as u64})); }
        // its KiCad is closing (the hub never attaches to it): the pane waits and attaches again once it has ended
        if method == "editor.kicad.attach" && reply["closing"] == true {
            if let Some(p) = self.screens.kicad.clone() {
                if let Some(pro) = reply["project"].as_str().filter(|s| !s.is_empty()) { let pro = pro.to_string(); p.update(cx, |p, _| p.bound = pro); }
                let pid = reply["pid"].as_u64().unwrap_or(0);
                // only the person's own Edit waits and starts a fresh KiCad: an automatic pane goes, as for a stale attach
                if waits_on_close(p.read(cx).why) { p.update(cx, |p, cx| p.wait_close(pid, cx)); }
                else { eprintln!("GPUI_LOG {}", json!({"kicad_attach_closing": pid, "automatic": true, "project": reply["project"]})); self.kicad_view(cx); }
            }
            return;
        }
        if method == "editor.kicad.attach" && reply["state"].is_string() {
            let mut v = reply;
            if let Some(obj) = v.as_object_mut() { obj.remove("t"); obj.remove("id"); obj.remove("ok"); }
            if let Some(p) = self.screens.kicad.clone() {
                // the reply to this pane's own attach: it binds the pane to the project the hub resolved
                if let Some(pro) = v["project"].as_str().filter(|s| !s.is_empty()) { let pro = pro.to_string(); p.update(cx, |p, _| p.bound = pro); }
                if v["remote"].is_object() { let r = v["remote"].clone(); p.update(cx, |p, cx| p.set_remote_info(r, cx)); }
                let apply = {
                    let pr = p.read(cx);
                    pr.matches(&v) && (pr.info.is_null() || v["state"] == "ready")
                };
                if apply { for p in self.kicad_panes() { p.update(cx, |p, cx| p.set_info(v.clone(), cx)); } }
                // info that came before the reply (kept by digest) applies now
                let late: Vec<Value> = self.screens.kicad_infos.values().cloned().collect();
                for i in late { if p.read(cx).matches(&i) { for p in self.kicad_panes() { p.update(cx, |p, cx| p.set_info(i.clone(), cx)); } } }
                self.kicad_auto_failed(cx);
            }
        } else if matches!(method.as_str(), "editor.kicad.remote.reload" | "editor.kicad.remote.save_copy")
            && reply["remote"].is_object()
        {
            if let Some(p) = self.screens.kicad.clone() {
                let _ = p;
                for p in self.kicad_panes() { let r = reply["remote"].clone(); p.update(cx, |p, cx| p.set_remote_info(r, cx)); }
            }
        }
    }
    /// A thread is shown: its project's KiCad kept warm in the hub (`editor.kicad.warm`; the hub decides whether, embed.rs `warm_decision`), so
    /// Edit draws the editor at once instead of starting KiCad. Asked once per project shown in a row; only for a hub on this machine. Linux
    /// for now (a fork started with no window to live in parks its frames; Windows not yet checked).
    pub(crate) fn kicad_warm(&mut self) {
        let thread = &self.data["thread"];
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_pic": thread["id"], "viewer_open": thread["viewer"]["open"], "panel": self.data["panel"], "editing": self.screens.kicad.is_some()})); }
        if !cfg!(target_os = "linux") { return }
        if is_far_thread(thread) { return }
        if !local(self.screens.attacher.target.as_ref().map(|t| t.addr.as_str()), thread) { return }
        let tid = crate::screens::attach::raw_id(thread["id"].as_str().unwrap_or(""));
        if tid.is_empty() { return }
        let pid = crate::keys::project_of(&self.data, tid);
        // the board Edit will open (the viewer's own file once the hub's picture says it), not only the folder: in a folder of several
        // boards the folder resolves to its first one, and the board the person edits started cold (Nov 13, Framework_Expansion_Cards:
        // Day_01 warmed, Day_11 opened in 10.3 s)
        let key = crate::screens::viewer::shown_key(&thread["viewer"]);
        let Some((project, root)) = edit_target(&self.data, &key, &pid) else { return };
        // Before a viewer is open only the directory may be known. Never
        // prelaunch a legacy process while waiting for the native project.
        #[cfg(feature = "kicad-blood")]
        if thread["viewer"]["kicadEngine"] != "legacy"
            && super::kicad_blood_embed::enabled(&self.data["settings"]) { return }
        let project = warm_target(project, root);
        { let mut last = WARM_LAST.lock().unwrap(); if *last == project { return } *last = project.clone(); }
        let display = std::env::var("DISPLAY").unwrap_or_default();
        let _ = self.tx.try_send(Command::Rpc("editor.kicad.warm".into(), Secret(json!({"project": project, "display": display, "theme": if self.light() { "light" } else { "dark" }})), "kicad"));
    }
    pub(crate) fn kicad_rejoin(&mut self, cx: &mut Context<Self>) {
        // a new hub (a restart ends its KiCads): the shown project is asked warm again
        WARM_LAST.lock().unwrap().clear(); self.kicad_warm();
        let dropped = self.screens.host_sends.borrow_mut().rejoined();
        // the same hub and KiCad, connected again: a push lost with the connection is not resent by anything else (an unchanged rect
        // pushes nothing, and set_info clears host_sent only for another KiCad): the pane pushes its state again, and with no pane a
        // hide that was the latest wanted is sent again (a hide is never stale: a new KiCad starts with its frames hidden)
        if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, cx| { p.host_unsent = true; p.reattach(); cx.notify(); }); }
        else if let Some(hide) = dropped.filter(|d| d["visible"] == false) {
            self.screens.host_sends.borrow_mut().sent(hide.clone(), std::time::Instant::now());
            let _ = self.tx.try_send(Command::Rpc("editor.kicad.host".into(), Secret(hide), "kicad"));
        }
    }
    /// Edit: the thread's design in the real KiCad, in the pane (the page stays on the rail's Board, Schematic or 3D).
    /// "Open in GerbView" on a Gerber set: the Board page with Edit on (the pane attaches where it is drawn), then the set in KiCad's
    /// GerbView (lane B's open_gerbers, once the pane is attached and KiCad ready). `files`: the set's job, else its files (the hub's).
    pub(crate) fn open_in_gerbview(&mut self, files: Vec<String>, cx: &mut Context<Self>) {
        if files.is_empty() { return }
        eprintln!("GPUI_LOG {}", json!({"gerbview": "open", "files": files.len()}));
        // the page on show is the set's folder, no design: the built-in editor waits for the board's own page (the hub finds KiCad's design itself)
        #[cfg(feature = "kicad-blood")]
        let wait = { let v = &self.data["thread"]["viewer"]; v["gerbers"] == true && v["kicadEngine"] != "legacy" && super::kicad_blood_embed::found() };
        #[cfg(not(feature = "kicad-blood"))]
        let wait = false;
        self.rail_press("view-kind", "board", cx); // i18n-ok: rail page kind
        let tid = crate::screens::attach::raw_id(self.data["thread"]["id"].as_str().unwrap_or("")).to_string();
        *GERBERS_PENDING.lock().unwrap() = Some((tid.clone(), files));
        if wait {
            *EDIT_PENDING.lock().unwrap() = Some((tid, std::time::Instant::now(), Some("board".into()))); // i18n-ok: rail page kind
            *EDIT_PENDING_WHY.lock().unwrap() = ShowBy::Deliberate;
            return
        }
        if self.kicad_edit(cx) { self.gerbers_due(cx); }
        else if EDIT_PENDING.lock().unwrap().is_none() { *GERBERS_PENDING.lock().unwrap() = None; } // refused, not late
    }
    /// The Gerber set that waited for the pane, once it is there.
    fn gerbers_due(&mut self, cx: &mut Context<Self>) {
        let Some((asked_in, files)) = GERBERS_PENDING.lock().unwrap().take() else { return };
        if asked_in != crate::screens::attach::raw_id(self.data["thread"]["id"].as_str().unwrap_or("")) { return }
        if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, cx| p.open_gerbers_soon(&files, cx)); }
    }
    /// The rail's Simulation: KiCad's Simulator in the pane. The page under it is a design page (the Schematic, when another kind of page
    /// is on show), Edit goes on, and the pane opens on the Simulator (a pane already there switches to it).
    pub(crate) fn open_simulation(&mut self, cx: &mut Context<Self>) {
        let thread = &self.data["thread"];
        let local = local(self.screens.attacher.target.as_ref().map(|t| t.addr.as_str()), thread);
        if rail_simulation(&thread["viewer"], local).is_none() { return }
        eprintln!("GPUI_LOG {}", json!({"simulation": "open"}));
        let v = &thread["viewer"];
        let design = matches!(v["open"].as_str(), Some("board" | "schematic" | "3d")) && v["gerbers"] != true && !thread["diff"].is_object(); // i18n-ok: rail page kinds
        if !design { self.rail_press("view-kind", "schematic", cx); } // i18n-ok: rail page kind
        *EDIT_TAB.lock().unwrap() = Some(SIM.into());
        self.kicad_edit(cx);
    }
    /// After a picture: an Edit pressed before the viewer had a file, acted on now that it has one (or dropped: another thread, 60 s).
    pub(crate) fn edit_pending_due(&mut self, cx: &mut Context<Self>) {
        let pending = EDIT_PENDING.lock().unwrap().clone();
        let thread = &self.data["thread"];
        let tid = crate::screens::attach::raw_id(thread["id"].as_str().unwrap_or("")).to_string();
        let key = crate::screens::viewer::shown_key(&thread["viewer"]);
        let viewer = &thread["viewer"];
        let destination_ready = pending.as_ref().and_then(|(_, _, page)| page.as_deref()).is_none_or(|page| {
            // a Gerber set is drawn on the board's page too
            viewer["open"].as_str() == Some(page) && viewer["gerbers"] != true && crate::screens::viewer::holds_editor(thread)
        });
        let has = destination_ready && edit_target(&self.data, &key, &crate::keys::project_of(&self.data, &tid)).is_some() && !test_holding();
        match pending_edit_now(pending.as_ref().map(|(t, at, _)| (t.as_str(), at.elapsed())), &tid, has) {
            Some(true) => { *EDIT_PENDING.lock().unwrap() = None; let why = *EDIT_PENDING_WHY.lock().unwrap(); if as_deferred_open(|| self.kicad_open(None, why, cx)) { self.gerbers_due(cx); } }
            Some(false) => { *EDIT_PENDING.lock().unwrap() = None; *EDIT_TAB.lock().unwrap() = None; *GERBERS_PENDING.lock().unwrap() = None; }
            None => {}
        }
    }
    /// Edit (and every deliberate open: Open in KiCad, a context menu's or the boards menu's Edit, Try again).
    pub(crate) fn kicad_edit(&mut self, cx: &mut Context<Self>) -> bool { self.kicad_open(None, ShowBy::Deliberate, cx) }
    /// The thread's design in the embedded KiCad on the design page `open` ("board", "schematic", "3d"), for the rail's reconcile: idempotent
    /// (this design's pane already here: nothing new; on another of its pages, the rail's press of that page is the frame switch, as a rail
    /// click is), `why` says whether the person asked for it (`ShowBy`). `generation`: the KiCad session generation the decision was made on, for
    /// dropping a late answer (not used yet: the hub's `runtime.generation`).
    pub(crate) fn kicad_attach(&mut self, open: &str, why: ShowBy, generation: Option<u64>, cx: &mut Context<Self>) -> bool {
        eprintln!("GPUI_LOG {}", json!({"kicad_attach": open, "why": format!("{why:?}"), "generation": generation}));
        self.kicad_open_at(Some(open), why, generation, cx)
    }
    fn kicad_open(&mut self, page_asked: Option<&str>, why: ShowBy, cx: &mut Context<Self>) -> bool { self.kicad_open_at(page_asked, why, None, cx) }
    fn kicad_open_at(&mut self, page_asked: Option<&str>, why: ShowBy, generation: Option<u64>, cx: &mut Context<Self>) -> bool {
        if why == ShowBy::Deliberate { look_again() }
        // #1347: KiCad opens over a design page only. From a page with no editor of its own (a context menu's, the boards menu's, a
        // script's, a kept Edit), the design page whose document the project has first, as Simulation and GerbView do; neither: said
        // where the person is (Files' status line) and no KiCad. The Simulator's own page is the Schematic its caller pressed.
        let nav = if EDIT_TAB.lock().unwrap().as_deref() == Some(SIM) { None } else {
            let v = &self.data["thread"]["viewer"];
            let now = v["open"].as_str().unwrap_or("").to_string();
            let page = crate::screens::viewer::pressed(&now).unwrap_or(now);
            // an attach names its page: there, as a rail press would go (the page shown now otherwise)
            let (page, asked) = match page_asked { Some(a) if a != page => (page, Some(a)), _ => (page, None) };
            match crate::screens::viewer::edit_go(v, asked.unwrap_or(&page)) {
                crate::screens::viewer::EditGo::Here if asked.is_some() => Some((page, asked.unwrap())),
                crate::screens::viewer::EditGo::Here => None,
                crate::screens::viewer::EditGo::To(to) => Some((page, to)),
                crate::screens::viewer::EditGo::Nothing => {
                    eprintln!("GPUI_LOG {}", json!({"kicad_edit": "refused", "page": page, "why": "no board or schematic"}));
                    self.screens.files.status = crate::i18n::trs("That KiCad project has no board or schematic beside it.");
                    cx.notify();
                    return false
                }
            }
        };
        if let Some((from, to)) = &nav {
            eprintln!("GPUI_LOG {}", json!({"kicad_edit": "to the design page", "from": from, "to": to}));
            self.rail_press("view-kind", to, cx);
            if why == ShowBy::Deliberate && page_asked.is_none() {
                // Wait for the design page before creating or focusing its pane. An intermediate paint may still show the old page.
                let tid = crate::screens::attach::raw_id(self.data["thread"]["id"].as_str().unwrap_or(""));
                *EDIT_PENDING.lock().unwrap() = Some((tid.to_string(), std::time::Instant::now(), Some(to.to_string())));
                *EDIT_PENDING_WHY.lock().unwrap() = why;
                return false;
            }
        }
        let thread = &self.data["thread"];
        let viewer = &thread["viewer"];
        let key = crate::screens::viewer::shown_key(viewer);
        let tid = crate::screens::attach::raw_id(thread["id"].as_str().unwrap_or(""));
        let pid = crate::keys::project_of(&self.data, tid);
        let remote_hint = remote_edit_target(&self.data, &key, &pid).map(|(_, _, rel)| rel).unwrap_or_default();
        let Some((project, root)) = edit_target(&self.data, &key, &pid).filter(|_| !test_holding()) else {
            // the viewer has no file yet (its first picture still on the way: bp-win after an update, 8 s to the key, 15 s to the paint):
            // the press is kept and acted on when the picture says what to edit (edit_pending_due); the button says Opening… meanwhile
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_edit": "pending", "key": key, "project": pid})); }
            *EDIT_PENDING.lock().unwrap() = Some((tid.to_string(), std::time::Instant::now(), None)); *EDIT_PENDING_WHY.lock().unwrap() = why;
            self.ui_epoch += 1; cx.notify();
            return false
        };
        *EDIT_PENDING.lock().unwrap() = None;
        #[cfg(feature = "kicad-blood")]
        let project = {
            let candidate = blood_project(viewer, &project, &root);
            if !is_far_thread(thread) && native_target(&self.data, candidate) {
                candidate.to_owned()
            } else { project }
        };
        // the person closed this project's KiCad, or its editor: an automatic attach leaves it closed; their own Edit opens it again
        if !may_attach(&self.screens.kicad_closed, &project, why) {
            eprintln!("GPUI_LOG {}", json!({"kicad_attach": "refused", "why": "closed by the person", "project": project}));
            return false
        }
        if why == ShowBy::Deliberate {
            self.screens.kicad_closed.remove(&project);
            let page = crate::screens::shell::page_of(thread); self.screens.shell.edit_asked(&page);
        }
        // the rail's Simulation asked for this Edit: the pane opens on the Simulator
        let sim = EDIT_TAB.lock().unwrap().take().is_some_and(|k| k == SIM);
        let native = native_target(&self.data, &project) && !is_far_thread(thread);
        let sim = sim && !native;
        let trouble = if native { None } else { native_trouble(&self.data, &project, &root) };
        let open_now = viewer["open"].as_str().unwrap_or("");
        let open = nav.as_ref().map(|(_, to)| to.to_string()).or_else(|| crate::screens::viewer::pressed(open_now)
            .filter(|k| matches!(k.as_str(), "board" | "schematic" | "3d")) // i18n-ok: rail page kinds
            .or_else(|| (!open_now.is_empty()).then(|| open_now.to_string())))
            .unwrap_or_else(|| "board".to_string()); // i18n-ok: rail page kinds
        // never KiCad on a design page whose document the project does not have (#1347; the hub's `has`): KiCad would ask to create it
        if !sim && crate::screens::viewer::page_document(viewer, &open) == Some(false) {
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_edit": "refused", "page": open, "why": "no document"})); }
            return false
        }
        if let Some(p) = self.screens.kicad.clone() {
            let pr = p.read(cx);
            // Edit on this design's own pane: if KiCad no longer has the editor it wants (its frame closed and the pane missed the close), it
            // is asked for it again: never an Edit that does nothing
            match attach_step(belongs_to(&pr.project, &pr.root, &pr.project_id, &key, &pid), pr.why, why) {
                AttachStep::New => {}
                AttachStep::Promote => { p.update(cx, |p, cx| { p.deliberate(cx); if sim { p.open_simulation(cx) } else { p.edit_again(cx) } }); return true }
                AttachStep::Again => { p.update(cx, |p, cx| if sim { p.open_simulation(cx) } else { p.edit_again(cx) }); return true }
                AttachStep::Keys => { p.update(cx, |p, cx| { p.edit_keys(cx); if sim { p.open_simulation(cx) } else { p.edit_again(cx) } }); return true }
            }
        }
        // no pane for an installed package that cannot open this design, where nobody asked for one: it would cover the drawing with those words
        if let Some(words) = unasked_trouble(self.screens.shell.on, why, trouble.as_deref()) {
            eprintln!("GPUI_LOG {}", json!({"kicad_attach": "refused", "why": "package", "automatic": true, "reason": trouble}));
            crate::screens::shell::gave_up(self, words); cx.notify();
            return false
        }
        let (hub, infos, hub_open, sends, light) = (self.tx.clone(), self.screens.kicad_infos.clone(), open_now.to_string(), self.screens.host_sends.clone(), self.light());
        self.host_retry_watch(cx);
        let closed_key = project.clone();
        let page = cx.new(move |cx| { let mut p = KicadPane::new(cx, project, root, pid, open, hub_open, hub, why, native); p.light = light; p.remote_rel = remote_hint; p.host_sends = sends; p.trouble = trouble; p.generation = generation; if let Some(v) = infos.values().find(|v| p.matches(v)).cloned() { p.info = v; } if sim { p.override_kind = Some(SIM.into()); } p });
        // the warm hand-over's end: the page drawn again without the viewer's picture under the pane
        cx.subscribe(&page, |_, _, _: &PaneShown, cx| cx.notify()).detach();
        // the pane's wanted frame changed (strip click, Ctrl+Tab, KiCad's active frame): repaint the rail without calling back into show_kind
        cx.subscribe(&page, |_, _, _: &PaneTab, cx| on_pane_tab(|| cx.notify())).detach();
        // the editor's frame closed in KiCad (Ctrl+W, File > Close): back to View, Edit there again (a fresh frame on the next Edit)
        // #1345: closed while the pane was off screen (no one could press Ctrl+W in it): the hub's idle close or the cap, whose KiCad closes
        // its frames before it exits (Windows: Carbon's rows, ET_FRAME_CLOSED first; Linux: the stop first, `closed_idle_away`). The viewer
        // back as for that, and not the person's close: no hold on the next automatic attach
        { let k = closed_key.clone(); cx.subscribe(&page, move |this, p, _: &PaneFrameClosed, cx| {
            if p.read(cx).in_page { this.screens.kicad_closed.insert(k.clone()); } else { eprintln!("GPUI_LOG {}", json!({"kicad_idle_closed_away": k, "by": "frames closed"})); }
            this.kicad_view(cx)
        }).detach(); }
        // the person closed KiCad itself (Close, or KiCad's quit): the viewer, and no automatic attach until their own Edit
        { let k = closed_key; cx.subscribe(&page, move |this, _, _: &PaneKicadClosed, cx| { this.screens.kicad_closed.insert(k.clone()); this.kicad_view(cx) }).detach(); }
        // no KiCad of its project in the pane's container (an install after a refused Edit, a restart with no container): attached again
        cx.subscribe(&page, |this, p, e: &PaneAdrift, cx| { this.kicad_adrift(&p, e.0, true, cx); }).detach();
        cx.subscribe(&page, |this, _, e: &PaneComment, cx| { this.kcomment_open_on(Some(e.0), None, cx); }).detach();
        cx.subscribe(&page, |this, _, e: &PaneKey, cx| {
            if e.0 == "ctrl-;" || e.0 == ";" { this.kcomment_open(None, cx); return }
            // the pane's "Open the KiCad app instead" (the editor could not be here): back to the viewer, and the hub starts KiCad on what it shows
            // the pane's Pop out (macOS full screen: KiCad cannot be over the pane there)
            if e.0 == "kicad-popout" { this.kicad_popout(cx); return }
            // the window cannot hold KiCad (decide)
            if e.0 == "kicad-failed" { this.kicad_auto_failed(cx); return }
            if e.0 == "kicad-app" { let open = crate::screens::viewer::kicad_open(&this.data["thread"]["viewer"]); this.kicad_view(cx); let _ = this.tx.try_send(open); return }
            // a management panel's key handed over by KiCad: the panel whose binding it is (the person's, from Settings)
            if let Some(id) = ["bom", "checks", "life", "fab"].into_iter().find(|id| this.local.key(&format!("mgmt-{id}")) == e.0) { crate::screens::mgmt::toggle(this, id, cx); }
            else { this.screens.kicad.as_ref().map(|p| p.update(cx, |p, cx| { p.press.push(e.0.clone()); cx.notify(); })); }
        }).detach();
        cx.subscribe(&page, |this, _, e: &super::kicad_parts::PanePart, cx| if e.1 { this.kicad_part_in(e.0, cx) } else { this.kicad_part_out(e.0, cx) }).detach();
        self.kicad_parts_close(cx);
        self.screens.kicad = Some(page); cx.notify(); true
    }
    /// The latest host push sent again when it is due (HostSends: refused, or its answer lost), from a timer of the app's own, so a
    /// pane dropped at View still has its hide sent again; one timer at a time, none while nothing waits.
    pub(crate) fn host_retry_watch(&mut self, cx: &mut Context<Self>) {
        if self.screens.host_sends.borrow().has_wake() { return } // one watch for the window, for as long as it lives
        let (tx, rx) = async_channel::bounded::<()>(1);
        self.screens.host_sends.borrow_mut().set_wake(tx);
        cx.spawn(async move |this, cx| loop {
            let Ok(step) = this.update(cx, |this, _| this.screens.host_sends.borrow_mut().watch_step(std::time::Instant::now())) else { break };
            match step {
                HostStep::Send(params) => {
                    eprintln!("GPUI_LOG {}", json!({"kicad_host_push": [params["x"], params["y"], params["width"], params["height"]], "visible": params["visible"], "raise": params["raise"], "retry": true, "at_ms": crate::screens::kcomment::epoch_ms() as u64}));
                    let Ok(()) = this.update(cx, |this, _| { let _ = this.tx.try_send(Command::Rpc("editor.kicad.host".into(), Secret(params), "kicad")); }) else { break };
                }
                HostStep::Look(d) => cx.background_executor().timer(d).await,
                // nothing waits: asleep until the next push wakes it (no timer runs meanwhile)
                HostStep::Idle => if rx.recv().await.is_err() { break },
            }
        }).detach();
    }
    /// View: back to Backplane's own viewer (KiCad stays open in the hub, warm for the next Edit).
    /// A pane with no KiCad of its project in its container attached again: the pane let go (as View does) and the same design page
    /// opened through `kicad_attach`, so the hub's rules apply as to every attach (a stale generation changes nothing; the person's close
    /// keeps an automatic one away). `why`: Deliberate for the person's Edit or their Install's reopen, Automatic otherwise.
    /// `guarded`: the safety net's road, once per KiCad of the project (the pane is let go, so the guard is the app's); the Install's
    /// reopen is once per install already (`reopened`) and is not guarded, so a later Try again or reinstall is never blocked.
    pub(crate) fn kicad_adrift(&mut self, pane: &Entity<KicadPane>, why: ShowBy, guarded: bool, cx: &mut Context<Self>) -> bool {
        if self.screens.kicad.as_ref() != Some(pane) { return false }
        let (open, generation, project, pid) = { let p = pane.read(cx); (p.open.clone(), p.generation, p.project.clone(), p.info["pid"].as_u64().unwrap_or(0)) };
        // only for the pane's own project on screen: kicad_attach opens the thread shown now, and the pane outlives a thread switch
        // (an Install's download, an agent's restart while another thread is shown): never another thread's design. Held: the safety net
        // asks again (every 2 s) and acts once the project is shown; the Install's reopen is not asked again (the pane says KiCad could not
        // start, and the person's Edit there, or its Try again, works now)
        let thread = self.data["thread"].clone();
        if self.kicad_for(&thread, cx).as_ref() != Some(pane) {
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", json!({"kicad_attach_again": {"road": "adrift", "held": "its project is not on screen", "project": project}})); }
            return false
        }
        // the Install's reopen marks the KiCad as tried too, without asking (so the safety net does not fire once more for it)
        if !self.screens.kicad_adrift_tried.insert((project.clone(), pid)) && guarded { pane.update(cx, |p, _| p.reattached_for = Some(pid)); return false }
        pane.update(cx, |p, _| p.reattached_for = Some(pid));
        let open = if matches!(open.as_str(), "board" | "schematic" | "3d") { open } else { "board".to_string() }; // i18n-ok: rail page kinds
        eprintln!("GPUI_LOG {}", json!({"kicad_attach_again": {"road": "adrift", "why": format!("{why:?}"), "open": open, "pid": pid}}));
        self.kicad_view(cx);
        // a Deliberate one (the person's Install) is a new open of theirs: no old generation to be answered stale against
        self.kicad_attach(&open, why, if why == ShowBy::Deliberate { None } else { generation }, cx);
        true
    }
    pub(crate) fn kicad_view(&mut self, cx: &mut Context<Self>) { self.kicad_parts_close(cx); if let Some(p) = self.screens.kicad.take() { p.update(cx, |p, _| p.detach()); } cx.notify(); }
    /// The editor for the thread's design when the person is editing it (None: the viewer draws the page).
    pub(crate) fn kicad_for(&self, thread: &Value, cx: &App) -> Option<Entity<KicadPane>> {
        let p = self.screens.kicad.as_ref()?;
        let key = crate::screens::viewer::shown_key(&thread["viewer"]);
        let tid = crate::screens::attach::raw_id(thread["id"].as_str().unwrap_or(""));
        let pid = crate::keys::project_of(&self.data, tid);
        let pr = p.read(cx);
        // the pane keeps its live documents while the 3D view, or the split with it, has the page
        if pr.native && away_from_editor(thread["viewer"]["open"].as_str(), self.screens.rail_pending.as_deref()) { return None }
        if self.screens.kicad_window.is_none() && pr.leaves_3d(thread["viewer"]["open"].as_str()) { return None }
        belongs_to(&pr.project, &pr.root, &pr.project_id, &key, &pid).then(|| p.clone())
    }
    /// The 3D page drawn by Backplane while KiCad's 3D is on its way (`leaves_3d`): KiCad is told of the page all the same.
    pub(crate) fn kicad_told_3d(&self, cx: &mut Context<Self>) {
        let t = &self.data["thread"]; if t["viewer"]["open"] != "3d" || self.screens.kicad_window.is_some() { return }
        let key = crate::screens::viewer::shown_key(&t["viewer"]); let pid = crate::keys::project_of(&self.data, crate::screens::attach::raw_id(t["id"].as_str().unwrap_or("")));
        let Some(p) = self.screens.kicad.clone().filter(|p| { let p = p.read(cx); !p.native && belongs_to(&p.project, &p.root, &p.project_id, &key, &pid) && p.needs_sync_open("3d", None) }) else { return };
        p.update(cx, |p, cx| p.sync_hub_open("3d", None, cx));
    }
}

/// The pages that draw the 3D view, where the editor is put away: 3D, and the split with 3D in it.
pub(crate) fn draws_3d(page: &str) -> bool { matches!(page, "3d" | "split") } // i18n-ok: rail page kinds
/// Whether the page draws the 3D view, or is about to: `pending` is a page the rail was pressed for and the hub has not answered yet. Of those
/// only the editor's own pages bring it back before the answer: for any other the picture on show stays until then.
fn away_from_editor(open: Option<&str>, pending: Option<&str>) -> bool {
    match pending {
        Some(p) if draws_3d(p) => true,
        Some("board" | "schematic" | "gerbers" | "simulation") => false, // i18n-ok: rail page kinds
        _ => open.is_some_and(draws_3d),
    }
}
#[cfg(test)]
mod away_tests {
    use super::away_from_editor;
    #[test]
    fn kicad_blood_is_put_away_for_3d_and_split_from_the_press_and_is_back_from_the_press() {
        // Board, Split, Board (with 3D beside it: the page is the board's), 3D, Board: each press, then the hub's answer
        let mut open = "board";
        for (press, away) in [("split", true), ("board", false), ("3d", true), ("board", false), ("3d", true), ("split", true), ("schematic", false)] {
            assert_eq!(away_from_editor(Some(open), Some(press)), away, "{open}, {press} pressed");
            open = press;
            assert_eq!(away_from_editor(Some(open), None), away, "{open} on show");
            assert_eq!(away_from_editor(Some(open), Some("")), away, "{open} pressed again");
        }
        // a page without an editor: what is on show stays until the hub answers
        assert!(away_from_editor(Some("3d"), Some("files")) && away_from_editor(Some("split"), Some("files")));
        assert!(!away_from_editor(Some("board"), Some("files")) && !away_from_editor(None, None));
    }
}

/// The parts of the editor's own row that say something the person may have to answer, or should know: drawn in the row (`strip`), and by the Studio
/// interface in its own bars (`urgent`, `passing`).
fn remote_chip(light: bool, pane: &Entity<KicadPane>, cx: &App) -> Option<AnyElement> {
    let c = |n: &str| crate::theme::color(light, n);
    if let Some(rs) = remote_strip_state(&pane.read(cx).remote_info) {
        if !rs.conflicts.is_empty() {
            let names: Vec<String> = rs.conflicts.iter().map(|f| std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.clone())).collect();
            let (pr, ps) = (pane.clone(), pane.clone());
            return Some(div().id("kicad-remote-conflict").ml_2().flex().items_center().gap_1().text_size(crate::scale::tpx(11.)).text_color(c("bad"))
                .child(format!("{} {}", crate::i18n::trs("Remote conflict:"), names.join(", ")))
                .child(div().id("kicad-remote-reload").px_2().cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Reload remote"))
                    .on_click(move |_, _, cx| pr.update(cx, |p, cx| p.remote_reload(cx))))
                .child(div().id("kicad-remote-save-copy").px_2().cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Save as copy"))
                    .on_click(move |_, _, cx| ps.update(cx, |p, cx| p.remote_save_copy(cx)))).into_any_element());
        } else if rs.state == "error" && !rs.last_error.is_empty() {
            return Some(div().id("kicad-remote-error").ml_2().px_1().text_size(crate::scale::tpx(11.)).text_color(c("warn"))
                .tooltip(crate::keys::tip(&rs.last_error, "", light))
                .child(crate::i18n::trs("Remote sync error")).into_any_element());
        } else if !rs.locked && !rs.lock_holder.is_empty() {
            let ps = pane.clone();
            return Some(div().id("kicad-remote-readonly").ml_2().flex().items_center().gap_1().text_size(crate::scale::tpx(11.)).text_color(c("warn"))
                .child(format!("{} · {} {}", crate::i18n::trs("Read-only"), crate::i18n::trs("Locked by"), rs.lock_holder))
                .child(div().id("kicad-remote-readonly-save-copy").px_2().cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Save as copy"))
                    .on_click(move |_, _, cx| ps.update(cx, |p, cx| p.remote_save_copy(cx)))).into_any_element());
        } else if rs.short.is_none() { // (not every file here: `short_chip`, or the bar below the strip, says so)
            return Some(div().id("kicad-remote-synced").ml_2().px_1().text_size(crate::scale::tpx(11.)).text_color(c("dim"))
                .child(format!("{} · {}", crate::i18n::trs("Synced"), rs.link)).into_any_element());
        }
    }
    None
}
/// Not every file of the project is on this machine: for a strip with no bar of its own under it.
fn short_chip(light: bool, pane: &Entity<KicadPane>, cx: &App) -> Option<AnyElement> {
    let r = &pane.read(cx).remote_info; let text = files_here(r)?;
    Some(div().id("kicad-remote-short").ml_2().px_1().text_size(crate::scale::tpx(11.)).text_color(crate::theme::color(light, "warn"))
        .tooltip(crate::keys::tip(&crate::i18n::t(if r["empty"] == true { "mirror.empty.tip" } else { "mirror.short.tip" }), "", light)).child(text).into_any_element())
}
fn asking_chip(light: bool, pane: &Entity<KicadPane>, cx: &App) -> Option<AnyElement> {
    let c = |n: &str| crate::theme::color(light, n);
    // KiCad asking something (its dialog up, on top) while the person types in Backplane: one line, so it is seen without taking their
    // keyboard; a click on the dialog answers it (no press here: GNOME gives another program's window the keyboard only on the person's
    // own click, never on ours)
    if let Some(text) = { let p = pane.read(cx); asking(&p.dialogs_open, p.keys) } {
        return Some(crate::ui::with_rect(div().id("kicad-asking"), || "kicad:asking".to_string()).ml_2().px_1().flex_shrink().min_w(px(80.)).max_w(px(300.)).overflow_hidden().whitespace_nowrap().text_ellipsis()
            .text_size(crate::scale::tpx(11.)).text_color(c("warn")).child(text.clone()).tooltip(crate::keys::tip(&text, "", light)).into_any_element());
    }
    None
}
fn kicad_notice(light: bool, pane: &Entity<KicadPane>, cx: &App) -> Option<AnyElement> {
    let c = |n: &str| crate::theme::color(light, n);
    // KiCad's notice (embed-notice): one line, readable after the editor is up, dismissed with its ×; never a modal
    if let Some((id, text)) = pane.read(cx).notice(cx) {
        let p = pane.clone();
        return Some(crate::ui::with_rect(div().id("kicad-notice"), || "kicad:notice".to_string()).ml_2().flex().items_center().gap_1().flex_grow().flex_basis(px(80.)).min_w(px(80.)).text_size(crate::scale::tpx(11.)).text_color(c("dim"))
            .child(div().flex_1().min_w_0().max_w(px(360.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(text.clone()))
            .tooltip(crate::keys::tip(&text, "", light))
            .child(crate::ui::with_rect(div().id("kicad-notice-x"), || "kicad:notice-dismiss".to_string()).px_1().cursor_pointer().child("×").tooltip(crate::keys::tip(&crate::i18n::trs("Dismiss"), "", light))
                .on_click(move |_, _, cx| p.update(cx, |p, cx| { p.dismiss_notice(id, cx); cx.notify(); }))).into_any_element());
    }
    None
}
/// The co-edit bar when it has something to say: files changed on disk under unsaved edits, an agent that waits for a save, an agent at work, a notice.
fn coedit_bar(light: bool, pane: &Entity<KicadPane>, cx: &App) -> Option<AnyElement> {
    let c = |n: &str| crate::theme::color(light, n);
    let coedit_chip = { let p = pane.read(cx); coedit_strip_state(&p.coedit, p.coedit_dismissed_seq) };
    let status_bar: AnyElement = if !pane.read(cx).conflicts.is_empty() {
        let names: Vec<String> = pane.read(cx).conflicts.iter().map(|f| std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
        let (pk, pr) = (pane.clone(), pane.clone());
        crate::ui::with_rect(div().id("kicad-reload"), || "kicad:reload".to_string())
            .w_full().h(crate::scale::tpx(26.)).px_2().flex().items_center().justify_between().gap_2()
            .bg(c("panel")).border_b_1().border_color(c("bad"))
            .text_size(crate::scale::tpx(11.)).text_color(c("bad"))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
                .child(crate::i18n::tf("gpui.c.kicad.changed", &[("files", names.join(", ").into())])))
            .child(div().flex().items_center().gap_1().flex_shrink_0()
                .child(crate::ui::with_rect(div().id("kicad-keep"), || "kicad:keep".to_string()).px_2().py(px(2.)).cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).child(crate::i18n::trs("Keep yours"))
                    .on_click(move |_, _, cx| pk.update(cx, |p, cx| p.resolve("keep", cx))))
                .child(crate::ui::with_rect(div().id("kicad-reload-btn"), || "kicad:reload-btn".to_string()).px_2().py(px(2.)).cursor_pointer().map(|d| crate::screens::kit::danger(light, d)).child(crate::i18n::trs("Reload (lose your edits)"))
                    .on_click(move |_, _, cx| pr.update(cx, |p, cx| p.resolve("reload", cx)))))
            .into_any_element()
    } else {
        match coedit_chip {
            Some(CoeditChip::WaitingUnsaved { doc_name }) => {
                let (ps, pk) = (pane.clone(), pane.clone());
                let failed = pane.read(cx).save_failed.clone();
                let label = if !failed.is_empty() {
                    format!("Not saved: {failed}")
                } else if doc_name.is_empty() {
                    "Unsaved edits · Agent waiting to save".to_string()
                } else {
                    format!("Unsaved edits in {doc_name} · Agent waiting")
                };
                crate::ui::with_rect(div().id("kicad-coedit-waiting"), || "kicad:coedit-waiting".to_string())
                    .w_full().h(crate::scale::tpx(26.)).px_2().flex().items_center().justify_between().gap_2()
                    .bg(c("panel")).border_b_1().border_color(c("warn"))
                    .text_size(crate::scale::tpx(11.)).text_color(c("warn"))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                    .child(div().flex().items_center().gap_1().flex_shrink_0()
                        .child(crate::ui::with_rect(div().id("kicad-coedit-save"), || "kicad:coedit-save".to_string()).px_2().py(px(2.)).cursor_pointer().map(|d| crate::screens::kit::call(light, d)).child("Save & continue")
                            .on_click(move |_, _, cx| ps.update(cx, |p, cx| p.save_continue(cx))))
                        .child(crate::ui::with_rect(div().id("kicad-coedit-keep"), || "kicad:coedit-keep".to_string()).px_2().py(px(2.)).cursor_pointer().map(|d| crate::screens::kit::plain(light, d)).text_color(c("dim")).child("Keep editing")
                            .on_click(move |_, _, cx| pk.update(cx, |p, cx| p.coedit_keep(cx)))))
                    .into_any_element()
            }
            Some(CoeditChip::Active { paused, label }) => {
                let tone = if paused { "warn" } else { "accent" };
                crate::ui::with_rect(div().id("kicad-coedit-active"), || "kicad:coedit-active".to_string())
                    .w_full().h(crate::scale::tpx(26.)).px_2().flex().items_center().justify_between().gap_2()
                    .bg(c("panel")).border_b_1().border_color(c(tone))
                    .text_size(crate::scale::tpx(11.)).text_color(c(tone))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label.clone()))
                    .tooltip(crate::keys::tip(&label, "", light))
                    .into_any_element()
            }
            Some(CoeditChip::Notice { seq, kind, text }) => {
                let p = pane.clone();
                let tone = if matches!(kind.as_str(), "dropped" | "settings_conflict") { "warn" } else { "dim" };
                crate::ui::with_rect(div().id("kicad-coedit-notice"), || "kicad:coedit-notice".to_string())
                    .w_full().h(crate::scale::tpx(26.)).px_2().flex().items_center().justify_between().gap_2()
                    .bg(c("panel")).border_b_1().border_color(c("line"))
                    .text_size(crate::scale::tpx(11.)).text_color(c(tone))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(text.clone()))
                    .tooltip(crate::keys::tip(&text, "", light))
                    .child(crate::ui::with_rect(div().id("kicad-coedit-dismiss"), || "kicad:coedit-dismiss".to_string()).px_1().cursor_pointer().child("×").tooltip(crate::keys::tip(&crate::i18n::trs("Dismiss"), "", light))
                        .on_click(move |_, _, cx| p.update(cx, |p, cx| p.dismiss_coedit_notice(seq, cx))))
                    .into_any_element()
            }
            None => return None,
        }
    };
    Some(status_bar)
}
/// What only the person can decide, for the Studio interface: it takes the place of the canvas's own bar until it is answered.
pub fn urgent(light: bool, pane: &Entity<KicadPane>, cx: &App) -> Option<AnyElement> {
    let p = pane.read(cx);
    if !p.conflicts.is_empty() || matches!(coedit_strip_state(&p.coedit, p.coedit_dismissed_seq), Some(CoeditChip::WaitingUnsaved { .. })) { return coedit_bar(light, pane, cx) }
    remote_strip_state(&p.remote_info).filter(|r| !r.conflicts.is_empty() || (r.state != "error" && !r.locked && !r.lock_holder.is_empty())).and_then(|_| remote_chip(light, pane, cx))
}
/// What is only to be known: an agent at work, KiCad's notices, the remote's state.
pub fn passing(light: bool, pane: &Entity<KicadPane>, cx: &App) -> Vec<AnyElement> {
    let decide = urgent(light, pane, cx).is_some();
    [asking_chip(light, pane, cx), (!decide).then(|| coedit_bar(light, pane, cx)).flatten(), kicad_notice(light, pane, cx), (!decide).then(|| remote_chip(light, pane, cx)).flatten(), (!decide).then(|| short_chip(light, pane, cx)).flatten()].into_iter().flatten().collect()
}

/// The editor's own row: a tab per editor (one click; Ctrl+Tab and Ctrl+Shift+Tab go round them), Full size, and Pop out / Pop back in.
/// `on` (the window it is drawn in): the main window's pane, or the editor's own window.
pub fn strip<V: 'static>(cx: &mut Context<V>, light: bool, pane: &Entity<KicadPane>, checks: &crate::screens::mgmt_checks::State, popped: bool, full: bool, screen: bool,
    act: impl Fn(&mut V, &str, &mut Window, &mut Context<V>) + Clone + 'static) -> AnyElement {
    let c = |n: &str| crate::theme::color(light, n);
    let at = pane.read(cx).tab();
    // the kinds KiCad says it has (the fork names them; an X title may come later than the frame), and those the X tree shows
    #[cfg_attr(not(feature = "kicad-blood"), allow(unused_mut))]
    let mut have: Vec<String> = { let p = pane.read(cx); p.frames.iter().map(|f| f.kind.to_string())
        .chain(p.info["frames"].as_array().into_iter().flatten().filter_map(|f| f["kind"].as_str().map(String::from))).collect() };
    #[cfg(feature = "kicad-blood")]
    if pane.read(cx).blood.as_ref().is_some_and(|editor| editor.read(cx).has_gerbers()) { have.push(super::kicad_blood_embed::GERBERS.into()); }
    // a narrow pane (under 520 px: the narrowest is 380) packs the tabs and the buttons tighter, so all of them fit beside each other: at 380 px
    // Pop out was cut at the pane's edge
    let narrow = pane.read(cx).at_px.is_some_and(|b| f32::from(b.size.width) < 520.);
    let mut row = div().id("kicad-strip").flex().items_center().gap_1().px_2().h(crate::scale::tpx(30.)).flex_shrink_0().bg(c("panel")).text_color(c("text")).border_b_1().border_color(c("rule"));
    if screen && !popped && pane.read(cx).conflicts.is_empty() && pane.read(cx).notice(cx).is_none() {
        return row.justify_end().child(crate::ui::with_rect(div().id("kicad-screen"), || "kicad:screen".into())
            .px_3().h_full().flex().items_center().cursor_pointer().hover(|s| s.bg(c("raise")))
            .child(crate::i18n::trs("Exit full screen"))
            .on_click(cx.listener(move |this, _, w, cx| act(this, "screen", w, cx)))).into_any_element();
    }
    let mut shown = strip_tabs(&at, &have);
    // a window with one editor has its tab only
    if let Some(only) = pane.read(cx).only { shown.retain(|k| *k == only); }
    // a library editor KiCad is opening (Ctrl+E, its libraries loading): after a short dwell, its tab is a placeholder that is never
    // selected, and the text beside the tabs says what KiCad is doing
    // drawn only when said (KiCad ready) and not once its own tab is the one on show
    let opening = if pane.read(cx).info["state"] == "ready" && opening_said(&pane.read(cx).info) { opening_of(&pane.read(cx).info).filter(|(k, _, _)| *k != at) } else { None };
    let now_ms = crate::screens::kcomment::epoch_ms() as u64;
    // the seconds count on: one redraw timer at a time, however often the strip is drawn meanwhile
    let timer = pane.read(cx).opening_timer.clone();
    if opening.is_some() && !timer.swap(true, std::sync::atomic::Ordering::SeqCst) {
        cx.spawn(async move |v, cx| { cx.background_executor().timer(std::time::Duration::from_millis(500)).await; prof_cause!("kicad.pane_timer"); timer.store(false, std::sync::atomic::Ordering::SeqCst); let _ = v.update(cx, |_, cx| cx.notify()); }).detach();
    }
    for (kind, label) in TABS {
        if !shown.contains(kind) { continue }
        match opening_tab(kind, &at, opening.as_ref(), now_ms) {
            OpeningTab::Normal => {}
            OpeningTab::Hidden => continue,
            // a narrow pane (under 520 px) has no room for a tab more: the placeholder would push Pop out past the pane's edge (380 px:
            // 36 px out); the text beside the tabs says it, or nothing does
            OpeningTab::Placeholder if narrow => continue,
            OpeningTab::Placeholder => {
                row = row.child(crate::ui::with_rect(div().id(SharedString::from(format!("kicad-tab-{kind}"))), { let k = kind.to_string(); move || format!("kicad-opening:{k}") }).when(narrow, |d| d.px_1()).when(!narrow, |d| d.px_2()).py(px(3.)).text_size(crate::scale::tpx(12.))
                    .text_color(c("dim")).opacity(0.6).flex().items_center().gap_1()
                    .child(crate::i18n::trs(label)).child(div().w(px(5.)).h(px(5.)).rounded_full().bg(c("accent"))));
                continue
            }
        }
        let out = pane.read(cx).is_apart(kind);
        let on = at == *kind && !out; let k = kind.to_string(); let p = pane.clone();
        row = row.child(crate::ui::with_rect(div().id(SharedString::from(format!("kicad-tab-{kind}"))), { let k = kind.to_string(); move || format!("kicad-tab:{k}") }).when(narrow, |d| d.px_1()).when(!narrow, |d| d.px_2()).py(px(3.)).text_size(crate::scale::tpx(12.)).cursor_pointer()
            .text_color(c(if on { "text" } else { "dim" })).when(on, |d| d.border_b_2().border_color(c("accent"))).hover(|s| s.bg(c("raise")))
            .tooltip(crate::keys::tip(&crate::i18n::trs(label), "Ctrl+Tab", light))
            .child(crate::i18n::trs(label))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| { let k = k.clone(); p.update(cx, |p, cx| match super::kicad_parts::part_kind(&k).filter(|_| out) { // its window comes to the front
                Some(k) => cx.emit(super::kicad_parts::PanePart(k, false)), None => p.show_kind_by(&k, "click on the pane's tab strip", cx) }); }));
        // its own window: on the tab on show, or on each where there is room
        if let Some(part) = super::kicad_parts::part_kind(kind).filter(|_| (out || pane.read(cx).can_part(kind)) && (!narrow || on)) {
            let p = pane.clone();
            row = row.child(super::kicad_parts::tab_control(part, out, light).on_click(move |_, _, cx| p.update(cx, |_, cx| cx.emit(super::kicad_parts::PanePart(part, false)))));
        }
    }
    // what stands between the tabs and the buttons never pushes the buttons (a job's bar coming up pushed Pop out past the pane's edge, and the
    // buttons jumped 66 px while it did). It is one line high and wraps what does not fit onto a second line that is clipped, so each thing is
    // shown whole or not at all (never a half-cut chip), in this order: a file conflict (the person's two answers), KiCad's long job, the checks
    // chip, the stock-KiCad note, and KiCad's notice, which takes what is left (80 px at least) and ends in an ellipsis
    let mut mid = div().id("kicad-strip-mid").flex().flex_wrap().items_center().content_start().gap_1().flex_1().min_w_0().h(crate::scale::tpx(30.)).pt(px(4.)).overflow_hidden();
    // a first item of no width: a wrapping row never moves its first item to the next line, so without it the chip, when alone, was clipped
    // instead of wrapped away whole
    mid = mid.child(div().w(px(0.)).h(px(18.)));
    // All co-edit state (idle, active agent, waiting_unsaved, notices, disk reload conflicts) renders in the permanent fixed-height 26px bar below the tab strip so the native KiCad viewport NEVER shifts by even 1px across state transitions.
    if let Some(e) = remote_chip(light, pane, cx) { mid = mid.child(e); }
    // KiCad's long job (loading, zone fill, DRC, plot): a slim bar here instead of KiCad's own progress window (bp.12)
    let jobs = pane.read(cx).jobs_now();
    // a library editor on its way says so in place of the bar (one line, cut short with an ellipsis: the strip keeps its height)
    let opening_text = opening.as_ref().filter(|(_, since, failed)| *failed || now_ms.saturating_sub(*since) >= OPENING_DWELL_MS).map(|(k, since, failed)| {
        let editor = crate::i18n::trs(if k == "SYMBOL_EDITOR" { "Symbol Editor" } else { "Footprint Editor" }); // i18n-ok: wire frame kind
        if *failed { (crate::i18n::tf("gpui.c.kicad.openfailed", &[("editor", editor.into())]), "warn") }
        else {
            let secs = (now_ms.saturating_sub(*since) / 1000).to_string();
            match jobs.first().and_then(|j| j["title"].as_str()).filter(|t| !t.is_empty()) {
                Some(job) => (crate::i18n::tf("gpui.c.kicad.opening", &[("editor", editor.into()), ("job", crate::i18n::trs(job).into()), ("secs", secs.into())]), "dim"),
                None => (crate::i18n::tf("gpui.c.kicad.openingbare", &[("editor", editor.into()), ("secs", secs.into())]), "dim"),
            }
        }
    });
    if let Some((text, tone)) = opening_text {
        // at a narrow pane the tabs keep their place and this gives way: from 80 px it is cut short with an ellipsis (its basis, so the
        // wrapping row keeps it on the first line and shrinks it), below that it wraps onto the clipped second line, shown not at all
        mid = mid.child(crate::ui::with_rect(div().id("kicad-opening"), || "kicad:opening".to_string()).ml_2().flex_basis(px(80.)).flex_grow().min_w(px(80.)).max_w(px(320.)).overflow_hidden().whitespace_nowrap().text_ellipsis()
            .text_size(crate::scale::tpx(11.)).text_color(c(tone)).child(text));
    } else if let Some(j) = jobs.first() {
        let (id, f) = (j["id"].as_u64().unwrap_or(0), j["fraction"].as_f64().unwrap_or(-1.0));
        let title = j["title"].as_str().unwrap_or("").to_string(); let detail = j["detail"].as_str().unwrap_or("").to_string();
        let text = if detail.is_empty() { crate::i18n::trs(&title) } else { format!("{} · {detail}", crate::i18n::trs(&title)) };
        let w = 120.0f32; let p = pane.clone();
        mid = mid.child(crate::ui::with_rect(div().id("kicad-progress"), || "kicad:progress".to_string()).ml_2().flex().items_center().gap_1().text_size(crate::scale::tpx(11.)).text_color(c("dim"))
            .child(div().max_w(px(220.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(text))
            .child(div().w(px(w)).h(px(4.)).bg(c("line")).child(div().h_full().bg(c("accent")).w(px(if f >= 0.0 { w * f.min(1.0) as f32 } else { w * 0.3 }))))
            .when(jobs.len() > 1, |d| d.child(format!("+{}", jobs.len() - 1)))
            .when(j["cancellable"] == true, |d| d.child(crate::ui::with_rect(div().id("kicad-progress-cancel"), || "kicad:progress-cancel".to_string()).px_1().cursor_pointer().child("×").tooltip(crate::keys::tip(&crate::i18n::trs("Cancel"), "", light))
                .on_click(move |_, _, cx| p.update(cx, |p, _| p.cancel_job(id))))));
    }
    // the design's checks ("DRC 12 · ERC 3", coloured only when not clean): a press opens the Checks panel
    // a KiCad marker clicked with the Checks panel shut: the chip says that finding for a few seconds, and its press opens the panel on it
    if let Some((text, tone)) = crate::screens::mgmt_checks::chip_for(checks, &pane.read(cx).project) {
        let a = act.clone();
        let flash = crate::screens::mgmt_checks::chip_flash(checks);
        let chip = match &flash {
            Some((t, ..)) => crate::screens::mgmt_checks::chip_el(if t.is_empty() { &text } else { t }, "accent", light).border_color(c("accent")).bg(c("raise"))
                .max_w(px(260.)).overflow_hidden().whitespace_nowrap().text_ellipsis(),
            None => crate::screens::mgmt_checks::chip_el(&text, tone, light),
        };
        mid = mid.child(chip.on_click(cx.listener(move |v, _, w, cx| a(v, "checks", w, cx))));
        if let Some((_, left, true)) = flash {
            cx.spawn(async move |v, cx| { cx.background_executor().timer(left).await; prof_cause!("kicad.pane_timer"); let _ = v.update(cx, |_, cx| cx.notify()); }).detach();
        }
    }
    // stock KiCad in the pane (the system's own, taken in window by window): said, with the way to Backplane KiCad (Settings, CAD asks first)
    if !popped && stock_hint(&pane.read(cx).info, cfg!(windows)) {
        let a = act.clone(); let tip = crate::i18n::trs("This is stock KiCad: it can open in windows of its own, and agents cannot edit in it. Backplane KiCad opens in here.");
        mid = mid.child(crate::ui::with_rect(div().id("kicad-stock"), || "kicad:stock".to_string()).ml_2().px_2().py(px(3.)).flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c("warn")).cursor_pointer().hover(|s| s.bg(c("raise")))
            .tooltip(crate::keys::tip(&tip, "", light)).child(crate::i18n::trs("Install Backplane KiCad"))
            .on_click(cx.listener(move |v, _, w, cx| a(v, "cad", w, cx))));
    }
    if let Some(e) = asking_chip(light, pane, cx) { mid = mid.child(e); }
    if let Some(e) = kicad_notice(light, pane, cx) { mid = mid.child(e); }
    row = row.child(mid);
    let mk = |id: &'static str, label: String, tip: String, a: &'static str, cx: &mut Context<V>| {
        let act = act.clone();
        let (btn_bg, btn_fg) = strip_button_colors(light);
        // its rect under `kicad:<action>` (kicad:full, kicad:screen, kicad:popout, kicad:popin): a driver clicks the button itself, never a place
        // measured once (real_use's fixed offset for Full size landed on Full screen once it was added beside it)
        crate::ui::with_rect(div().id(id), move || format!("kicad:{a}")).when(narrow, |d| d.px_1()).when(!narrow, |d| d.px_2()).py(px(3.)).text_size(crate::scale::tpx(11.5)).bg(btn_bg).text_color(btn_fg).cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text")))
            .tooltip(crate::keys::tip(&tip, "", light)).child(label)
            .on_click(cx.listener(move |this, _, window, cx| act(this, a, window, cx)))
    };
    if !popped && !screen { row = row.child(mk("kicad-full", crate::i18n::trs(if full { "Exit full size" } else { "Full size" }), crate::i18n::trs("The editor takes the sidebar's and the thread's room"), "full", cx)); }
    // full screen: the editor is the whole window, with only this strip above it
    if !popped { row = row.child(mk("kicad-screen", crate::i18n::trs(if screen { "Exit full screen" } else { "Full screen" }), crate::i18n::trs("The editor takes the whole window; only this row stays"), "screen", cx)); }
    let one = pane.read(cx).only.is_some();
    if !screen { row = row.child(mk("kicad-pop", crate::i18n::trs(if one { "Dock back" } else if popped { "Pop back in" } else { "Pop out" }), crate::i18n::trs(if popped { "Back into Backplane's pane, as it is" } else { "The editor in a window of its own, as it is" }), if popped { "popin" } else { "popout" }, cx)); }
    // Permanent fixed-height 26px co-edit status bar: 0px viewport shift across idle / active / waiting_unsaved / notice / disk conflict transitions.
    let status_bar: AnyElement = coedit_bar(light, pane, cx).unwrap_or_else(|| {
                let (short, empty) = { let r = &pane.read(cx).remote_info; (files_here(r), r["empty"] == true) };
                crate::ui::with_rect(div().id("kicad-coedit-idle"), || "kicad:coedit-idle".to_string())
                    .w_full().h(crate::scale::tpx(26.)).px_2().flex().items_center().justify_between()
                    .bg(c("bg")).border_b_1().border_color(c("line"))
                    .text_size(crate::scale::tpx(11.)).text_color(c(if short.is_some() { "warn" } else { "dim" }))
                    .when(short.is_some(), |d| d.tooltip(crate::keys::tip(&crate::i18n::t(if empty { "mirror.empty.tip" } else { "mirror.short.tip" }), "", light)))
                    .child(short.unwrap_or_else(|| "Live co-edit ready".into()))
                    .into_any_element()
    });
    div().flex().flex_col().w_full().child(row).child(status_bar).into_any_element()
}

/// Detached KiCad window root (background, text) colours for the active theme.
fn kicad_window_colors(light: bool) -> (Rgba, Rgba) {
    (crate::theme::color(light, "bg"), crate::theme::color(light, "text"))
}
/// Strip action button (background, text) colours (Full size, Full screen, Pop out, Pop back in).
fn strip_button_colors(light: bool) -> (Rgba, Rgba) {
    (crate::theme::color(light, "panel"), crate::theme::color(light, "dim"))
}

/// The editor in a window of its own (Pop out): the strip and the same pane (the same KiCad, nothing restarted). Closing it pops it back in.
pub struct KicadWindow { comment_open: bool, checks: crate::screens::mgmt_checks::State, pub pane: Entity<KicadPane>, pub app: WeakEntity<crate::Backplane>, pub light: bool }
impl Render for KicadWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::streamer::is_on() {
            return div().size_full().flex().items_center().justify_center()
                .bg(crate::theme::color(self.light, "bg")).text_color(crate::theme::color(self.light, "text"))
                .child(crate::i18n::t("gpui.streamer.cover"));
        }
        // Use the pane's theme even on the first draw, when Backplane is opening this window.
        let light = self.pane.read(cx).light; self.light = light;
        let comment = if self.comment_open {
            self.app.update(cx, |app, cx| crate::screens::kcomment::view(app, cx, light, window)).ok().flatten()
        } else { None };
        let strip = strip(cx, light, &self.pane, &self.checks, true, false, false, |this: &mut KicadWindow, a, window, cx| {
            if a == "popin" { if let Some(app) = this.app.upgrade() { app.update(cx, |app, cx| app.kicad_popin(cx)); } window.remove_window(); }
        });
        let (win_bg, win_fg) = kicad_window_colors(light);
        let font = crate::keys::tip_font();
        div().size_full().flex().flex_col().bg(win_bg).text_color(win_fg).text_size(crate::scale::tpx(13.)).line_height(crate::scale::tpx(20.)).when(!font.is_empty(), |d| d.font_family(font)).relative().child(strip).child(div().flex_1().min_h_0().child(self.pane.clone())).children(comment)
    }
}

pub(crate) fn window_title(project: &str) -> String {
    if crate::streamer::is_on() { return /* i18n-ok: product name */ "KiCad — Backplane".into() }
    let name = std::path::Path::new(project).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let title = crate::streamer::project_file_shown(&name);
    crate::streamer::shown(&format!("{title} — KiCad · Backplane"))
}

impl crate::Backplane {
    /// Pop out: the editor into a window of its own; the pane says where it went.
    pub(crate) fn kicad_popout(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self.screens.kicad.clone() else { return };
        if self.screens.kicad_window.is_some() { return }
        let (app, light) = (cx.entity().downgrade(), self.light());
        let checks = self.screens.mgmt.checks.clone();
        let title = window_title(&pane.read(cx).project);
        let opts = crate::window_options(crate::centered_window(size(px(1400.), px(900.)), true, cx), title);
        match cx.open_window(opts, move |window, cx| {
            let app2 = app.clone();
            window.on_window_should_close(cx, move |window, cx| { let popped = top_of(window).unwrap_or(0); if let Some(a) = app2.upgrade() { a.update(cx, |a, cx| a.kicad_popin_closing(popped, cx)); } true });
            cx.new(|cx: &mut Context<KicadWindow>| {
                cx.observe(&pane, |_, _, cx| cx.notify()).detach();
                // open_window draws synchronously while the app is borrowed.
                // Observe subsequent comment opens, capture replies and closes.
                if let Some(main) = app.upgrade() {
                    cx.observe(&main, |this, main, cx| {
                        let open = main.read(cx).screens.kcomment.is_some();
                        if open || this.comment_open { this.comment_open = open; cx.notify(); }
                    }).detach();
                }
                KicadWindow { pane, app, light, checks, comment_open: false }
            })
        }) {
            // the popped-out window is the person's now: the editor in it gets the keys as on Edit (the window itself is shown
            // active by open_window)
            Ok(h) => {
                if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, _| { p.popped_out = true; p.sync_lifecycle(true); }); }
                self.screens.kicad_window = Some(h.into()); self.screens.kicad_full = false; self.screens.kicad_screen = false;
            }
            Err(e) => { self.note = format!("{} {e}", crate::i18n::trs("The editor's window could not open:")); }
        }
        cx.notify();
    }
    /// Pop back in: the pane draws the editor again (its window, if still open, is closed by its own button or its title bar).
    pub(crate) fn kicad_popin(&mut self, cx: &mut Context<Self>) {
        // KiCad back into the main window first (the editor's window is about to go, and its children with it); the
        // move asks for the keys to be handed to the editor once it is placed there (rehome)
        if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, _| { p.popped_out = false; let h = p.home(); if h != 0 { p.rehome(h); } p.sync_lifecycle(true); }); }
        self.screens.kicad_window = None; cx.notify();
    }
    /// The popped window closed by its own X: KiCad is moved back now, before the window and its children go, but the
    /// keys only once Windows has activated Backplane's window after the close, which would otherwise take them back
    /// (bp9 Nov 15: handed in inside should_close, F2 then did nothing)
    pub(crate) fn kicad_popin_closing(&mut self, popped: u64, cx: &mut Context<Self>) {
        let Some(p) = self.screens.kicad.clone() else { self.screens.kicad_window = None; cx.notify(); return };
        // KiCad back now (its frames are children of the window about to go); the keys once that window is gone and
        // Backplane's is the foreground (the pane's tick), not before: the activation would take them back
        p.update(cx, |p, _| { p.popped_out = false; let h = p.home(); if h != 0 { p.rehome(h); } p.want_keys = false; p.await_close = Some((popped, std::time::Instant::now())); p.sync_lifecycle(true); });
        self.screens.kicad_window = None; cx.notify();
    }
    /// The strip's buttons in the main window.
    pub(crate) fn kicad_strip_act(&mut self, a: &str, cx: &mut Context<Self>) {
        match a { "full" => { self.screens.kicad_full = !self.screens.kicad_full; if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, _| { p.ask_keys(false); p.placed = None; }); } cx.notify(); } "popout" => self.kicad_popout(cx), "checks" => { self.screens.kicad_screen = false; crate::screens::mgmt_checks::open_panel(self, cx) }
            // the strip's Install Backplane KiCad (a stock KiCad in the pane): Settings, CAD, where the install says what it downloads and asks
            "screen" => { self.screens.kicad_screen = !self.screens.kicad_screen; if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, _| { p.ask_keys(false); p.placed = None; }); } cx.notify(); }
            "cad" => { self.screens.kicad_screen = false; crate::screens::settings::go_page(self, "cad"); cx.notify(); }
            _ => {} }
    }
}

impl crate::Backplane {
    /// A comment from KiCad's own dialog: posted once (by its seq) into the open thread, when the window shows this project's editor.
    pub(crate) fn kicad_comment(&mut self, text: &str, cx: &mut Context<Self>) {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return };
        let Some(p) = self.screens.kicad.clone() else { return };
        if !p.read(cx).matches(&v) { return }
        let key = format!("{}#{}", v["project"].as_str().unwrap_or(""), v["seq"]);
        if !self.screens.kicad_comments_seen.insert(key) { return }
        let th = self.data["thread"]["id"].as_str().unwrap_or("").rsplit('|').next().unwrap_or("").to_string();
        if th.is_empty() { self.note = crate::i18n::trs("A comment from KiCad needs an open thread."); cx.notify(); return }
        // the hub words it (kicad/comment.rs `text`), as it does for the comment window and a phone's viewer
        let mut p = v.clone(); p["thread"] = json!(th);
        let _ = self.tx.try_send(Command::Rpc("kicad.comment.post".into(), Secret(p), "kicad"));
        cx.notify();
    }
}

/// Where the person was when a reserved key pressed in KiCad opened one of Backplane's overlays (the palette, the terminal): the thread,
/// what its viewer showed, the project page if one was over it. The keyboard goes back to KiCad when the overlay is dismissed with this
/// unchanged (Escape, a click away, an action that leaves the editor on show), and stays with Backplane when the choice went elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Loan { pub thread: String, pub view: String, pub page: Option<String> }
/// Whether the keyboard goes back to KiCad: the same place as when it was lent, with the editor on show.
pub fn loan_back(lent: &Loan, now: &Loan, editor_shown: bool) -> bool { editor_shown && lent == now }

impl crate::Backplane {
    fn kicad_place(&self) -> Loan {
        let v = &self.data["thread"]["viewer"];
        Loan { thread: self.selected.clone(), view: format!("{}|{}", v["open"].as_str().unwrap_or(""), crate::screens::viewer::shown_key(v)), page: self.project_page.clone() }
    }
    /// An overlay opens: when a reserved key in KiCad opened it, where the person was is kept (`kicad_return` gives the keyboard back).
    pub fn kicad_lend(&mut self, cx: &mut Context<Self>) {
        // an overlay (the palette, a sheet) opened: a hand-in still waiting for KiCad's frame is dropped
        if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, _| p.turned_to_backplane(TurnedTo::Overlay)); }
        let lent = self.screens.kicad.as_ref().is_some_and(|p| p.read(cx).lent_recently());
        self.screens.kicad_loan = lent.then(|| self.kicad_place());
        // while the overlay is up the editor takes no input: X hands a key to the window under the pointer when it is inside the focus
        // window, so with the pointer resting over KiCad every key typed into the palette (and its Escape) went to KiCad (lend e2e)
        if lent { if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, _| p.hold_keys(true)); } }
    }
    /// An overlay's choice wants the keyboard itself: the loan ends, the editor takes the pointer again, Backplane keeps the keyboard.
    pub fn kicad_release(&mut self, cx: &mut Context<Self>) {
        if self.screens.kicad_loan.take().is_none() { return }
        if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, _| p.release_hold()); }
    }
    /// An overlay was dismissed: the keyboard back to KiCad when nothing moved (the platform's own hand-over: `give_keys`).
    pub fn kicad_return(&mut self, cx: &mut Context<Self>) {
        let Some(lent) = self.screens.kicad_loan.take() else { return };
        let now = self.kicad_place();
        let shown = crate::screens::mgmt::shows(self.data["thread"]["viewer"]["open"].as_str().unwrap_or("")) && self.project_page.is_none();
        let back = loan_back(&lent, &now, shown);
        eprintln!("GPUI_LOG {}", json!({"kicad_loan_back": back, "moved": lent != now}));
        if let Some(p) = self.screens.kicad.clone() { p.update(cx, |p, cx| if back { p.give_keys(cx) } else { p.release_hold() }); }
    }
}
