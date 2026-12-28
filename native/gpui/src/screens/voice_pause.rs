//! What pauses always-on when this window records (its hub is on another machine): the same three as on the hub (`voice/always.rs` there), seen on this machine.
//!
//! | | the screen is locked | another app uses the microphone |
//! |---|---|---|
//! | Linux | logind's `LockedHint`, and the lockers that do not set it, while they run | PipeWire's capture streams, else `pactl` (both: `bp_plat::pause`) |
//! | Windows | the session's lock state (`WTSQuerySessionInformationW`, `WTSSessionInfoEx`) | the system's own record of who uses the microphone (`ConsentStore`) |
//! | macOS | `CGSSessionScreenIsLocked` of the login session | cannot be seen |
use bp_plat::ask::Ask;
use std::time::Duration;

/// How often this machine is looked at while always-on is on, as the hub looks at its own: a lock closes the microphone within 2 s and the look.
pub const EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 2000 });
/// The looks that were acted on: a test waits for those, not for a time.
#[cfg(test)] pub static LOOKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What the person set (Settings, Voice, "Pause while"), from the hub's `always` frame; an older hub sends none, then as they are out of the box.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules { pub lock: bool, pub call: bool, pub away: bool, pub ignore: Vec<String> }
impl Default for Rules { fn default() -> Rules { Rules { lock: true, call: true, away: false, ignore: vec![] } } }

/// This machine now; at first nothing is known (`Ask::Late`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen { pub locked: Ask<bool>, pub apps: Ask<Vec<String>> }
impl Seen {
    /// What is known now, after this look: what did not answer stays as it was in `last`.
    pub fn after(self, last: Seen) -> Seen { Seen { locked: self.locked.after(last.locked), apps: self.apps.after(last.apps) } }
    /// What cannot be seen, for the note in Settings: "lock", "call", both with a comma, or "".
    pub fn blind(&self) -> &'static str { match (self.locked == Ask::Not, self.apps == Ask::Not) { (true, true) => "lock,call", (true, false) => "lock", (false, true) => "call", _ => "" } }
}

/// Why always-on is paused now ("" when it listens); the hub's words (`pause_reason`).
pub fn reason(r: &Rules, s: &Seen, focused: bool) -> String {
    /* i18n-ok: the hub's words, as it says them for its own microphone */ if r.lock && s.locked == Ask::Seen(true) { return "the screen is locked".into() }
    let apps: Vec<&str> = s.apps.seen().into_iter().flatten().map(String::as_str).filter(|a| { let a = a.to_lowercase(); !r.ignore.iter().any(|i| !i.trim().is_empty() && a.contains(&i.trim().to_lowercase())) }).collect();
    if r.call && !apps.is_empty() { return format!("{} is using the microphone", apps.join(", ")) } // i18n-ok: as above
    if r.away && !focused { return "Backplane is in the background".into() } // i18n-ok: as above
    // before the first answer the microphone stays closed
    if r.lock && s.locked == Ask::Late { return "it is not known yet whether the screen is locked".into() } // i18n-ok: as above
    if r.call && s.apps == Ask::Late { return "it is not known yet whether another app uses the microphone".into() } // i18n-ok: as above
    String::new()
}
/// Our own programs are not "another app".
#[cfg(target_os = "windows")]
fn ours(name: &str) -> bool { let n = name.to_lowercase(); n.contains("backplane") || ["pw-record", "parecord", "arecord"].contains(&n.trim_end_matches(".exe")) }

/// What a look remembers for the next one (on Linux).
pub use sys::Machine;
/// Looks now. Blocking (it runs programs on Linux): call it off the UI thread. `BACKPLANE_PAUSE_SEEN` (tests): a file with "locked" and "app NAME" lines instead of this machine; "unseen lock": it cannot be seen, "hangs lock", "hangs call": it does not answer.
pub fn look(m: &mut Machine) -> Seen {
    if let Some(f) = std::env::var_os("BACKPLANE_PAUSE_SEEN") {
        let t = std::fs::read_to_string(f).unwrap_or_default();
        let is = |l: &str| t.lines().any(|x| x == l);
        return Seen { locked: if is("hangs lock") { Ask::Late } else if is("unseen lock") { Ask::Not } else { Ask::Seen(is("locked")) }, apps: if is("hangs call") { Ask::Late } else { Ask::Seen(t.lines().filter_map(|l| l.strip_prefix("app ")).map(String::from).collect()) } } // i18n-ok: words of the tests' file
    }
    sys::look(m)
}

#[cfg(target_os = "linux")]
mod sys {
    pub type Machine = bp_plat::pause::Machine;
    /// The person's own list is applied in `reason`.
    pub fn look(m: &mut Machine) -> super::Seen { let (apps, locked) = m.look(&[]); super::Seen { locked, apps } }
}
#[cfg(not(target_os = "linux"))] #[derive(Default)] pub struct Nothing;
#[cfg(target_os = "windows")]
mod sys {
    use super::{ours, Ask, Seen};
    use windows_sys::Win32::System::{Registry::*, RemoteDesktop::*, SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64}};
    fn locked() -> Option<bool> {
        let (mut p, mut n) = (std::ptr::null_mut::<u16>(), 0u32);
        // SAFETY: on success `p` holds `n` bytes until WTSFreeMemory; read only when they are enough for the struct, and its level says which part is filled
        unsafe {
            if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut p, &mut n) == 0 || p.is_null() { return None }
            let flags = (n as usize >= std::mem::size_of::<WTSINFOEXW>()).then(|| std::ptr::read_unaligned(p as *const WTSINFOEXW)).filter(|i| i.Level == 1).map(|i| i.Data.WTSInfoExLevel1.SessionFlags);
            WTSFreeMemory(p as _);
            match flags { Some(0) => Some(true), Some(1) => Some(false), _ => None } // WTS_SESSIONSTATE_LOCK, _UNLOCK; else unknown
        }
    }
    struct Key(HKEY);
    impl Drop for Key { fn drop(&mut self) { unsafe { RegCloseKey(self.0); } } }
    impl Key {
        fn open(at: HKEY, name: &str) -> Option<Key> { let w: Vec<u16> = name.encode_utf16().chain([0]).collect(); let mut k = std::ptr::null_mut(); (unsafe { RegOpenKeyExW(at, w.as_ptr(), 0, KEY_READ, &mut k) } == 0).then_some(Key(k)) }
        fn kids(&self) -> Vec<String> { (0..).map_while(|i| { let (mut b, mut n) = ([0u16; 256], 256u32); (unsafe { RegEnumKeyExW(self.0, i, b.as_mut_ptr(), &mut n, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } == 0).then(|| String::from_utf16_lossy(&b[..n as usize])) }).collect() }
        fn time(&self, name: &str) -> Option<u64> { let w: Vec<u16> = name.encode_utf16().chain([0]).collect(); let (mut v, mut n) = (0u64, 8u32); (unsafe { RegGetValueW(self.0, std::ptr::null(), w.as_ptr(), RRF_RT_REG_QWORD, std::ptr::null_mut(), &mut v as *mut u64 as _, &mut n) } == 0).then_some(v) }
    }
    /// Who has the microphone open: started since this machine did, and not stopped (a start left over from before a crash of the machine does not count).
    fn apps() -> Option<Vec<String>> {
        let root = Key::open(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone")?; // i18n-ok: a registry path
        let boot = unsafe { let mut t = std::mem::zeroed(); GetSystemTimeAsFileTime(&mut t); (((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64).saturating_sub(GetTickCount64() * 10_000) };
        let uses = |k: &Key, n: &str| Key::open(k.0, n).is_some_and(|a| a.time("LastUsedTimeStop") == Some(0) && a.time("LastUsedTimeStart").is_some_and(|t| t >= boot)); // i18n-ok: registry names
        let mut out: Vec<String> = root.kids().into_iter().filter(|n| n != "NonPackaged" && uses(&root, n)).map(|n| n.split(['_', '.']).filter(|p| !p.is_empty()).nth(1).unwrap_or(&n).to_string()).collect();
        if let Some(np) = Key::open(root.0, "NonPackaged") { out.extend(np.kids().into_iter().filter(|n| uses(&np, n)).map(|n| n.rsplit('#').next().unwrap_or(&n).trim_end_matches(".exe").to_string())) } // C:#Program Files#App#app.exe // i18n-ok: a registry name
        out.retain(|n| !ours(n)); out.dedup(); Some(out)
    }
    pub type Machine = super::Nothing;
    pub fn look(_: &mut Machine) -> Seen { Seen { locked: locked().map_or(Ask::Failed, Ask::Seen), apps: apps().map_or(Ask::Failed, Ask::Seen) } }
}
#[cfg(target_os = "macos")]
mod sys {
    use super::{Ask, Seen};
    use std::ffi::{c_char, c_void};
    #[link(name = "CoreGraphics", kind = "framework")] unsafe extern "C" { fn CGSessionCopyCurrentDictionary() -> *const c_void; } // i18n-ok: a framework name for the linker
    #[link(name = "CoreFoundation", kind = "framework")] unsafe extern "C" { // i18n-ok: a framework name for the linker
        static kCFBooleanFalse: *const c_void; fn CFGetTypeID(p: *const c_void) -> usize; fn CFNumberGetTypeID() -> usize; fn CFNumberGetValue(n: *const c_void, kind: isize, to: *mut c_void) -> u8;
        fn CFStringCreateWithCString(a: *const c_void, s: *const c_char, enc: u32) -> *const c_void; fn CFDictionaryGetValue(d: *const c_void, k: *const c_void) -> *const c_void; fn CFRelease(p: *const c_void);
    }
    /// The key is there only while the screen is locked: there, it is locked, unless its value says no (false, or the number 0; both kinds have been seen).
    /// SAFETY: `v` is null or a CoreFoundation object
    unsafe fn says(v: *const c_void) -> bool { unsafe {
        if v.is_null() || v == kCFBooleanFalse { return false }
        let mut n = 1f64; !(CFGetTypeID(v) == CFNumberGetTypeID() && CFNumberGetValue(v, 13, &mut n as *mut f64 as _) != 0 && n == 0.0) // 13: kCFNumberDoubleType
    } }
    pub type Machine = super::Nothing;
    pub fn look(_: &mut Machine) -> Seen {
        // SAFETY: Create/Copy give one reference each, released here; a value got from the dictionary lives as long as it does
        let locked = unsafe {
            let d = CGSessionCopyCurrentDictionary(); if d.is_null() { return Seen { locked: Ask::Failed, apps: Ask::Not } }
            let k = CFStringCreateWithCString(std::ptr::null(), c"CGSSessionScreenIsLocked".as_ptr(), 0x0800_0100); let l = says(CFDictionaryGetValue(d, k)); CFRelease(k); CFRelease(d); l // i18n-ok: a key of the login session
        };
        Seen { locked: Ask::Seen(locked), apps: Ask::Not }
    }
    #[cfg(test)] mod tests {
        use super::*; use core::prelude::v1::test;
        #[link(name = "CoreFoundation", kind = "framework")] unsafe extern "C" { static kCFBooleanTrue: *const c_void; fn CFNumberCreate(a: *const c_void, kind: isize, v: *const c_void) -> *const c_void; } // i18n-ok: a framework name for the linker
        #[test] fn the_lock_is_read_whatever_kind_its_value_has() {
            let n = |n: i32| unsafe { let v = CFNumberCreate(std::ptr::null(), 3, &n as *const i32 as _); let l = says(v); CFRelease(v); l };
            assert_eq!(unsafe { (says(std::ptr::null()), says(kCFBooleanFalse), says(kCFBooleanTrue)) }, (false, false, true)); assert_eq!((n(0), n(1)), (false, true));
        }
    }
}
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod sys { pub type Machine = super::Nothing; pub fn look(_: &mut Machine) -> super::Seen { super::Seen { locked: super::Ask::Not, apps: super::Ask::Not } } }

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    #[test] fn the_reason_is_the_first_that_holds_and_only_what_was_asked_for() {
        let (r, on) = (Rules::default(), Seen { locked: Ask::Seen(true), apps: Ask::Seen(vec!["Zoom".into()]) });
        assert_eq!(reason(&r, &on, false), "the screen is locked");
        assert_eq!(reason(&Rules { lock: false, ..r.clone() }, &on, false), "Zoom is using the microphone");
        assert_eq!(reason(&Rules { lock: false, ignore: vec![" zoom".into()], ..r.clone() }, &on, false), "", "in the background it goes on unless asked");
        assert_eq!(reason(&Rules { lock: false, call: false, away: true, ..r.clone() }, &on, false), "Backplane is in the background");
        assert_eq!(reason(&Rules { away: true, ..r.clone() }, &Seen { locked: Ask::Seen(false), apps: Ask::Seen(vec![]) }, true), "");
        let blind = Seen { locked: Ask::Not, apps: Ask::Not }; assert_eq!((reason(&r, &blind, true).as_str(), blind.blind()), ("", "lock,call"), "what cannot be seen pauses nothing; Settings says so");
    }
    #[test] fn what_does_not_answer_stays_as_it_was_and_opens_nothing_at_first() {
        let r = Rules::default(); let (free, late) = (Seen { locked: Ask::Seen(false), apps: Ask::Seen(vec![]) }, Seen::default());
        assert_eq!(late.blind(), "", "it is not said to be unseen"); assert_ne!(reason(&r, &late.clone().after(Seen::default()), true), "");
        for one in [Seen { locked: Ask::Late, ..free.clone() }, Seen { apps: Ask::Late, ..free.clone() }] { assert_ne!(reason(&r, &one, true), "", "{one:?}"); assert_eq!(reason(&r, &one.after(free.clone()), true), ""); }
        assert_eq!(reason(&Rules { lock: false, call: false, ..r.clone() }, &late, true), "", "nothing was asked for");
        for held in [Seen { locked: Ask::Seen(true), ..free.clone() }, Seen { apps: Ask::Seen(vec!["Zoom".into()]), ..free.clone() }] { assert_eq!(late.clone().after(held.clone()), held); assert_eq!(free.clone().after(held), free); }
        assert_eq!(Seen { apps: Ask::Late, ..free.clone() }.after(Seen { locked: Ask::Seen(true), apps: Ask::Seen(vec!["Zoom".into()]) }), Seen { apps: Ask::Seen(vec!["Zoom".into()]), ..free }, "each by itself");
    }
}
