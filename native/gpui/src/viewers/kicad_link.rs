//! macOS: KiCad's canvas in our own window (native/kicadhost has KiCad's side). The library in the embedded KiCad gives every picture its
//! canvas presents to a layer tree; a CALayerHost in our view shows it, so the canvas moves, resizes, clips and goes full screen with our
//! window. It lies behind gpui's own layer, which the pane clears there (kicad_pane.rs), so menus, shadows and tooltips of ours are drawn
//! over it as over anything else. KiCad's own window is transparent and takes no input: a monitor on our app's events hands it the
//! mouse and the keys, and our app stays the active one. Only for the editor interface of Backplane's own (`Local.editor_shell`), which draws the menus and bars KiCad's canvas comes without. A KiCad without the library is shown as before.
//!
//! Several KiCads (a project each) stay joined, one of them on show: back on a project seen before, its last picture is there in the same
//! frame. They share one layer of ours, which shows the canvas of one frame of the one on show.
use super::{kicad_pane::{link_route, LinkEvent, LinkPool, RightDo, RightEvent, RightPress, Route}, layer_host::LayerHost, native_child::R};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    ffi::{CStr, c_void},
    io::{BufRead, Write},
    os::unix::net::UnixStream,
    sync::{Mutex, atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}},
    time::{Duration, Instant},
};

type Id = *mut c_void;
#[repr(C)] #[derive(Clone, Copy, Default)] struct Point { x: f64, y: f64 }
#[repr(C)] #[derive(Clone, Copy, Default)] struct Rect { x: f64, y: f64, w: f64, h: f64 }
#[link(name = "objc")] // i18n-ok: a library name for the linker
unsafe extern "C" { fn sel_registerName(n: *const std::ffi::c_char) -> Id; fn objc_getClass(n: *const std::ffi::c_char) -> Id; fn objc_msgSend(); }
#[link(name = "CoreGraphics", kind = "framework")] // i18n-ok: a framework name for the linker
unsafe extern "C" { fn CGEventCreateData(a: *const c_void, event: Id) -> Id; }
#[link(name = "CoreFoundation", kind = "framework")] // i18n-ok: a framework name for the linker
unsafe extern "C" { fn CFDataGetBytePtr(d: Id) -> *const u8; fn CFDataGetLength(d: Id) -> isize; fn CFRelease(o: Id); }
unsafe extern "C" { static _dispatch_main_q: u8; fn dispatch_async_f(queue: *const c_void, context: Id, work: extern "C" fn(Id)); static _NSConcreteGlobalBlock: u8; fn confstr(name: i32, buf: *mut std::ffi::c_char, len: usize) -> usize; }
macro_rules! send {
    ($o:expr, $s:expr $(, $a:expr => $t:ty)* => $r:ty) => {{
        #[allow(unused_unsafe)]
        unsafe { let f: unsafe extern "C" fn(Id, Id $(, $t)*) -> $r = std::mem::transmute(objc_msgSend as *const ()); f($o, sel_registerName($s.as_ptr()) $(, $a)*) }
    }};
}
fn class(n: &CStr) -> Id { unsafe { objc_getClass(n.as_ptr()) } }
fn on_main(f: extern "C" fn(Id)) { unsafe { dispatch_async_f(std::ptr::addr_of!(_dispatch_main_q) as *const c_void, std::ptr::null_mut(), f) } }

/// What a KiCad's side said, written by the thread that reads it; `id` tells one link from an earlier one to the same process.
struct Said { id: u64, canvases: HashMap<u64, u32>, cursor: Option<(Point, Point, Vec<u8>)>, status: Option<String>, gone: bool }
static SAID: Mutex<BTreeMap<u32, Said>> = Mutex::new(BTreeMap::new());
static LINKED: AtomicBool = AtomicBool::new(false);
static KEYS: AtomicBool = AtomicBool::new(false);
/// Moves on with every change of who has the keyboard: a "no longer KiCad's" that was taken back at once (a press on a tool of ours, which
/// hands the keys on to the canvas) never reaches KiCad, whose tools would see their window lose the keyboard.
static KEYS_GEN: AtomicU64 = AtomicU64::new(0);
static TOOL_IDLE: AtomicBool = AtomicBool::new(false);
/// As many KiCads as stay joined.
const WARM: usize = 6;

/// Where the pane is, in the window's pixels from its top left. `keep`: the parts of it the canvas is seen in, from the pane's own top left.
/// `block`: what of ours takes the mouse there, in the window's pixels; more than what is cut out of the picture (a menu's backdrop, which
/// one sees the board through).
#[derive(Clone, PartialEq)]
struct Placed { top: u64, view: usize, at: R, keep: Vec<R>, block: Vec<R>, show: u64, scale: f32, height: f32, screen: (i32, i32, i32, i32) }
struct Link { sock: UnixStream, told: Option<(u64, (i32, i32, i32, i32))>, /** the frame KiCad was told has the keys */ focused: Option<u64>, cursor: Id }
impl Link { fn tell(&mut self, line: &str) { let _ = self.sock.write_all(format!("{line}\n").as_bytes()); } }
impl Drop for Link { fn drop(&mut self) { let _ = self.sock.shutdown(std::net::Shutdown::Both); if !self.cursor.is_null() { send!(self.cursor, c"release" => ()); } } }
/// A right click kept from KiCad, in points from the canvas's top left, and its two events.
struct Click { pid: u32, show: u64, at: (f64, f64), down: String, up: String }
/// All of it. `now`, `inside`, `held` and `right` are of the KiCad on show.
struct Side { pool: LinkPool<Link>, layer: Option<(u32, LayerHost)>, now: Option<Placed>, inside: bool, held: bool, right: RightPress, /** for `take_context_click`, and since when */ asked: Option<((f32, f32), Instant)>, click: Option<Click> }
thread_local! {
    static SIDE: RefCell<Side> = const { RefCell::new(Side { pool: LinkPool::new(), layer: None, now: None, inside: false, held: false, right: RightPress::new(), asked: None, click: None }) };
    /// The process last looked for, since when, and the last try.
    static TRIED: RefCell<Option<(u32, Instant, Instant)>> = const { RefCell::new(None) };
    /// The process whose windows are to be real ones, since when, and whether it was told.
    static FREED: RefCell<Option<(u32, Instant, bool)>> = const { RefCell::new(None) };
}

/// KiCad's canvas is shown in our window: nothing of the two windows' order, activation or overlap applies.
pub fn on() -> bool { LINKED.load(SeqCst) }
/// A KiCad was asked for and not found yet, in the first 10 s: one without the library never answers.
pub fn seeking() -> bool { !on() && TRIED.with_borrow(|t| t.is_some_and(|t| t.1.elapsed() < Duration::from_secs(10))) }
/// The keyboard is KiCad's (our app is the active one all the same).
pub fn has_keys() -> bool { on() && KEYS.load(SeqCst) }
/// The canvas of the frame on show is in our window now: gpui may be cleared over it.
pub fn ready() -> bool { on() && SIDE.with_borrow(Side::ready) }
/// `ready`, in the window with number `top`.
pub fn ready_in(top: u64) -> bool { on() && SIDE.with_borrow(|s| s.ready() && s.now.as_ref().is_some_and(|n| n.top == top)) }
/// The latest line of KiCad's status bar, if its side says one.
pub fn status_text() -> Option<String> { let pid = SIDE.with_borrow(|s| s.pool.active())?; SAID.lock().unwrap().get(&pid)?.status.clone() }

/// The canvas frame `show` of process `pid` draws in.
fn canvas(pid: u32, show: u64) -> Option<u32> { SAID.lock().unwrap().get(&pid)?.canvases.get(&show).copied().filter(|id| *id != 0) }
impl Side {
    fn ready(&self) -> bool {
        let (Some(pid), Some(n), Some((id, h))) = (self.pool.active(), &self.now, &self.layer) else { return false };
        h.shown() && canvas(pid, n.show) == Some(*id)
    }
    fn hide(&self) { if let Some((_, h)) = &self.layer { h.place(None, 1., 0.) } }
    /// Takes the pointer from the frame on show; what to tell KiCad, if it had it.
    fn leave(&mut self) -> Option<String> {
        self.held = false; self.right = RightPress::new();
        let was = std::mem::take(&mut self.inside);
        self.now.as_ref().filter(|_| was).map(|n| format!("out {} -1 -1", n.show)) // i18n-ok: the wire
    }
}

fn path(pid: u32) -> std::path::PathBuf {
    let mut b = [0 as std::ffi::c_char; 1024];
    unsafe { confstr(65537 /* _CS_DARWIN_USER_TEMP_DIR */, b.as_mut_ptr(), b.len()) };
    std::path::Path::new(&*unsafe { CStr::from_ptr(b.as_ptr()) }.to_string_lossy()).join(format!("bp-kicadhost-{pid}.sock"))
}

/// Joined to the KiCad of process `pid`, which is then the one on show, or every KiCad let go of when `want` is false: their windows are real
/// ones from then on. Asked before every placement; a KiCad still starting has no socket yet and is tried again a little later. True when
/// what is on show changed.
pub fn join(pid: u32, want: bool) -> bool {
    let changed = reap();
    if !want || std::env::var_os("BACKPLANE_KICAD_WINDOWS").is_some() { return let_go(pid) || changed }
    FREED.set(None);
    if SIDE.with_borrow(|s| s.pool.has(pid)) { return switch(Some(pid)) || changed }
    // not this one's canvas in the meantime
    let changed = switch(None) || changed;
    if pid == 0 { return changed }
    let (now, first) = (Instant::now(), TRIED.with_borrow(|t| t.filter(|t| t.0 == pid)));
    if first.is_some_and(|t| t.2.elapsed() < Duration::from_millis(80)) { return changed }
    TRIED.set(Some((pid, first.map_or(now, |t| t.1), now)));
    let Some(sock) = connect(pid) else { return changed };
    let Ok(read) = sock.try_clone() else { return changed };
    static IDS: AtomicU64 = AtomicU64::new(0);
    let id = IDS.fetch_add(1, SeqCst);
    SAID.lock().unwrap().insert(pid, Said { id, canvases: HashMap::new(), cursor: None, status: None, gone: false });
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(read).lines().map_while(Result::ok) {
            let mut g = SAID.lock().unwrap();
            let Some(s) = g.get_mut(&pid).filter(|s| s.id == id) else { break };
            hear(s, &line);
        }
        if let Some(s) = SAID.lock().unwrap().get_mut(&pid).filter(|s| s.id == id) { s.gone = true; }
    });
    let old = SIDE.with_borrow_mut(|s| s.pool.add(pid, Link { sock, told: None, focused: None, cursor: std::ptr::null_mut() }, WARM));
    if let Some((old, _)) = old { SAID.lock().unwrap().remove(&old); } // (not told to be a window again: it is off screen, and stays joinable)
    switch(Some(pid));
    monitor();
    eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_link": pid}));
    true
}
fn connect(pid: u32) -> Option<UnixStream> {
    let sock = UnixStream::connect(path(pid)).ok()?;
    let _ = sock.set_write_timeout(Some(Duration::from_millis(250)));
    Some(sock)
}
fn hear(s: &mut Said, line: &str) {
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    let mut w = rest.split(' ');
    match verb {
        "canvas" => if let (Some(win), Some(id)) = (w.next().and_then(|x| x.parse().ok()), w.next().and_then(|x| x.parse().ok())) { s.canvases.insert(win, id); on_main(refresh) }, // i18n-ok: the wire
        "cursor" => { // i18n-ok: the wire
            let mut n = || w.next().and_then(|x| x.parse::<f64>().ok());
            if let (Some(hx), Some(hy), Some(cw), Some(ch)) = (n(), n(), n(), n()) {
                let hex = w.next().unwrap_or("").as_bytes();
                let png = hex.chunks_exact(2).filter_map(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()).collect();
                s.cursor = Some((Point { x: hx, y: hy }, Point { x: cw, y: ch }, png)); on_main(cursor);
            }
        }
        "status" => s.status = Some(rest.trim().to_string()).filter(|t| !t.is_empty()), // i18n-ok: the wire
        _ => {}
    }
}
/// The KiCads that have ended leave the pool. True when the one on show was among them.
pub fn reap() -> bool {
    let dead: Vec<u32> = SAID.lock().unwrap().iter().filter(|(_, s)| s.gone).map(|(p, _)| *p).collect();
    if dead.is_empty() { return false }
    let was = SIDE.with_borrow(|s| s.pool.active()).is_some_and(|p| dead.contains(&p));
    if was { switch(None); }
    SIDE.with_borrow_mut(|s| for p in &dead { s.pool.remove(*p); });
    let mut g = SAID.lock().unwrap();
    for p in dead { g.remove(&p); eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_link_over": p})); }
    was
}
/// The KiCad on show is `to` from now on, or none is (all stay joined). The one before it hears that the pointer and the keyboard left, and is
/// told its place again when it comes back. True when that changed.
fn switch(to: Option<u32>) -> bool {
    let changed = SIDE.with_borrow_mut(|s| {
        if s.pool.active() == to { return false }
        let out = s.leave();
        if let Some(l) = s.pool.now() {
            if let Some(o) = out { l.tell(&o); }
            if let Some(w) = l.focused.take() { l.tell(&format!("focus {w} 0")); } // i18n-ok: the wire
            l.told = None;
        }
        (s.now, s.asked, s.click) = (None, None, None);
        s.pool.switch(to);
        // (to another: its picture takes the place of this one in the placement that follows)
        if to.is_none() { s.hide(); }
        true
    });
    LINKED.store(to.is_some(), SeqCst);
    if to.is_none() && changed { KEYS.store(false, SeqCst); KEYS_GEN.fetch_add(1, SeqCst); }
    changed
}
/// No canvas of KiCad's in our window for now (another project's KiCad that cannot be joined is on the page); all stay joined.
pub fn rest() -> bool { let gone = reap(); switch(None) || gone }
/// Every KiCad joined, and that of process `pid`, shows its windows itself.
fn let_go(pid: u32) -> bool {
    switch(None);
    let was = SIDE.with_borrow_mut(|s| { s.layer = None; s.pool.drain() });
    let any = !was.is_empty();
    for (p, mut l) in was {
        l.tell("release 0"); // i18n-ok: the wire
        SAID.lock().unwrap().remove(&p);
        if p == pid { FREED.set(Some((p, Instant::now(), true))); }
        eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_link_over": p, "released": true}));
    }
    // one never joined may have been started hidden for us (BACKPLANE_KICAD_HOSTED): it is told as well, once
    if pid != 0 && !FREED.with_borrow(|f| f.is_some_and(|f| f.0 == pid)) { FREED.set(Some((pid, Instant::now(), false))); }
    let_go_again();
    any
}
/// A KiCad that was to show its windows itself and had no socket yet: told as soon as it has one, in its first 10 s. (kicad_pane's watch)
pub fn let_go_again() {
    let Some((pid, since, false)) = FREED.with_borrow(|f| *f) else { return };
    if since.elapsed() > Duration::from_secs(10) { return }
    if let Some(mut sock) = connect(pid) { let done = sock.write_all(b"release 0\n").is_ok(); FREED.set(Some((pid, since, done))); } // i18n-ok: the wire
}
fn tell(line: &str) { SIDE.with_borrow_mut(|s| if let Some(l) = s.pool.now() { l.tell(line) }) }

/// The canvas of frame `show` at `at`, but for `over` (what of ours is drawn over it); a press on any of `block` stays ours. None: nothing on
/// show, and nothing forwarded.
pub fn place(top: u64, view: Id, at: Option<R>, over: &[R], block: &[R], show: Option<u64>, scale: f32, height: f32, screen: Option<(i32, i32, i32, i32)>) {
    let now = match (at.filter(|a| a.w > 0 && a.h > 0), show, screen) {
        (Some(at), Some(show), Some(screen)) if !view.is_null() => Placed { top, view: view as usize, at, keep: super::native_child::cut(at, over), block: block.to_vec(), show, scale, height, screen },
        _ => { blank(); return }
    };
    let now = Some(now);
    let same = SIDE.with_borrow_mut(|s| s.pool.active().is_none() || { let same = s.now == now; s.now = now; same });
    if !same { refresh(std::ptr::null_mut()) }
}
/// No picture and no pointer for KiCad: its frame is not on show this moment (a change of editor has none for a few frames). Who has the
/// keyboard stands: the frame that comes next gets it.
pub fn blank() {
    let out = SIDE.with_borrow_mut(|s| { s.hide(); let out = s.leave(); (s.now, s.asked) = (None, None); out });
    if let Some(o) = out { tell(&o); }
}
/// The editor left the page (the 3D view, Files, another design): its picture leaves our window at once, and the keyboard is ours. The link
/// stays: without it KiCad's own window would be a visible one again, over whatever the page shows now.
pub fn hide() { if on() { keys(false); blank(); } }
/// Our window moved: the canvas goes with it, and KiCad is told where on the screen it is now (its menus open at the pointer).
pub fn moved(screen: (i32, i32, i32, i32)) {
    let new = SIDE.with_borrow_mut(|s| s.now.as_mut().is_some_and(|n| std::mem::replace(&mut n.screen, screen) != screen));
    if new { refresh(std::ptr::null_mut()) }
}
extern "C" fn refresh(_: Id) {
    SIDE.with_borrow_mut(|s| {
        let Some(pid) = s.pool.active() else { return };
        let Some(n) = s.now.clone() else { s.hide(); return };
        let Some(l) = s.pool.now() else { return };
        if l.told != Some((n.show, n.screen)) {
            l.told = Some((n.show, n.screen));
            let (x, y, w, h) = n.screen;
            l.tell(&format!("rect {} {x} {y} {w} {h}", n.show)); // i18n-ok: the wire
        }
        if KEYS.load(SeqCst) && l.focused != Some(n.show) { l.focused = Some(n.show); l.tell(&format!("focus {} 1", n.show)); } // i18n-ok: the wire
        let Some(id) = canvas(pid, n.show) else { s.hide(); return };
        match &mut s.layer {
            Some((was, h)) => if *was != id { h.show(id); *was = id; },
            None => { let Some(mut h) = LayerHost::new(id) else { return }; h.hangs = true; h.behind = true; s.layer = Some((id, h)); }
        }
        let (_, h) = s.layer.as_mut().unwrap();
        h.attach(n.view as Id);
        h.place(Some((n.at, &n.keep)), n.scale, n.height);
    })
}

/// The keyboard to the frame on show (and to the one shown after it: `refresh`), or back.
pub fn keys(to_kicad: bool) {
    if !on() || KEYS.swap(to_kicad, SeqCst) == to_kicad { return }
    let mine = KEYS_GEN.fetch_add(1, SeqCst) + 1;
    if to_kicad { refresh(std::ptr::null_mut()); return }
    std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(120)); if KEYS_GEN.load(SeqCst) == mine { on_main(keys_left) } });
}
/// Sends Esc (X keysym 0xff1b) straight to KiCad's frame `win` so a running tool is put down for another (screens/shell.rs).
pub fn poke(win: u64, keysym: u32) {
    if on() && win != 0 && keysym == 0xff1b { tell(&format!("esc {win}")); } // i18n-ok: the wire
}
extern "C" fn keys_left(_: Id) {
    if KEYS.load(SeqCst) { return }
    SIDE.with_borrow_mut(|s| if let Some(l) = s.pool.now() && let Some(w) = l.focused.take() { l.tell(&format!("focus {w} 0")) }) // i18n-ok: the wire
}

extern "C" fn cursor(_: Id) {
    let new: Vec<_> = SAID.lock().unwrap().iter_mut().filter_map(|(p, s)| Some((*p, s.cursor.take()?))).collect();
    for (pid, (hot, size, png)) in new {
        let data = send!(class(c"NSData"), c"dataWithBytes:length:", png.as_ptr() => *const u8, png.len() => usize => Id); // i18n-ok: an Objective-C class name
        let image = send!(send!(class(c"NSImage"), c"alloc" => Id), c"initWithData:", data => Id => Id); // i18n-ok: an Objective-C class name
        if image.is_null() { continue }
        send!(image, c"setSize:", size => Point => ());
        let c = send!(send!(class(c"NSCursor"), c"alloc" => Id), c"initWithImage:hotSpot:", image => Id, hot => Point => Id); // i18n-ok: an Objective-C class name
        send!(image, c"release" => ());
        let old = SIDE.with_borrow_mut(|s| s.pool.get(pid).map_or(c, |l| std::mem::replace(&mut l.cursor, c)));
        if !old.is_null() { send!(old, c"release" => ()); }
    }
    if SIDE.with_borrow(|s| s.inside) { point(std::ptr::null_mut()) }
}
/// KiCad's cursor while the pointer is over its canvas (after gpui set its own for the element there).
extern "C" fn point(_: Id) {
    SIDE.with_borrow_mut(|s| if s.inside || s.held { if let Some(l) = s.pool.now() && !l.cursor.is_null() { send!(l.cursor, c"set" => ()); } });
}

// ---- a right click of ours -----------------------------------------------------------------------------------------------------------

/// Whether nothing but KiCad's Select tool runs, told by whoever knows (the interface, from the hub). While it does, a plain right click on
/// the canvas is ours: `take_context_click`. A running tool's own menu (Cancel, its options) stays KiCad's. False until told.
pub fn set_tool_idle(idle: bool) { TOOL_IDLE.store(idle, SeqCst); }
/// The right click on the canvas that asks for a menu, once: where, in our window's points from its top left. KiCad has not heard of it.
pub fn take_context_click() -> Option<(f32, f32)> { SIDE.with_borrow_mut(|s| s.asked.take()).filter(|a| a.1.elapsed() < ASKED).map(|a| a.0) }
/// One waits to be taken. Not for ever: a menu nobody opened at once is not to come up later.
pub fn context_click_waits() -> bool { SIDE.with_borrow(|s| s.asked.is_some_and(|a| a.1.elapsed() < ASKED)) }
const ASKED: Duration = Duration::from_millis(500);
/// Gives KiCad the last such click after all: it selects what is there and opens its own menu there, wherever the pointer is by now. False when
/// there is none, or its frame is not on show any more.
pub fn replay_context_click() -> bool {
    let sent = SIDE.with_borrow_mut(|s| {
        let Some(c) = s.click.take() else { return false };
        if s.pool.active() != Some(c.pid) || s.now.as_ref().is_none_or(|n| n.show != c.show) { return false }
        let Some(l) = s.pool.now() else { return false };
        let (w, (x, y)) = (c.show, c.at);
        l.tell(&format!("pin {w} {x} {y}\nin {w} {x} {y}\nev {w} {x} {y} {}\nev {w} {x} {y} {}", c.down, c.up)); // i18n-ok: the wire
        s.inside = true; // the next move over anything of ours says `out`
        true
    });
    if sent { keys(true); }
    sent
}

// ---- our app's events ----------------------------------------------------------------------------------------------------------------

#[repr(C)] struct Descriptor { reserved: usize, size: usize }
#[repr(C)] struct Block { isa: *const c_void, flags: i32, reserved: i32, invoke: extern "C" fn(*const Block, Id) -> Id, descriptor: *const Descriptor }
static DESCRIPTOR: Descriptor = Descriptor { reserved: 0, size: std::mem::size_of::<Block>() };
fn monitor() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let block: &'static Block = Box::leak(Box::new(Block { isa: std::ptr::addr_of!(_NSConcreteGlobalBlock) as _, flags: 1 << 28, reserved: 0, invoke: event, descriptor: &DESCRIPTOR }));
        // left, right and other buttons down, up and dragged; moved; keys and modifiers; wheel; magnify
        let mask: u64 = (1..=7).chain([10, 11, 12, 22, 25, 26, 27, 30]).fold(0, |m, b| m | 1 << b);
        let m = send!(class(c"NSEvent"), c"addLocalMonitorForEventsMatchingMask:handler:", mask => u64, block as *const Block => *const Block => Id); // i18n-ok: an Objective-C class name
        send!(m, c"retain" => Id);
    });
}
/// Keys that stay the app's and the system's: Cmd with Q, H, M, W, comma, Tab, ` and the space bar, plus Ctrl+comma for Settings (by key code).
pub fn ours(code: u16, cmd: bool) -> bool { cmd && matches!(code, 12 | 4 | 46 | 13 | 43 | 48 | 50 | 49) }

fn pack(e: Id) -> Option<String> {
    let c = send!(e, c"CGEvent" => Id); if c.is_null() { return None }
    unsafe {
        let d = CGEventCreateData(std::ptr::null(), c); if d.is_null() { return None }
        let b = std::slice::from_raw_parts(CFDataGetBytePtr(d), CFDataGetLength(d) as usize);
        let mut s = String::with_capacity(b.len() * 2);
        for x in b { use std::fmt::Write; let _ = write!(s, "{x:02x}"); }
        CFRelease(d); Some(s)
    }
}
extern "C" fn event(_: *const Block, e: Id) -> Id {
    if !on() { return e }
    let kind = send!(e, c"type" => usize);
    let Some((n, was_in, held)) = SIDE.with_borrow(|s| s.now.clone().map(|n| (n, s.inside, s.held))) else { return e };
    let win = send!(e, c"window" => Id);
    if win.is_null() || send!(win, c"windowNumber" => isize) as u64 != n.top { return e }
    if matches!(kind, 10..=12) {
        if !has_keys() { return e }
        let mods = send!(e, c"modifierFlags" => usize);
        let cmd = mods & (1 << 20) != 0;
        let ctrl = mods & (1 << 18) != 0;
        let code = send!(e, c"keyCode" => u16);
        if ours(code, cmd) || (ctrl && code == 43) { return e }
        if let Some(d) = pack(e) { tell(&format!("key {} {d}", n.show)); } // i18n-ok: the wire
        return if kind == 12 { e } else { std::ptr::null_mut() };
    }
    // where it is in the content view, whatever the title bar takes of the window
    let view = send!(win, c"contentView" => Id); if view.is_null() { return e }
    let p = send!(view, c"convertPoint:fromView:", send!(e, c"locationInWindow" => Point) => Point, std::ptr::null_mut() => Id => Point);
    let (b, k) = (send!(view, c"bounds" => Rect), f64::from(n.scale));
    let down_from_top = if send!(view, c"isFlipped" => bool) { p.y - b.y } else { b.y + b.h - p.y };
    let (px, py) = ((p.x - b.x) * k, down_from_top * k);
    let (x, y) = ((px - n.at.x as f64) / k, (py - n.at.y as f64) / k);
    let what = match kind { 1 | 3 | 25 => LinkEvent::Down, 2 | 4 | 26 => LinkEvent::Up, 6 | 7 | 27 => LinkEvent::Drag, _ => LinkEvent::Other };
    let buttons = send!(class(c"NSEvent"), c"pressedMouseButtons" => usize); // i18n-ok: an Objective-C class name
    let (route, now_in, now_held) = link_route((px, py), n.at, &n.block, what, buttons != 0, held);
    SIDE.with_borrow_mut(|s| { s.inside = now_in; s.held = now_held; if route == Route::Ours { s.right = RightPress::new(); } });
    if route == Route::Ours {
        if was_in { tell(&format!("out {} {x} {y}", n.show)); } // i18n-ok: the wire
        return e;
    }
    if !was_in { tell(&format!("in {} {x} {y}", n.show)); } // i18n-ok: the wire
    // a plain right click while no tool runs is kept: the menu is ours. Until it is known to be one and not a drag (KiCad pans with it).
    let right = match kind {
        // shift, control, option, command; a button besides the right one
        3 => RightEvent::Down { plain: TOOL_IDLE.load(SeqCst) && !held && buttons & !2 == 0 && send!(e, c"modifierFlags" => usize) & (0xf << 17) == 0 },
        4 => RightEvent::Up, 7 => RightEvent::Drag, 5 if buttons & 2 == 0 => RightEvent::Free, _ => RightEvent::Other,
    };
    match SIDE.with_borrow_mut(|s| s.right.step(right, (x, y), || pack(e))) {
        RightDo::Pass => if what == LinkEvent::Down { keys(true) },
        RightDo::Keep => { on_main(point); return e }
        RightDo::PassBoth((dx, dy), down) => { keys(true); tell(&format!("ev {} {dx} {dy} {down}", n.show)); } // i18n-ok: the wire
        RightDo::Click(at, down) => {
            // (the menu wants the arrow keys and Esc)
            keys(false);
            let click = pack(e).and_then(|up| SIDE.with_borrow(|s| s.pool.active()).map(|pid| Click { pid, show: n.show, at, down, up }));
            SIDE.with_borrow_mut(|s| { s.click = click; s.asked = Some((((n.at.x as f64 / k + at.0) as f32, (n.at.y as f64 / k + at.1) as f32), Instant::now())); });
            return e; // gpui hears the button's end and looks for it (`take_context_click`)
        }
    }
    if let Some(d) = pack(e) { tell(&format!("ev {} {x} {y} {d}", n.show)); } // i18n-ok: the wire
    on_main(point);
    // the wheel is the canvas's alone; the rest gpui hears too (its menus close, its fields let go of the keyboard)
    if matches!(kind, 22 | 30) { std::ptr::null_mut() } else { e }
}

/// Our window's view, its scale and the height of its content.
pub fn view_of(window: Id) -> (Id, f32, f32) {
    if window.is_null() { return (std::ptr::null_mut(), 1., 0.) }
    let v = send!(window, c"contentView" => Id);
    (v, send!(window, c"backingScaleFactor" => f64) as f32, send!(v, c"frame" => Rect).h as f32)
}

#[cfg(test)]
mod tests {
    #[test] fn the_apps_own_chords_never_go_to_kicad() {
        assert!(super::ours(12, true) && super::ours(13, true), "Cmd+Q, Cmd+W");
        assert!(!super::ours(12, false) && !super::ours(6, true), "Q alone, Cmd+Z");
    }
}
