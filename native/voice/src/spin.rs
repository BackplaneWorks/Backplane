//! The recognizer's threads spin for 50 µs between pieces of work and then sleep, instead of spinning on.
//!
//! onnxruntime's threads wait for their next piece in a long busy loop unless a session is made with `session.intra_op.spin_duration_us`. That loop cost
//! dictation about one and a half times the processor time or more, for the same words at the same speed. Not spinning at all (`allow_spinning` = 0) saves a
//! little more, for six times the wake-ups. sherpa-onnx makes the sessions and has no setting for it, so its call is met on the way: onnxruntime hands every caller one table of functions (`OrtApi`), and the two entries that make a session are replaced
//! by ours, which put the option in and call the real ones. Ours do that only on a thread inside `quiet`, so the voice detector, the end-of-turn model
//! and the speaker model are made as ever.
//!
//! Only for the onnxruntime whose table is known (`VERSION`). Another version, a missing symbol, a page that cannot be written, or
//! BACKPLANE_VOICE_SPIN=1: nothing is touched, the recognizer is made as before, and the log says so once.

use std::cell::Cell;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// The onnxruntime in the pinned sherpa-onnx runtime. Its table's entries are used by index: another version is not touched.
const VERSION: &str = "1.28.2";
/// Set to 1: onnxruntime is left alone.
const SWITCH: &str = "BACKPLANE_VOICE_SPIN";
const KEY: &CStr = c"session.intra_op.spin_duration_us";
/// Longer spins cost more processor time, shorter ones more wake-ups (4 processors, 28 s of speech: 200 µs 64 s and 360 a second, 50 µs 59 s and 1,600,
/// 10 µs 56 s and 4,100, 0 52 s and 10,500; as onnxruntime has it 94 s and 210).
const MICROS: &CStr = c"50";
/// Entries of OrtApi (onnxruntime_c_api.h 1.28.2), by index.
mod ix {
    pub const CREATE_SESSION: usize = 7;
    pub const CREATE_SESSION_FROM_ARRAY: usize = 8;
    pub const RELEASE_STATUS: usize = 93;
    pub const ADD_CONFIG: usize = 130;
    pub const GET_CONFIG: usize = 238;
}

type P = *const c_void;
type Status = *mut c_void;
type FromFile = unsafe extern "C" fn(P, P, P, *mut P) -> Status;
type FromArray = unsafe extern "C" fn(P, P, usize, P, *mut P) -> Status;
#[repr(C)]
struct ApiBase {
    get_api: unsafe extern "C" fn(u32) -> *const P,
    version: unsafe extern "C" fn() -> *const c_char,
}

/// The table, and the two entries as onnxruntime made them. Set before ours are put in.
static TABLE: AtomicPtr<P> = AtomicPtr::new(std::ptr::null_mut());
static FILE: AtomicUsize = AtomicUsize::new(0);
static ARRAY: AtomicUsize = AtomicUsize::new(0);
static READY: OnceLock<bool> = OnceLock::new();

thread_local! {
    /// Some(n) inside `quiet`: how many sessions were made with the option in place.
    static MADE: Cell<Option<usize>> = const { Cell::new(None) };
}

unsafe fn entry(i: usize) -> P {
    *TABLE.load(Ordering::Acquire).add(i)
}

/// Puts the option in OPTIONS and reads it back from there: true when it is in place.
unsafe fn put(options: P) -> bool {
    let release: unsafe extern "C" fn(Status) = std::mem::transmute(entry(ix::RELEASE_STATUS));
    let add: unsafe extern "C" fn(P, *const c_char, *const c_char) -> Status = std::mem::transmute(entry(ix::ADD_CONFIG));
    let get: unsafe extern "C" fn(P, *const c_char, *mut c_char, *mut usize) -> Status = std::mem::transmute(entry(ix::GET_CONFIG));
    let ok = |s: Status| {
        if !s.is_null() {
            release(s);
        }
        s.is_null()
    };
    let (mut got, mut n) = ([0 as c_char; 8], 8usize);
    !options.is_null() && ok(add(options, KEY.as_ptr(), MICROS.as_ptr())) && ok(get(options, KEY.as_ptr(), got.as_mut_ptr(), &mut n)) && CStr::from_ptr(got.as_ptr()) == MICROS
}

unsafe fn before(options: P) -> bool {
    MADE.with(Cell::get).is_some() && put(options)
}

fn after(set: bool, s: Status) -> Status {
    if set && s.is_null() {
        MADE.with(|m| m.set(m.get().map(|n| n + 1)));
    }
    s
}

unsafe extern "C" fn from_file(env: P, path: P, options: P, out: *mut P) -> Status {
    let set = before(options);
    let real: FromFile = std::mem::transmute(FILE.load(Ordering::Acquire));
    after(set, real(env, path, options, out))
}

unsafe extern "C" fn from_array(env: P, data: P, len: usize, options: P, out: *mut P) -> Status {
    let set = before(options);
    let real: FromArray = std::mem::transmute(ARRAY.load(Ordering::Acquire));
    after(set, real(env, data, len, options, out))
}

/// Meets the calls that make sessions in the onnxruntime LIB. Once in the process's life; not at all with BACKPLANE_VOICE_SPIN=1.
pub fn install(lib: &libloading::Library) {
    READY.get_or_init(|| done(std::env::var(SWITCH).ok().as_deref(), || unsafe { meet(lib) }));
}

fn done(switch: Option<&str>, meet: impl FnOnce() -> Result<(), String>) -> bool {
    let r = if switch == Some("1") { Err(format!("{SWITCH}=1")) } else { meet() };
    if let Err(e) = &r {
        crate::out::log(&format!("the recognizer's threads spin on between pieces of work, as onnxruntime has it ({e})"));
    }
    r.is_ok()
}

unsafe fn meet(lib: &libloading::Library) -> Result<(), String> {
    let base: unsafe extern "C" fn() -> *const ApiBase = *lib.get(b"OrtGetApiBase\0").map_err(|e| e.to_string())?;
    let base = base();
    if base.is_null() {
        return Err("onnxruntime gave no API".into());
    }
    known(&CStr::from_ptr(((*base).version)()).to_string_lossy())?;
    let table = ((*base).get_api)(1) as *mut P; // one table for every version
    if table.is_null() {
        return Err("onnxruntime gave no API".into());
    }
    swap(table)
}

/// Puts our two functions into TABLE, the real ones kept.
unsafe fn swap(table: *mut P) -> Result<(), String> {
    TABLE.store(table, Ordering::Release);
    FILE.store(entry(ix::CREATE_SESSION) as usize, Ordering::Release);
    ARRAY.store(entry(ix::CREATE_SESSION_FROM_ARRAY) as usize, Ordering::Release);
    write(table.add(ix::CREATE_SESSION), from_file as FromFile as *mut c_void)?;
    write(table.add(ix::CREATE_SESSION_FROM_ARRAY), from_array as FromArray as *mut c_void)
}

fn known(version: &str) -> Result<(), String> {
    if version == VERSION { Ok(()) } else { Err(format!("its version is {version}, {VERSION} is the one known here")) }
}

/// Puts WHAT at AT, an entry of the table, in one store: a thread making a session meanwhile sees the old entry or ours, both whole. Its page (an
/// aligned entry is never on two) is put back as it was, and one that is writable already is not touched: other data lives there.
#[cfg(unix)]
unsafe fn write(at: *mut P, what: *mut c_void) -> Result<(), String> {
    let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
    let p = at as usize / page * page;
    let was = protection(p)?;
    let shut = was & libc::PROT_WRITE == 0;
    if shut {
        protect(p, page, was | libc::PROT_WRITE)?;
    }
    (*(at as *mut AtomicPtr<c_void>)).store(what, Ordering::Release);
    if shut { protect(p, page, was) } else { Ok(()) }
}

/// How the page at P is protected now (PROT_*).
#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn protection(p: usize) -> Result<i32, String> {
    let maps = std::fs::read_to_string("/proc/self/maps").map_err(|e| format!("/proc/self/maps: {e}"))?;
    let of = |l: &str| {
        let (range, rest) = l.split_once(' ')?;
        let (a, z) = range.split_once('-')?;
        let (a, z) = (usize::from_str_radix(a, 16).ok()?, usize::from_str_radix(z, 16).ok()?);
        let has = |c: char, bit: i32| if rest.get(..3).is_some_and(|m| m.contains(c)) { bit } else { 0 };
        (a <= p && p < z).then(|| has('r', libc::PROT_READ) | has('w', libc::PROT_WRITE) | has('x', libc::PROT_EXEC))
    };
    maps.lines().find_map(of).ok_or_else(|| "its table is on no page of /proc/self/maps".into())
}

#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn protect(p: usize, size: usize, how: i32) -> Result<(), String> {
    if libc::mprotect(p as *mut c_void, size, how) == 0 { Ok(()) } else { Err(format!("mprotect: {}", std::io::Error::last_os_error())) }
}

#[cfg(target_os = "macos")]
extern "C" {
    static mach_task_self_: u32;
    fn mach_vm_protect(task: u32, address: u64, size: u64, set_maximum: i32, protection: i32) -> i32;
    fn mach_vm_region(task: u32, address: *mut u64, size: *mut u64, flavor: i32, info: *mut i32, count: *mut u32, object: *mut u32) -> i32;
}

/// How the page at P is protected now (VM_PROT_*, whose bits are PROT_*'s).
#[cfg(target_os = "macos")]
unsafe fn protection(p: usize) -> Result<i32, String> {
    const BASIC_INFO_64: i32 = 9; // vm_region_basic_info_64: nine ints, `protection` the first
    let (mut at, mut size, mut info, mut count, mut object) = (p as u64, 0u64, [0i32; 9], 9u32, 0u32);
    match mach_vm_region(mach_task_self_, &mut at, &mut size, BASIC_INFO_64, info.as_mut_ptr(), &mut count, &mut object) {
        0 if at <= p as u64 && (p as u64) < at + size => Ok(info[0]),
        0 => Err("its table is on no page of this process".into()),
        e => Err(format!("mach_vm_region: {e}")),
    }
}

/// A Mac's constant data takes writes only on a page of the process's own (VM_PROT_COPY), which mprotect cannot ask for.
#[cfg(target_os = "macos")]
unsafe fn protect(p: usize, size: usize, how: i32) -> Result<(), String> {
    const COPY: i32 = 0x10;
    let how = if how & libc::PROT_WRITE != 0 { how | COPY } else { how };
    match mach_vm_protect(mach_task_self_, p as u64, size as u64, 0, how) {
        0 => Ok(()),
        e => Err(format!("mach_vm_protect: {e}")),
    }
}

/// As above; VirtualProtect says how the page was.
#[cfg(windows)]
unsafe fn write(at: *mut P, what: *mut c_void) -> Result<(), String> {
    use windows::Win32::System::Memory::{VirtualProtect, PAGE_PROTECTION_FLAGS, PAGE_READWRITE};
    let len = std::mem::size_of::<P>();
    let mut old = PAGE_PROTECTION_FLAGS(0);
    VirtualProtect(at as *const c_void, len, PAGE_READWRITE, &mut old).map_err(|e| format!("VirtualProtect: {e}"))?;
    (*(at as *mut AtomicPtr<c_void>)).store(what, Ordering::Release);
    let mut was = PAGE_PROTECTION_FLAGS(0);
    VirtualProtect(at as *const c_void, len, old, &mut was).map_err(|e| format!("VirtualProtect: {e}"))
}

/// Whether the calls are met.
pub fn ready() -> bool {
    READY.get() == Some(&true)
}

/// Runs F; the sessions it makes on this thread get threads that soon sleep between pieces of work. Second: how many did.
pub fn quiet<T>(f: impl FnOnce() -> T) -> (T, usize) {
    if !ready() {
        return (f(), 0);
    }
    struct Off;
    impl Drop for Off {
        fn drop(&mut self) {
            MADE.with(|m| m.set(None));
        }
    }
    MADE.with(|m| m.set(Some(0)));
    let _off = Off;
    let r = f();
    (r, MADE.with(Cell::get).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_known_onnxruntime_is_touched() {
        assert!(known(VERSION).is_ok());
        for v in ["1.28.1", "1.29.0", "1.28.20", ""] {
            assert!(known(v).is_err(), "{v}");
        }
    }

    #[test]
    fn the_switch_leaves_onnxruntime_alone() {
        assert!(!done(Some("1"), || panic!("touched")));
        for on in [None, Some(""), Some("0")] {
            assert!(done(on, || Ok(())), "{on:?}");
        }
        assert!(!done(None, || Err("no".into())));
    }

    // An entry on a read-only page and one on a writable page, the other kind of page beside it: both written, both pages as they were.
    #[cfg(unix)]
    #[test]
    fn a_page_is_put_back_as_it_was() {
        const R: i32 = libc::PROT_READ;
        const RW: i32 = libc::PROT_READ | libc::PROT_WRITE;
        unsafe {
            let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
            for (one, two) in [(R, RW), (RW, R)] {
                let m = libc::mmap(std::ptr::null_mut(), 2 * page, RW, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) as *mut u8;
                let pages = [(m, one), (m.add(page), two)];
                for (p, how) in pages {
                    assert_eq!(libc::mprotect(p as *mut c_void, page, how), 0);
                }
                for (p, how) in pages {
                    let last = p.add(page - 8) as *mut P;
                    write(last, 5 as *mut c_void).unwrap();
                    assert_eq!(last.read_volatile() as usize, 5);
                    assert_eq!((protection(m as usize).unwrap(), protection(m as usize + page).unwrap()), (one, two));
                    if how == RW {
                        p.write_volatile(7); // what else lives there can still be written
                    }
                }
                libc::munmap(m as *mut c_void, 2 * page);
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_page_is_put_back_as_it_was() {
        use windows::Win32::System::Memory::*;
        unsafe {
            for how in [PAGE_READONLY, PAGE_READWRITE] {
                let m = VirtualAlloc(None, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
                let mut old = PAGE_PROTECTION_FLAGS(0);
                VirtualProtect(m, 4096, how, &mut old).unwrap();
                write(m as *mut P, 5 as *mut c_void).unwrap();
                assert_eq!((m as *const P).read_volatile() as usize, 5);
                let mut i = MEMORY_BASIC_INFORMATION::default();
                VirtualQuery(Some(m), &mut i, std::mem::size_of_val(&i));
                assert_eq!(i.Protect, how);
            }
        }
    }

    // A stand-in for onnxruntime: a table on a page of its own, made read-only, as the real one's is. Its options are a list of what was put in.
    #[cfg(unix)]
    #[test]
    fn a_session_made_inside_quiet_gets_the_option_and_no_other_does() {
        use std::sync::Mutex;
        static SEEN: Mutex<Vec<Option<String>>> = Mutex::new(vec![]);
        unsafe extern "C" fn add(o: P, k: *const c_char, v: *const c_char) -> Status {
            assert_eq!(CStr::from_ptr(k), KEY);
            *(o as *mut Option<String>) = Some(CStr::from_ptr(v).to_str().unwrap().into());
            std::ptr::null_mut()
        }
        unsafe extern "C" fn get(o: P, _: *const c_char, out: *mut c_char, n: *mut usize) -> Status {
            let v = (*(o as *const Option<String>)).clone().unwrap();
            assert!(*n > v.len());
            std::ptr::copy_nonoverlapping(v.as_ptr() as *const c_char, out, v.len());
            *out.add(v.len()) = 0;
            std::ptr::null_mut()
        }
        unsafe extern "C" fn file(_: P, _: P, o: P, _: *mut P) -> Status {
            SEEN.lock().unwrap().push((*(o as *const Option<String>)).clone());
            std::ptr::null_mut()
        }
        unsafe extern "C" fn array(e: P, _: P, _: usize, o: P, s: *mut P) -> Status {
            file(e, e, o, s)
        }
        unsafe extern "C" fn release(_: Status) {}
        unsafe {
            let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
            let t = libc::mmap(std::ptr::null_mut(), page, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) as *mut P;
            assert!(page > (ix::GET_CONFIG + 1) * std::mem::size_of::<P>());
            *t.add(ix::CREATE_SESSION) = file as FromFile as P;
            *t.add(ix::CREATE_SESSION_FROM_ARRAY) = array as FromArray as P;
            *t.add(ix::RELEASE_STATUS) = release as unsafe extern "C" fn(Status) as P;
            *t.add(ix::ADD_CONFIG) = add as unsafe extern "C" fn(P, *const c_char, *const c_char) -> Status as P;
            *t.add(ix::GET_CONFIG) = get as unsafe extern "C" fn(P, *const c_char, *mut c_char, *mut usize) -> Status as P;
            assert_eq!(libc::mprotect(t as *mut c_void, page, libc::PROT_READ), 0);
            swap(t).unwrap();
            assert_eq!(protection(t as usize).unwrap(), libc::PROT_READ);
            let _ = READY.set(true);
            let make = |i: usize| {
                let mut o: Option<String> = None;
                let (o, mut s) = (&mut o as *mut _ as P, std::ptr::null());
                let n = std::ptr::null();
                if i == ix::CREATE_SESSION {
                    std::mem::transmute::<P, FromFile>(*t.add(i))(n, n, o, &mut s);
                } else {
                    std::mem::transmute::<P, FromArray>(*t.add(i))(n, n, 0, o, &mut s);
                }
            };
            make(ix::CREATE_SESSION); // the voice detector, before
            let (_, n) = quiet(|| {
                make(ix::CREATE_SESSION);
                make(ix::CREATE_SESSION_FROM_ARRAY);
                std::thread::scope(|s| {
                    let a = t as usize;
                    s.spawn(move || {
                        // another thread meanwhile: as ever
                        let mut o: Option<String> = None;
                        let mut out = std::ptr::null();
                        let n = std::ptr::null();
                        std::mem::transmute::<P, FromFile>(*(a as *const P).add(ix::CREATE_SESSION))(n, n, &mut o as *mut _ as P, &mut out);
                    });
                });
            });
            make(ix::CREATE_SESSION_FROM_ARRAY); // the end-of-turn model, after
            assert_eq!(n, 2);
            let off = Some("50".to_string());
            assert_eq!(*SEEN.lock().unwrap(), vec![None, off.clone(), off, None, None]);
        }
    }
}
