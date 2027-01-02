//! Install KiCad (0.14's `kicad-install` on Settings > Editors: core/kicad_install and server/kicad's `KiCad.install`). The published Backplane
//! KiCad for this hub's OS and architecture, downloaded from its GitHub release, checked against the digest pinned here and the release's
//! SHA256SUMS, unpacked beside the hub's data (`<home>/kicad/<version>`, where `ipc::runtime` looks) and only then moved into place.
//! Nothing privileged ever runs: no sudo, no package manager, nothing outside that folder, so there is no password to ask for.
//! `kicad.install {consent:true}` runs it detached (its own process group, its output into `<home>/kicad/.install.log`, so a hub
//! restart neither kills it nor leaves it half-placed) and says how it goes in the info key `kicad.install` (Settings > Editors's row).
//! It refuses without the person's consent, while one runs, on a hub with no published package, and when KiCad is already found.
use crate::hub::Hub;
use serde_json::json;
use std::{path::{Path, PathBuf}, process::Stdio, sync::{atomic::{AtomicU32, AtomicU8, Ordering}, Arc, Mutex, OnceLock}};

/// Error sentinel returned internally when the person cancels a KiCad download or install.
pub const CANCELLED_ERR: &str = "Download cancelled";

const PHASE_RUNNING: u8 = 0;
const PHASE_COMMITTED: u8 = 1;
const PHASE_CANCELLED: u8 = 2;

/// Per-install cancellation handle with an atomic commit point:
/// - Before commit (`rename` into destination): `cancel()` transitions `Running -> Cancelled`, kills the downloader process group, and wakes async waits.
/// - At commit: `try_commit()` atomically transitions `Running -> Committed`; once committed, `cancel()` returns `false` so an already-installed runtime is never reported as cancelled.
#[derive(Default)]
pub struct CancelState {
    phase: AtomicU8,
    child_pid: AtomicU32,
    notify: tokio::sync::Notify,
}
impl CancelState {
    pub fn new() -> Arc<Self> { Arc::new(Self::default()) }
    pub fn is_cancelled(&self) -> bool { self.phase.load(Ordering::SeqCst) == PHASE_CANCELLED }
    #[cfg(test)]
    pub fn is_committed(&self) -> bool { self.phase.load(Ordering::SeqCst) == PHASE_COMMITTED }
    /// Atomically commit the install right before renaming the staged runtime into place. Returns `false` if already cancelled.
    pub fn try_commit(&self) -> bool {
        self.phase.compare_exchange(PHASE_RUNNING, PHASE_COMMITTED, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }
    pub fn set_child(&self, pid: u32) {
        self.child_pid.store(pid, Ordering::SeqCst);
        if self.is_cancelled() { self.kill_child(); }
    }
    pub fn clear_child(&self) { self.child_pid.store(0, Ordering::SeqCst); }
    pub fn kill_child(&self) {
        let pid = self.child_pid.swap(0, Ordering::SeqCst);
        if pid != 0 { crate::plat::proc::kill_group(pid, crate::plat::proc::KILL); }
    }
    /// Request cancellation. Returns `false` if the install already passed its commit point; returns `true` if cancelled (or already cancelling).
    pub fn cancel(&self) -> bool {
        match self.phase.compare_exchange(PHASE_RUNNING, PHASE_CANCELLED, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) | Err(PHASE_CANCELLED) => {
                self.kill_child();
                self.notify.notify_waiters();
                true
            }
            Err(_) => false,
        }
    }
    pub async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() { return }
            notified.await;
        }
    }
}

struct ActiveInstall {
    version: String,
    state: Arc<CancelState>,
    done: Arc<tokio::sync::Notify>,
}
/// Single owner of install lifecycle (replaces a separate `RUNNING` atomic so registration, cancellation, terminal state publication, and reuse are serialized).
static ACTIVE: OnceLock<Mutex<Option<ActiveInstall>>> = OnceLock::new();
fn active_slot() -> &'static Mutex<Option<ActiveInstall>> { ACTIVE.get_or_init(|| Mutex::new(None)) }

/// Whether an automatic install or managed upgrade for `target_version` was suppressed by user cancellation (`onboard.kicad.auto`).
pub fn auto_suppressed(auto_setting: &str, target_version: &str) -> bool {
    let s = auto_setting.trim();
    s == "cancelled" || s.strip_prefix("cancelled:").is_some_and(|v| v.is_empty() || v == target_version)
}

#[derive(Debug, PartialEq)]
pub struct Package { pub platform: &'static str, pub version: &'static str, pub release: &'static str, pub asset: &'static str, pub sha256: &'static str, pub format: &'static str, pub cli: &'static str, pub size: u64,
    /// The runtime's manifest capabilities, where the pin says them (a feed pin, `pins.rs`); empty for a compiled pin, whose gates go by its version.
    pub caps: &'static [&'static str],
    /// The oldest OS it starts on where the pin says it (a feed pin's `min_os`); empty: the platform's (`os_floor`).
    pub min_os: &'static [u32] }
// Keep a compatible Apple silicon runtime for Macs below the current build's deployment target.
const MAC_15: Package = Package { platform: "darwin-arm64", version: "10.99.0-bp.13.6", release: "backplane-kicad-v10.99.0-bp.13.6", asset: "backplane-kicad-darwin-arm64-10.99.0-bp.13.6.tar.gz", sha256: "bf8ac75a6e009dbe9941397ab3188901c25b2f3c1e123f128ce1f381f3723808", format: "tar.gz", cli: "bin/kicad-cli", size: 1118273079, caps: &[], min_os: &[15, 0] };
// scripts/kicad-pin.py updates one line per platform. The signed feed can supply a newer compatible pin.
pub const LINUX: Package = Package { platform: "linux-x86_64", version: "10.99.0-bp.17.6", release: "backplane-kicad-v10.99.0-bp.17.6", asset: "backplane-kicad-linux-x86_64-10.99.0-bp.17.6.tar.gz", sha256: "8e08c2079edcc4016c0d3c16218c6b46b92a54abff7944449e8f5dfb8c97b589", format: "tar.gz", cli: "bin/kicad-cli", size: 1036201640, caps: &[], min_os: &[] };
// linux-aarch64 (#1871): no runtime with this asset is published yet. Until scripts/kicad-pin.py writes this line from one, its fields fail
// `check_package` and `pick` says none is published for this computer (NoPackage), as before.
pub const LINUX_ARM: Package = Package { platform: "linux-aarch64", version: "", release: "", asset: "", sha256: "PIN-ME", format: "tar.gz", cli: "bin/kicad-cli", size: 0, caps: &[], min_os: &[] };
pub const MAC: Package = Package { platform: "darwin-arm64", version: "10.99.0-bp.17.6", release: "backplane-kicad-v10.99.0-bp.17.6", asset: "backplane-kicad-darwin-arm64-10.99.0-bp.17.6.tar.gz", sha256: "150ff3816f9432aa939c57e1cccbe456b1889a8d1020195f1913d0d137af979f", format: "tar.gz", cli: "bin/kicad-cli", size: 1119693100, caps: &[], min_os: &[26, 0] };
pub const WINDOWS: Package = Package { platform: "windows-x86_64", version: "10.99.0-bp.17.6", release: "backplane-kicad-v10.99.0-bp.17.6", asset: "backplane-kicad-windows-x86_64-10.99.0-bp.17.6.zip", sha256: "ae61a016a76b846bf1580984e3abff180ec024ca25bfb096e4953dfee8776e88", format: "zip", cli: "bin/kicad-cli.exe", size: 877413553, caps: &[], min_os: &[] };
// Backplane-eCAD runtimes (10.99.0-bp.18.0+, now 18.8 from source 1e96350dc6). Kept beside the regular pins so new installs can choose either line via DEFAULT_BLOOD.
pub const LINUX_BLOOD: Package = Package { platform: "linux-x86_64", version: "10.99.0-bp.18.8", release: "backplane-kicad-v10.99.0-bp.18.8", asset: "backplane-kicad-linux-x86_64-10.99.0-bp.18.8.tar.gz", sha256: "89fc295b7412243b457d9957e7202ee135cb4bf7253b276ee4ec551265998f46", format: "tar.gz", cli: "bin/blood-kicad-cli", size: 858370941, caps: &[], min_os: &[] };
pub const MAC_BLOOD: Package = Package { platform: "darwin-arm64", version: "10.99.0-bp.18.8", release: "backplane-kicad-v10.99.0-bp.18.8", asset: "backplane-kicad-darwin-arm64-10.99.0-bp.18.8.tar.gz", sha256: "c6b6d3eae7b56d4c646c16c7e4e3a0851ff8e9e041087a7c360ea943325ceb90", format: "tar.gz", cli: "bin/blood-kicad-cli", size: 765404214, caps: &[], min_os: &[15, 0] };
pub const WINDOWS_BLOOD: Package = Package { platform: "windows-x86_64", version: "10.99.0-bp.18.8", release: "backplane-kicad-v10.99.0-bp.18.8", asset: "backplane-kicad-windows-x86_64-10.99.0-bp.18.8.zip", sha256: "3a731cd02937cf01e9851ee3cad2fdb9e4bc9cc08eb19a58566262daa1e8e39d", format: "zip", cli: "bin/blood-kicad-cli.exe", size: 799241570, caps: &[], min_os: &[] };
/// Whether Settings > Labs offers to download and install experimental Backplane-eCAD (18.0+) and `kicad.install` accepts it.
/// False stops new downloads of it; whoever has it keeps it.
/// "Use Backplane-eCAD" and "Go back" depend only on what is on disk.
pub const OFFER_BLOOD: bool = true;
/// Whether a new install gets Backplane-eCAD (18.0+) by default; false keeps regular KiCad (17.x) for new installs while Backplane-eCAD stays opt-in under Settings > Labs.
pub const DEFAULT_BLOOD: bool = false;
const _: () = assert!(!DEFAULT_BLOOD || OFFER_BLOOD, "DEFAULT_BLOOD requires OFFER_BLOOD");
/// A package's download in words: "about 1.1 GB", "about 980 MB"; "about 1 GB" while its size is not known (a placeholder pin).
pub fn size_words(p: &Package) -> String {
    let mb = p.size >> 20;
    if mb == 0 { "about 1 GB".into() } else if mb >= 1000 { format!("about {:.1} GB", p.size as f64 / (1u64 << 30) as f64) } else { format!("about {mb} MB") }
}
/// Where regular Backplane KiCad releases are (said in the consent note, and the fetch's download base).
pub const FROM: &str = "github.com/BackplaneWorks/Backplane_KiCad";
/// Where experimental Backplane-eCAD releases are (said in the Labs consent note, and the fetch's download base).
pub const BLOOD_FROM: &str = "github.com/BackplaneWorks/Backplane-eCAD";
/// The release repository for `p`: `BLOOD_FROM` for Backplane-eCAD packages, `FROM` for regular Backplane KiCad.
pub fn from_for(p: &Package) -> &'static str { if is_blood_package(p) { BLOOD_FROM } else { FROM } }

/// Install.pick: the package for an OS and architecture (Rust's names or uname's), None where none is published.
pub fn pick(os: &str, arch: &str) -> Option<&'static Package> {
    pick_on(os, arch, &os_version())
}
fn pick_on(os: &str, arch: &str, have: &str) -> Option<&'static Package> {
    pick_on_for(os, arch, have, DEFAULT_BLOOD)
}
pub fn pick_on_for(os: &str, arch: &str, have: &str, blood: bool) -> Option<&'static Package> {
    let os = os.to_lowercase(); let arch = arch.to_lowercase();
    let os = if ["cygwin_nt-", "mingw64_nt-", "msys_nt-"].iter().any(|p| os.starts_with(p)) || os == "windows_nt" || os == "win32" { "windows".to_string() } else if os == "macos" { "darwin".into() } else { os };
    let arch = match arch.as_str() { "amd64" | "x64" => "x86_64", "aarch64" => "arm64", a => a };
    if blood {
        return match (os.as_str(), arch) {
            ("linux", "x86_64") => Some(&LINUX_BLOOD),
            ("darwin", "arm64") => Some(&MAC_BLOOD),
            ("windows", "x86_64") => Some(&WINDOWS_BLOOD),
            _ => None,
        };
    }
    match (os.as_str(), arch) {
        ("linux", "x86_64") => Some(&LINUX),
        // a placeholder pin is never offered (`LINUX_ARM`)
        ("linux", "arm64") if check_package(&LINUX_ARM).is_ok() => Some(&LINUX_ARM),
        ("darwin", "arm64") if too_old(&MAC, have).is_some() => Some(&MAC_15),
        ("darwin", "arm64") => Some(&MAC),
        ("windows", "x86_64") => Some(&WINDOWS),
        _ => None,
    }
}
/// This hub's regular KiCad package (with any regular feed pin applied), regardless of `DEFAULT_BLOOD`.
pub fn regular_package() -> Option<&'static Package> {
    pick_on_for(std::env::consts::OS, std::env::consts::ARCH, &os_version(), false)
        .map(|c| super::pins::taken(c).unwrap_or(c))
        .filter(|p| too_old(p, &os_version()).is_none())
}
/// This hub's Blood package (with any Blood feed pin applied), None where none is published or this OS is below its floor.
pub fn blood_package() -> Option<&'static Package> {
    pick_on_for(std::env::consts::OS, std::env::consts::ARCH, &os_version(), true)
        .map(|c| super::pins::taken(c).unwrap_or(c))
        .filter(|p| too_old(p, &os_version()).is_none())
}
/// What Backplane-eCAD does not have, or needs, compared with regular Backplane KiCad.
pub const BLOOD_LOSSES: &str = "Rare design rule findings and some shoved tracks can still differ from KiCad's, so check fabrication files against regular KiCad.";
/// Upfront file-format note for Backplane KiCad (10.99 dev format vs stock KiCad 10.0).
pub const KICAD_FORMAT_NOTE: &str = "Backplane KiCad saves KiCad 10.99 files; use Export project for KiCad 10… to open a copy in stock KiCad 10.";
/// This hub's package (the hub's own OS, never a connecting client's); None where none is published or this OS is older than the package's
/// floor (`too_old`): a runtime that would not start is never installed.
/// The pin is the signed feed's when it has taken a newer one for this platform (`pins::taken`), else the compiled one.
pub fn package() -> Option<&'static Package> { here().filter(|p| too_old(p, &os_version()).is_none()) }
/// This hub's pin, whatever its OS version: the feed's newer one, else the compiled one.
pub fn here() -> Option<&'static Package> { pick(std::env::consts::OS, std::env::consts::ARCH).map(|c| super::pins::taken(c).unwrap_or(c)) }
/// Older Mac pins without an explicit deployment target require macOS 15.
pub fn os_floor(p: &Package) -> Option<(&'static str, &'static [u32])> {
    match p.platform { "darwin-arm64" => Some(("macOS", if p.min_os.is_empty() { &[15, 0] } else { p.min_os })), _ => None }
}
/// Why `p` cannot run on an OS of version `have` ("15.1", "14.7.2"), None when it can or `have` is not known (never refused on a guess).
pub fn too_old(p: &Package, have: &str) -> Option<String> { let (name, floor) = os_floor(p)?; below(name, floor, have) }
/// Why an OS called `name` of version `have` is under `floor`, None when it is not or `have` is not known.
pub fn below(name: &str, floor: &[u32], have: &str) -> Option<String> {
    let v: Vec<u32> = have.trim().split('.').map(|x| x.parse().ok()).collect::<Option<_>>().filter(|v: &Vec<u32>| !v.is_empty())?;
    let n = floor.len().max(v.len()); let pad = |a: &[u32]| (0..n).map(|i| a.get(i).copied().unwrap_or(0)).collect::<Vec<_>>();
    let mut f = floor.to_vec(); while f.len() > 1 && f.last() == Some(&0) { f.pop(); } // 15.0 is said "15"
    let f = f.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
    (pad(&v) < pad(floor)).then(|| format!("Backplane KiCad needs {name} {f} or later; this computer has {name} {}", have.trim()))
}
/// This hub's OS version where a package has a floor: macOS's product version (sysctl kern.osproductversion, no subprocess); "" elsewhere.
pub fn os_version() -> String {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; 64]; let mut len = buf.len();
        let ok = unsafe { libc::sysctlbyname(c"kern.osproductversion".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) } == 0;
        if ok { return String::from_utf8_lossy(&buf[..len]).trim_end_matches('\0').trim().to_string() }
    }
    String::new()
}
/// What to say when this hub has no package: the OS floor it is under, or that none is published for it.
pub fn none_here() -> String {
    here().and_then(|p| too_old(p, &os_version()))
        .unwrap_or_else(|| format!("No Backplane KiCad is published for this computer ({})", this_computer()))
}
/// Where installs go: the folder `ipc::runtime` searches newest first. Windows: `BACKPLANE_PREFIX\kicad` (or the active guarded install's
/// `<builds>\kicad`, else `%LOCALAPPDATA%\Backplane\kicad`), because the hub's home is in the roaming profile and a runtime of several
/// gigabytes does not belong there; everywhere else `<home>/kicad`.
pub fn parent(home: &Path) -> PathBuf {
    #[cfg(test)]
    let env = |k: &str| {
        if k == "BACKPLANE_BUILDS" { return None }
        let val = crate::plat::dirs::process_env(k)?;
        // a test never reads or writes the machine's own %LOCALAPPDATA% or BACKPLANE_PREFIX: only one the test made
        // (under the tests' scratch, `real_hub`) counts, else beside its temp home (Nov 19: onboard's kept-download test
        // left a fake 3 MB download in the runner's real folder, and the next test's failed install read as a paused one;
        // on a developer's Windows it would have been continued by a real install)
        let b = crate::plat::tmp::base();
        let p = Path::new(&val);
        if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) { return None }
        let b_canon = crate::plat::fs::canonicalize(&b).unwrap_or_else(|_| b.clone());
        if !p.starts_with(&b) && !p.starts_with(&b_canon) { return None }
        let mut anc = p;
        while !anc.exists() { anc = anc.parent()?; }
        if !crate::plat::fs::canonicalize(anc).is_ok_and(|c| c.starts_with(&b_canon)) { return None }
        Some(val)
    };
    #[cfg(not(test))]
    let env = crate::plat::dirs::process_env;
    let builds = (!cfg!(test)).then(|| crate::plat::dirs::process_env("BACKPLANE_BUILDS")).flatten();
    managed_parent_in(cfg!(windows), &env, builds.as_deref(), home)
}
pub fn managed_parent_in(windows: bool, env: crate::plat::dirs::Env, builds: Option<&str>, home: &Path) -> PathBuf {
    if windows {
        if let Some(root) = crate::plat::dirs::win_local_root_in(env, builds) {
            return PathBuf::from(root).join("kicad");
        }
    }
    home.join("kicad")
}
/// How many times its archive a runtime takes unpacked, for the free-space check before an install (no pin says its unpacked size; the
/// pin format is not changed for it). Measured on bp.18.0 Linux (5.18×: 807.5 MB archive -> 4.19 GB unpacked with full share/kicad + 3dmodels)
/// and bp.13.3 packages (macOS 4.11×, Linux 4.66×, Windows 4.73×): the largest, rounded up, for every platform.
pub const UNPACK_X: u64 = 6;
/// The bytes an install of `p` needs free where it goes, with `partial` bytes of its download already there: the rest of the download,
/// the runtime unpacked (`UNPACK_X` times the archive; the archive stays until the runtime is in place), and a tenth more. None for a pin
/// whose size is not known (a placeholder): no check. Pure.
pub fn need_bytes(p: &Package, partial: u64) -> Option<u64> {
    if p.size == 0 { return None }
    let n = p.size.saturating_sub(partial).saturating_add(p.size.saturating_mul(UNPACK_X));
    Some(n.saturating_add(n / 10))
}
/// Gigabytes in words for the space refusal: "6.3 GB" (decimal, as the disk tools and Finder say them).
pub fn gb_words(b: u64) -> String { format!("{:.1} GB", b as f64 / 1e9) }
/// Why an install is refused for space, before anything downloads: None when `free` is enough, or not known (an install that may fit is
/// not refused for a number the system would not give). Pure.
pub fn space_refusal(need: Option<u64>, free: Option<u64>, folder: &str) -> Option<String> {
    match (need, free) {
        (Some(n), Some(f)) if f < n => Some(format!("Not enough free space for KiCad: it needs about {} in {folder}, and {} is free", gb_words(n), gb_words(f))),
        _ => None,
    }
}
/// The free bytes on the disk that holds `dir` (its nearest existing folder: the install's folder is made by the install). None when the
/// system does not say.
pub fn free_bytes(dir: &Path) -> Option<u64> {
    let mut at = dir;
    while !at.exists() { at = at.parent()?; }
    #[cfg(unix)] {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(at.as_os_str().as_bytes()).ok()?; let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 { return None }
        Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
    }
    #[cfg(windows)] {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = at.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free: u64 = 0;
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        if ok == 0 { None } else { Some(free) }
    }
    #[cfg(not(any(unix, windows)))] { let _ = at; None }
}
/// The install's folder as the person reads it in the offer: the home folder as `~` where there is one (Linux, macOS), the full path on
/// Windows (`<BACKPLANE_PREFIX>\kicad` or `%LOCALAPPDATA%\Backplane\kicad`). Pure.
pub fn folder_words(folder: &Path, user_home: Option<&Path>, windows: bool) -> String {
    let f = folder.to_string_lossy().to_string();
    if windows { return f }
    match user_home.and_then(|h| folder.strip_prefix(h).ok()) { Some(rest) if rest.as_os_str().is_empty() => "~".into(), Some(rest) => format!("~/{}", rest.to_string_lossy()), None => f }
}
/// The offer at Edit when no KiCad is found (`status` "missing"): published in `kicad.update` as {missing, to, size, mb, folder, admin} (no `offer`: not an update)
/// for a package this computer has, or {missing, nopackage, words} when none is published for it; None when KiCad is not missing. The
/// client shows it only after the person's Edit press (kicad_update.rs); only its Install press installs. `admin` is false on every platform: the
/// install goes into Backplane's own folder (`managed_parent_in`: `BACKPLANE_PREFIX` / `%LOCALAPPDATA%\Backplane` on Windows, the hub's home elsewhere). Pure.
pub fn missing_offer(p: Option<&Package>, status: &str, folder: &str) -> Option<serde_json::Value> {
    if status != "missing" { return None }
    Some(match p {
        Some(p) => json!({"missing": true, "to": p.version, "size": size_words(p), "mb": p.size >> 20, "folder": folder, "admin": false}),
        None => json!({"missing": true, "nopackage": true, "words": none_here()}),
    })
}
/// This computer in words, for "none is published for …".
pub fn this_computer() -> String { format!("{} {}", std::env::consts::OS, std::env::consts::ARCH) }

// ---- The fetch in Rust (Linux and macOS; Windows next): with no shell. The system's own downloader (curl, else wget;
// %SystemRoot%\System32\curl.exe on Windows) and tar are the only programs started, through proc.rs; the digest, the SHA256SUMS line, the
// archive's member names, links and the runtime's manifest are checked here. A lock folder with the hub's pid; a lock whose holder is gone (a hub
// restarted mid-install) is taken over, its stage removed. Nothing is ever unpacked over an existing runtime; the last step is one rename.

/// The downloader the fetch uses.
#[derive(Debug, Clone, PartialEq)]
pub enum Getter { Curl(PathBuf), Wget(PathBuf) }
/// The programs the fetch starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Tools { pub get: Getter, pub tar: PathBuf }
/// Where the fetch finds its programs: Windows' own System32 curl.exe (Windows 10 1803 and later; its zip is unpacked in-process), elsewhere the
/// first curl (else wget) and tar on `path` (the hub's PATH). Err says what is missing.
pub fn tools_in(windows: bool, system_root: Option<&Path>, path: &[PathBuf]) -> Result<Tools, String> {
    if windows {
        let s = system_root.map(|r| r.join("System32")).ok_or("SystemRoot is not set")?;
        let (curl, tar) = (s.join("curl.exe"), s.join("tar.exe")); // tar: never started for a zip
        if !curl.is_file() { return Err(format!("Windows' own curl.exe was not found in {}", s.display())) }
        return Ok(Tools { get: Getter::Curl(curl), tar })
    }
    let find = |n: &str| path.iter().map(|d| d.join(n)).find(|f| f.is_file());
    let get = find("curl").map(Getter::Curl).or_else(|| find("wget").map(Getter::Wget)).ok_or("curl or wget is needed to download KiCad, and neither was found")?;
    let tar = find("tar").ok_or("tar is needed to unpack KiCad and was not found")?;
    Ok(Tools { get, tar })
}
pub fn tools() -> Result<Tools, String> {
    let path: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).filter(|d| !d.as_os_str().is_empty()).collect();
    tools_in(cfg!(windows), std::env::var_os("SystemRoot").map(PathBuf::from).as_deref(), &path)
}
/// The arguments for one download of `url` into `to`, resuming what a cut earlier try left there and retrying cut connections itself.
/// A connection that stays open with nothing coming (the network went away under it) ends after 30 s under 1 KB/s and is tried again; without
/// that the row said "Downloading" at 0 B/s for as long as the hub ran and Install was refused as already running (0.16.0 release check).
pub fn get_args(g: &Getter, url: &str, to: &Path) -> Vec<String> {
    let to = to.to_string_lossy().into_owned();
    match g {
        Getter::Curl(_) => ["--proto", "=https", "--tlsv1.2", "-fsSL", "--connect-timeout", "30", "--speed-limit", "1024", "--speed-time", "30", "--retry", "2", "--retry-delay", "2", "--retry-connrefused", "-C", "-", "-o", &to, url].iter().map(|s| s.to_string()).collect(),
        Getter::Wget(_) => ["-q", "--https-only", "-c", "--tries=3", "--waitretry=2", "--connect-timeout=30", "--read-timeout=30", "-O", &to, url].iter().map(|s| s.to_string()).collect(),
    }
}
/// The package's fields, checked (they come only from the catalog, but a pin is a one-line change and is checked here too).
/// A feed pin's fields are checked here before it is taken (`pins::parse`), the same check.
pub fn check_package(p: &Package) -> Result<(), String> { check_fields(p.platform, p.version, p.release, p.asset, p.sha256, p.format) }
pub fn check_fields(platform: &str, version: &str, release: &str, asset: &str, sha256: &str, format: &str) -> Result<(), String> {
    if version.is_empty() || version.len() > 64 || !version.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') { return Err("Invalid runtime version".into()) }
    if release != format!("backplane-kicad-v{version}") { return Err("Invalid runtime release".into()) }
    if asset != format!("backplane-kicad-{platform}-{version}.{format}") { return Err("Invalid runtime archive".into()) }
    if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) { return Err("Invalid pinned digest".into()) }
    if !matches!((platform, format), ("linux-x86_64" | "linux-aarch64" | "darwin-arm64", "tar.gz") | ("windows-x86_64", "zip")) { return Err("No published Backplane KiCad package for this hub platform".into()) }
    Ok(())
}
/// The digest SHA256SUMS lists for `asset` ("<hex>  <name>", the name maybe after `*` or `./`).
pub fn sum_for(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|l| { let mut it = l.split_whitespace(); let (h, f) = (it.next()?, it.next()?); let f = f.trim_start_matches('*').trim_start_matches("./"); (f == asset).then(|| h.to_ascii_lowercase()) })
}
/// Every member of the archive under `root`, none climbing out (`..`, an absolute path, a drive, a backslash path).
/// `windows`: names are also refused with a colon (a drive, or an alternate data stream there) or a backslash; elsewhere a colon is an
/// ordinary character (Linux's runtime carries Debian's license folders, `licenses/debian/libc6:amd64`, and refusing them stopped every
/// install in the bare gate's rerun 6).
pub fn members_ok(list: &str, root: &str, windows: bool) -> Result<(), String> {
    let mut n = 0;
    for m in list.lines().map(str::trim_end).filter(|m| !m.is_empty()) {
        let m = m.strip_prefix("./").unwrap_or(m);
        if m.starts_with('/') || (windows && (m.contains('\\') || m.contains(':'))) || m.split('/').any(|c| c == ".." || c == ".") { return Err("Unsafe runtime archive path".into()) }
        if m.trim_end_matches('/') != root && !m.starts_with(&format!("{root}/")) { return Err("Unexpected runtime archive root".into()) }
        n += 1;
    }
    if n == 0 { Err("The KiCad archive is empty".into()) } else { Ok(()) }
}
/// Every link under `dir` points inside `inside` (a link out of the runtime would let a later write land elsewhere).
pub fn links_inside(dir: &Path, inside: &Path) -> Result<(), String> {
    let inside = inside.canonicalize().map_err(|e| e.to_string())?;
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| e.to_string())?.flatten() {
            let (p, t) = (e.path(), e.file_type().map_err(|e| e.to_string())?);
            if t.is_symlink() {
                let target = std::fs::read_link(&p).map_err(|e| e.to_string())?;
                // the link's target as a path, resolved lexically from the link's folder (it need not exist)
                let mut at = if target.is_absolute() { PathBuf::new() } else { d.canonicalize().map_err(|e| e.to_string())? };
                for c in target.components() { match c { std::path::Component::ParentDir => { at.pop(); } std::path::Component::CurDir => {} c => at.push(c) } }
                if !at.starts_with(&inside) { return Err(format!("Unsafe link in the KiCad archive: {}", p.strip_prefix(dir).unwrap_or(&p).display())) }
            } else if t.is_dir() { todo.push(p) }
        }
    }
    Ok(())
}
/// The most a KiCad zip may unpack to (the Windows runtime is about 3 GB unpacked): a bound on a zip bomb, checked before anything is written.
pub const UNZIP_CAP: u64 = 12 << 30;
/// A name Windows will not make as asked: a device (CON, PRN, AUX, NUL, COM1-9, LPT1-9, with any extension: "nul.txt" is NUL too), or one
/// ending in a dot or a space (Windows drops them, so it would land on another name).
pub fn windows_reserved(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let dev = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && ["\u{b9}", "\u{b2}", "\u{b3}"].iter().any(|d| stem[3..] == **d));
    dev || component.ends_with('.') || component.ends_with(' ')
}
/// A zip's member names (a backslash read as `/`, any trailing `/` dropped) checked for Windows: no reserved component, and no two paths
/// (a member or a folder one implies) that differ only in case (on Windows one would land on the other).
pub fn names_ok_for_windows(names: &[String]) -> Result<(), String> {
    let mut seen: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for n in names {
        let n = n.strip_prefix("./").unwrap_or(n).trim_end_matches('/');
        let parts: Vec<&str> = n.split('/').filter(|c| !c.is_empty()).collect();
        if let Some(c) = parts.iter().find(|c| windows_reserved(c)) { return Err(format!("A name Windows reserves in the KiCad archive: {c} (in {n})")) }
        for k in 1..=parts.len() {
            let path = parts[..k].join("/");
            match seen.insert(path.to_lowercase(), path.clone()) { Some(was) if was != path => return Err(format!("Two names in the KiCad archive differ only in case: {was} and {path}")), _ => {} }
        }
    }
    Ok(())
}
/// A zip archive unpacked in-process into `into` (Windows' package; no tar or PowerShell): every member under `root` and none climbing out
/// (`members_ok`, with a Windows backslash read as a separator), no name Windows reserves or two differing only in case, no links, at most
/// `UNZIP_CAP` bytes in all (declared sizes summed first; each file then read no further than its declared size), each file written new
/// and its CRC checked as it is read.
pub fn unzip(zip: &Path, root: &str, into: &Path) -> Result<(), String> { unzip_capped(zip, root, into, UNZIP_CAP) }
pub fn unzip_capped(zip: &Path, root: &str, into: &Path, cap: u64) -> Result<(), String> {
    unzip_capped_cancel(zip, root, into, cap, None)
}
fn unzip_capped_cancel(zip: &Path, root: &str, into: &Path, cap: u64, cancel: Option<&CancelState>) -> Result<(), String> {
    let f = std::fs::File::open(zip).map_err(|e| format!("Could not read the KiCad archive: {e}"))?;
    let mut a = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("Could not read the KiCad archive: {e}"))?;
    let names: Vec<String> = (0..a.len()).map(|i| a.name_for_index(i).unwrap_or("").replace('\\', "/")).collect();
    members_ok(&names.join("\n"), root, true)?;
    names_ok_for_windows(&names)?;
    let mut total = 0u64;
    for i in 0..a.len() { total = total.saturating_add(a.by_index_raw(i).map_err(|e| format!("Could not read the KiCad archive: {e}"))?.size()); }
    if total > cap { return Err(format!("The KiCad archive would unpack to {} MB, more than the {} MB allowed", total >> 20, cap >> 20)) }
    for (i, n) in names.iter().enumerate() {
        if cancel.is_some_and(CancelState::is_cancelled) { return Err(CANCELLED_ERR.into()) }
        let mut e = a.by_index(i).map_err(|e| format!("Could not read the KiCad archive: {e}"))?;
        if e.is_symlink() { return Err(format!("Unsafe link in the KiCad archive: {n}")) }
        let to = n.strip_prefix("./").unwrap_or(n).split('/').filter(|c| !c.is_empty()).fold(into.to_path_buf(), |p, c| p.join(c));
        if e.is_dir() || n.ends_with('/') { std::fs::create_dir_all(&to).map_err(|e| format!("Could not unpack KiCad: {e}"))?; continue }
        if let Some(d) = to.parent() { std::fs::create_dir_all(d).map_err(|e| format!("Could not unpack KiCad: {e}"))?; }
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&to).map_err(|e| format!("Could not unpack KiCad ({n}): {e}"))?;
        let size = e.size();
        let wrote = std::io::copy(&mut std::io::Read::take(&mut e, size + 1), &mut out).map_err(|e| format!("Could not unpack KiCad ({n}): {e}"))?;
        if wrote != size { return Err(format!("Could not unpack KiCad ({n}): {wrote} bytes where the archive says {size}")) }
        #[cfg(unix)] if let Some(m) = e.unix_mode() { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(m & 0o755)); }
    }
    Ok(())
}
/// The runtime's manifest says this version and platform.
pub fn manifest_ok(text: &str, p: &Package) -> Result<(), String> {
    let m: serde_json::Value = serde_json::from_str(text).map_err(|_| "KiCad manifest is not JSON".to_string())?;
    if m["version"] != p.version { return Err("KiCad manifest version mismatch".into()) }
    if m["platform"] != p.platform { return Err("KiCad manifest platform mismatch".into()) }
    Ok(())
}
// Older manifests predate the bundled solver. When a package advertises it,
// check the files used by both IPC and the editor before replacing the runtime.
fn check_spice(runtime: &Path, manifest: &str, ext: &str) -> Result<(), String> {
    let m: serde_json::Value = serde_json::from_str(manifest).map_err(|e| e.to_string())?;
    let Some(entry) = m.get("ngspice") else { return Ok(()) };
    let solver = if ext.is_empty() { "bin/ngspice" } else { "bin/ngspice_con.exe" };
    if entry.as_str() != Some(solver) { return Err("Invalid ngspice path".into()) }
    let check = |name: &str| {
        if !std::fs::metadata(runtime.join(name)).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return Err(format!("Backplane-eCAD is missing {name}"))
        }
        Ok(())
    };
    check(solver)?;
    check("share/backplane/spice/spinit")?;
    for model in ["analog", "digital", "spice2poly", "table", "tlines", "xtradev", "xtraevt"] {
        check(&format!("lib/ngspice/{model}.cm"))?;
    }
    #[cfg(unix)]
    if ext.is_empty() {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(runtime.join(solver)).map_or(0, |m| m.permissions().mode()) & 0o111 == 0 {
            return Err("The ngspice program is not executable".into())
        }
    }
    Ok(())
}
pub(crate) fn sha256_file(f: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new(); let mut r = std::fs::File::open(f).map_err(|e| e.to_string())?; let mut b = vec![0u8; 1 << 20];
    loop { let n = std::io::Read::read(&mut r, &mut b).map_err(|e| e.to_string())?; if n == 0 { break } h.update(&b[..n]) }
    Ok(hex::encode(h.finalize()))
}
/// Spawn `c`, again for a moment while exec says "Text file busy": a program written a moment ago (a test's stand-in curl, an installer
/// just fetched) is still open for writing in a child another thread forked meanwhile, which holds the descriptor until its own exec. It
/// passes in milliseconds (at most 40 x 25 ms here). Unanswered, `length` read no size (the full hub suite, Nov 20: "already downloaded"
/// not said) and `tool` said "could not start".
async fn spawn_busy(c: &mut tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    let mut tries = 0;
    loop {
        match c.spawn() {
            Err(e) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) && tries < 40 => { tries += 1; tokio::time::sleep(std::time::Duration::from_millis(25)).await }
            r => return r,
        }
    }
}
/// One program to its end (through proc.rs, in its own group, its output into the log); Err with its last line when it fails.
pub(crate) async fn tool(prog: &Path, args: &[String], log: &Path, tick: impl FnMut()) -> Result<String, String> {
    tool_with_cancel(prog, args, log, tick, None).await
}
async fn tool_with_cancel(prog: &Path, args: &[String], log: &Path, mut tick: impl FnMut(), cancel: Option<&CancelState>) -> Result<String, String> {
    if cancel.is_some_and(CancelState::is_cancelled) { return Err(CANCELLED_ERR.into()) }
    let out = std::fs::OpenOptions::new().create(true).append(true).open(log).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Net, prog);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::from(err));
    crate::plat::proc::own_group_tokio(&mut c);
    let from = std::fs::metadata(log).map_or(0, |m| m.len());
    let mut child = spawn_busy(&mut c).await.map_err(|e| format!("could not start {}: {e}", prog.display()))?;
    if let Some(pid) = child.id() {
        crate::plat::proc::adopt(pid, false);
        if let Some(cs) = cancel { cs.set_child(pid); }
    }
    let mut so = child.stdout.take();
    let read = tokio::spawn(async move { let mut s = String::new(); if let Some(o) = so.as_mut() { let _ = tokio::io::AsyncReadExt::read_to_string(o, &mut s).await; } s });
    let status = loop {
        if let Some(cs) = cancel {
            tokio::select! {
                biased;
                _ = cs.wait() => {
                    cs.kill_child();
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    cs.clear_child();
                    read.abort();
                    return Err(CANCELLED_ERR.into())
                }
                r = tokio::time::timeout(std::time::Duration::from_secs(1), child.wait()) => match r {
                    Ok(r) => break r.map_err(|e| e.to_string())?,
                    Err(_) => tick(),
                }
            }
        } else {
            match tokio::time::timeout(std::time::Duration::from_secs(1), child.wait()).await {
                Ok(r) => break r.map_err(|e| e.to_string())?,
                Err(_) => tick(),
            }
        }
    };
    // Keep group ownership through stdout collection so a descendant retaining the pipe is still killed on cancel.
    let text = if let Some(cs) = cancel {
        let mut read = read;
        tokio::select! {
            biased;
            _ = cs.wait() => {
                cs.kill_child();
                cs.clear_child();
                read.abort();
                return Err(CANCELLED_ERR.into())
            }
            r = &mut read => {
                cs.clear_child();
                r.unwrap_or_default()
            }
        }
    } else {
        read.await.unwrap_or_default()
    };
    if cancel.is_some_and(CancelState::is_cancelled) {
        return Err(CANCELLED_ERR.into())
    }
    drop(out);
    if status.success() { return Ok(text) }
    // what it said itself (not an earlier step's line), else what its exit code means
    let said = std::fs::read(log).ok().map(|b| String::from_utf8_lossy(b.get(from as usize..).unwrap_or(&[])).into_owned()).unwrap_or_default();
    let said = last_line(&said);
    let name = prog.file_stem().map_or(String::new(), |n| n.to_string_lossy().to_lowercase());
    Err(if !said.is_empty() { said } else { exit_words(&name, status.code()) })
}
/// A downloader's exit code in the person's words (curl's and wget's documented codes), for one that stopped without a word.
pub fn exit_words(prog: &str, code: Option<i32>) -> String {
    let w = match (prog, code) {
        ("curl", Some(6)) => "no internet connection: the address did not resolve",
        ("curl", Some(7)) => "could not connect to the server",
        ("curl", Some(18)) => "the connection ended before the file was whole",
        ("curl", Some(22)) => "the server refused the file",
        ("curl", Some(28)) => "the connection timed out",
        ("curl", Some(35 | 60)) => "the secure connection could not be made (check the computer's clock and any proxy)",
        ("curl", Some(23)) => "the disk refused the download (is it full?)",
        ("curl", Some(56)) => "the connection was cut",
        ("wget", Some(3)) => "the disk refused the download (is it full?)",
        ("wget", Some(4)) => "the network failed",
        ("wget", Some(5)) => "the secure connection could not be made (check the computer's clock and any proxy)",
        ("wget", Some(8)) => "the server refused the file",
        _ => "",
    };
    if w.is_empty() { format!("{prog} stopped ({})", code.map_or("killed".into(), |c| format!("exit {c}"))) } else { w.to_string() }
}
/// A download's progress: bytes so far, the whole (0: not known yet), bytes a second and seconds left (0: not known).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bytes { pub done: u64, pub total: u64, pub rate: u64, pub eta: u64 }
impl Bytes {
    /// What setup says: "312 of 971 MB, about 40 s left"; "312 MB so far" while the whole is not known.
    pub fn words(&self) -> String {
        let mb = |b: u64| (b + (1 << 19)) >> 20;
        if self.total == 0 { return format!("{} MB so far", mb(self.done)) }
        let left = match self.eta { 0 => String::new(), s if s < 60 => format!(", about {} s left", ((s + 4) / 5 * 5).max(5)), s => format!(", about {} min left", (s + 30) / 60) };
        format!("{} of {} MB{left}", mb(self.done).min(mb(self.total)), mb(self.total))
    }
    /// The share done, 0 to 1 (0 while the whole is not known).
    pub fn share(&self) -> f64 { if self.total == 0 { 0. } else { (self.done as f64 / self.total as f64).min(1.) } }
}
/// Rate and time left from the last few seconds' samples (a moving window, so a stall shows quickly and a burst does not promise too much).
#[derive(Default)]
pub(crate) struct Meter { samples: std::collections::VecDeque<(std::time::Instant, u64)> }
impl Meter {
    pub(crate) fn at(&mut self, now: std::time::Instant, done: u64, total: u64) -> Bytes {
        self.samples.push_back((now, done));
        while self.samples.len() > 2 && now.duration_since(self.samples[0].0).as_secs_f64() > 6. { self.samples.pop_front(); }
        let (t0, d0) = self.samples[0]; let dt = now.duration_since(t0).as_secs_f64();
        let rate = if dt >= 0.9 { (done.saturating_sub(d0) as f64 / dt) as u64 } else { 0 };
        let eta = if rate > 0 && total > done { (total - done).div_ceil(rate) } else { 0 };
        Bytes { done, total, rate, eta }
    }
}
/// Where a download is kept until it is installed: it survives a failure and a hub restart, and the next try continues it (`curl -C -`,
/// `wget -c`). A wrong digest removes it.
pub fn partial(parent: &Path, p: &Package) -> PathBuf { parent.join(".partial").join(p.asset) }
/// The size of `url` from its headers (a HEAD through the same downloader, redirects followed: the last Content-Length); 0 when not said.
async fn length_with_cancel(g: &Getter, url: &str, cancel: Option<&CancelState>) -> u64 {
    if cancel.is_some_and(CancelState::is_cancelled) { return 0 }
    let (prog, args): (&Path, Vec<&str>) = match g { Getter::Curl(x) => (x, vec!["--proto", "=https", "--tlsv1.2", "-fsSIL", "--max-time", "20", url]), Getter::Wget(x) => (x, vec!["--spider", "-S", "--https-only", "--timeout=20", "--tries=1", url]) };
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Net, prog); c.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::plat::proc::own_group_tokio(&mut c);
    c.kill_on_drop(true);
    let Ok(child) = spawn_busy(&mut c).await else { return 0 };
    if let Some(pid) = child.id() {
        crate::plat::proc::adopt(pid, false);
        if let Some(cs) = cancel { cs.set_child(pid); }
    }
    let out = if let Some(cs) = cancel {
        tokio::select! {
            biased;
            _ = cs.wait() => { cs.kill_child(); None }
            r = tokio::time::timeout(std::time::Duration::from_secs(25), child.wait_with_output()) => r.ok().and_then(Result::ok),
        }
    } else {
        tokio::time::timeout(std::time::Duration::from_secs(25), child.wait_with_output()).await.ok().and_then(Result::ok)
    };
    if let Some(cs) = cancel { cs.clear_child(); }
    let Some(o) = out else { return 0 };
    content_length(&format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}
/// The last Content-Length in a run of response headers (after redirects, the file's own).
pub fn content_length(headers: &str) -> u64 {
    headers.lines().filter_map(|l| { let l = l.trim(); let (k, v) = l.split_once(':')?; k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<u64>().ok()).flatten() }).last().unwrap_or(0)
}
/// The lock folder: `<parent>/.install-<version>.lock` holding the hub's pid. Dropping it removes the stage and the lock.
struct Held { lock: PathBuf, stage: Option<PathBuf> }
impl Drop for Held { fn drop(&mut self) { if let Some(s) = &self.stage { let _ = std::fs::remove_dir_all(s); } let _ = std::fs::remove_dir_all(&self.lock); } }
fn take_lock(parent: &Path, version: &str) -> Result<Held, String> {
    let lock = parent.join(format!(".install-{version}.lock"));
    for _ in 0..2 {
        match std::fs::create_dir(&lock) {
            Ok(()) => { let _ = std::fs::write(lock.join("pid"), std::process::id().to_string()); return Ok(Held { lock, stage: None }) }
            Err(_) => {
                // a holder that is gone (a hub restarted mid-install, or 0.14's script) leaves its lock: take it over with its stage
                let owner = || std::fs::read_to_string(lock.join("pid")).ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0);
                let dead = || match owner() {
                    0 => crate::files::exclusive::older(&lock, std::time::Duration::from_secs(3600)),
                    pid => !crate::plat::proc::alive(pid),
                };
                // Locks are per version. A second hub can be unpacking another version here.
                let stages = || {
                    let pid = owner();
                    if pid == 0 || crate::plat::proc::alive(pid) { return }
                    let prefix = format!(".install-{pid}-");
                    for e in std::fs::read_dir(parent).into_iter().flatten().flatten() {
                        let name = e.file_name();
                        if name.to_str().and_then(|n| n.strip_prefix(prefix.as_str())).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                            && e.file_type().is_ok_and(|t| t.is_dir()) { let _ = std::fs::remove_dir_all(e.path()); }
                    }
                };
                if !crate::files::exclusive::clear(&lock, dead, stages) { break }
            }
        }
    }
    Err("Another KiCad installation is active; retry when it finishes".into())
}
/// The fetch, step by step; each step's words go to `step` and the log. Ok(the installed folder).
#[cfg(all(test, unix))]
pub async fn fetch(t: &Tools, base: &str, parent: &Path, p: &Package, log: &Path, step: &mut impl FnMut(String), bytes: &mut impl FnMut(Bytes)) -> Result<PathBuf, String> {
    fetch_with_cancel(t, base, parent, p, log, step, bytes, None).await
}
pub(crate) async fn fetch_with_cancel(t: &Tools, base: &str, parent: &Path, p: &Package, log: &Path, step: &mut impl FnMut(String), bytes: &mut impl FnMut(Bytes), cancel: Option<Arc<CancelState>>) -> Result<PathBuf, String> {
    check_package(p)?;
    let cancelled = || cancel.as_deref().is_some_and(CancelState::is_cancelled);
    let cleanup_partial = |pkg: &Path| {
        let _ = std::fs::remove_file(pkg);
        if let Some(d) = pkg.parent() { let _ = std::fs::remove_dir(d); }
    };
    if cancelled() { return Err(CANCELLED_ERR.into()) }
    let say = |step: &mut dyn FnMut(String), s: String| { if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) { let _ = std::io::Write::write_all(&mut f, format!("{s}\n").as_bytes()); } step(s) };
    let dir = parent.join(p.version);
    if dir.exists() || dir.symlink_metadata().is_ok() { return Err(format!("{} already exists; the installation there is kept. Set its path in Settings, Editors, or remove it and try again", dir.display())) }
    std::fs::create_dir_all(parent).map_err(|e| format!("Could not make {}: {e}", parent.display()))?;
    let mut held = take_lock(parent, p.version)?;
    let stage = parent.join(format!(".install-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
    std::fs::create_dir(&stage).map_err(|e| e.to_string())?; held.stage = Some(stage.clone());
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o700)); }
    let (pkg, sums) = (partial(parent, p), stage.join("SUMS"));
    std::fs::create_dir_all(pkg.parent().unwrap_or(parent)).map_err(|e| e.to_string())?;
    let gp = match &t.get { Getter::Curl(x) | Getter::Wget(x) => x.clone() };
    let url = format!("{base}{}", p.asset);
    let have = |f: &Path| std::fs::metadata(f).map_or(0, |m| m.len());
    // A complete archive left before verification needs no range request, even if HEAD is unavailable.
    let total = if p.size > 0 { p.size } else { length_with_cancel(&t.get, &url, cancel.as_deref()).await };
    if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
    // Never resume past the pinned end. Only the download cache is replaceable here.
    if p.size > 0 && have(&pkg) > p.size {
        std::fs::remove_file(&pkg).map_err(|e| format!("Could not restart the KiCad download: {e}"))?;
    }
    let before = have(&pkg);
    // megabytes rounded as Bytes::words rounds them (the stop said 102, the continue said 101 for the same file)
    let mb = |b: u64| (b + (1 << 19)) >> 20;
    say(step, if total > 0 && before == total { format!("Downloading {} (already downloaded)", p.asset) } else if before > 0 { format!("Downloading {} (continuing from {} MB)", p.asset, mb(before)) } else { format!("Downloading {}", p.asset) });
    let mut meter = Meter::default();
    bytes(meter.at(std::time::Instant::now(), before, total));
    // a download already whole (an earlier try ended after it) is not asked for again: a server answers a range past the end with an error
    if !(total > 0 && before == total) {
        let mut ok = Err(String::new());
        for _ in 0..3 {
            if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
            ok = tool_with_cancel(&gp, &get_args(&t.get, &url, &pkg), log, || bytes(meter.at(std::time::Instant::now(), have(&pkg), total)), cancel.as_deref()).await;
            if ok.is_ok() { break }
            if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
            if let Some(cs) = cancel.as_deref() {
                tokio::select! {
                    biased;
                    _ = cs.wait() => { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
                    _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                }
            } else {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
        if let Err(why) = ok {
            if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
            bytes(Bytes { done: have(&pkg), total, rate: 0, eta: 0 }); // the row's bar where it stopped (the failure carries these bytes)
            let got = have(&pkg);
            let at = if got == 0 { String::new() } else { format!(" at {}", Bytes { done: got, total, rate: 0, eta: 0 }.words().replace(" so far", "")) };
            return Err(format!("The download stopped{at} ({})", if why.is_empty() { "no answer".to_string() } else { why }))
        }
    }
    if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
    let got = have(&pkg); bytes(Bytes { done: got, total: total.max(got), rate: 0, eta: 0 });
    if let Err(why) = tool_with_cancel(&gp, &get_args(&t.get, &format!("{base}SHA256SUMS"), &sums), log, || {}, cancel.as_deref()).await {
        if cancelled() || why == CANCELLED_ERR { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
        return Err(format!("Could not download {base}SHA256SUMS"))
    }
    if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
    say(step, "Checking the checksum".into());
    let want = sum_for(&std::fs::read_to_string(&sums).unwrap_or_default(), p.asset).unwrap_or_default();
    let pk = pkg.clone(); let got = tokio::task::spawn_blocking(move || sha256_file(&pk)).await.map_err(|e| e.to_string())??; // the digest
    if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
    if want != got || got != p.sha256 { cleanup_partial(&pkg); return Err("KiCad archive checksum mismatch (the download was removed; Try again downloads it anew)".into()) }
    let mut magic = [0u8; 4]; let _ = std::io::Read::read(&mut std::fs::File::open(&pkg).map_err(|e| e.to_string())?, &mut magic);
    let fmt_ok = match p.format { "tar.gz" => magic[..3] == [0x1f, 0x8b, 0x08], "zip" => magic == [0x50, 0x4b, 0x03, 0x04], _ => false };
    if !fmt_ok { return Err("KiCad archive header does not match its platform format".into()) }
    if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
    say(step, "Unpacking".into());
    let root = format!("backplane-kicad-{}-{}", p.platform, p.version);
    let unpack = stage.join("unpack"); std::fs::create_dir(&unpack).map_err(|e| e.to_string())?;
    if p.format == "zip" {
        let (z, r, u, cs) = (pkg.clone(), root.clone(), unpack.clone(), cancel.clone());
        let res = tokio::task::spawn_blocking(move || unzip_capped_cancel(&z, &r, &u, UNZIP_CAP, cs.as_deref())).await.map_err(|e| e.to_string())?;
        if let Err(e) = res { if cancelled() || e == CANCELLED_ERR { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) } return Err(e) }
    } else {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let members = match tool_with_cancel(&t.tar, &s(&["-tzf", &pkg.to_string_lossy()]), log, || {}, cancel.as_deref()).await {
            Ok(m) => m,
            Err(e) if cancelled() || e == CANCELLED_ERR => { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
            Err(e) => return Err(format!("Could not read the KiCad archive: {e}")),
        };
        members_ok(&members, &root, p.platform.starts_with("windows"))?;
        if let Err(e) = tool_with_cancel(&t.tar, &s(&["-xzf", &pkg.to_string_lossy(), "-C", &unpack.to_string_lossy()]), log, || {}, cancel.as_deref()).await {
            if cancelled() || e == CANCELLED_ERR { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
            return Err(format!("Could not unpack KiCad: {e}"))
        }
    }
    if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
    let runtime = unpack.join(&root);
    links_inside(&unpack, &runtime)?;
    let cli = runtime.join(p.cli);
    let has = |f: &Path| std::fs::metadata(f).map_or(false, |m| m.is_file() && m.len() > 0);
    if !cli.is_file() || !has(&runtime.join("manifest.json")) || !has(&runtime.join("share/backplane/api.desc")) { return Err("KiCad archive runtime layout is incomplete".into()) }
    let manifest = std::fs::read_to_string(runtime.join("manifest.json")).unwrap_or_default();
    manifest_ok(&manifest, p)?;
    if super::blood::is_cli(&cli) {
        let ext = if p.platform == "windows-x86_64" { ".exe" } else { "" };
        let lib = match p.platform {
            "windows-x86_64" => "kicad_blood.dll",
            "darwin-arm64" => "libkicad_blood.dylib",
            _ => "libkicad_blood.so",
        };
        check_spice(&runtime, &manifest, ext)?;
        for sibling in [format!("kicad-blood-ipc{ext}"), format!("backplane-step2glb{ext}"), lib.to_string()] {
            if !has(&cli.with_file_name(&sibling)) { return Err("KiCad archive runtime layout is incomplete".into()) }
        }
    }
    if p.platform == "windows-x86_64" {
        let mut mz = [0u8; 2]; let _ = std::io::Read::read(&mut std::fs::File::open(&cli).map_err(|e| e.to_string())?, &mut mz);
        if mz != *b"MZ" { return Err("Windows KiCad CLI is not a PE executable".into()) }
    } else {
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; if std::fs::metadata(&cli).map_or(0, |m| m.permissions().mode()) & 0o111 == 0 { return Err("KiCad launcher is not executable".into()) } }
    }
    if !crate::update::bundles::visible(&dir) {
        if cancelled() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
        say(step, "Testing the new KiCad CLI".into());
        let ok = tokio::task::spawn_blocking(move || super::ipc::cli_version_output_path(&cli)
            .is_some_and(|out| out.status.success() && !out.stdout.is_empty())).await.map_err(|e| e.to_string())?;
        if !ok { return Err("KiCad failed its startup check. Keeping the previous version".into()) }
    }
    if dir.exists() || dir.symlink_metadata().is_ok() { return Err("Runtime destination appeared; existing installation preserved".into()) }
    // Atomic commit point: once try_commit succeeds, cancellation is refused so an installed runtime is never reported as cancelled.
    if let Some(cs) = cancel.as_deref() {
        if !cs.try_commit() { cleanup_partial(&pkg); return Err(CANCELLED_ERR.into()) }
    }
    std::fs::rename(&runtime, &dir).map_err(|e| format!("Could not move KiCad into {}: {e}", dir.display()))?;
    cleanup_partial(&pkg);
    say(step, format!("Installed in {}", dir.display()));
    drop(held);
    Ok(dir)
}
/// Where the fetch downloads from (a release's own folder).
pub fn base_url(p: &Package) -> String { base_url_from(p, std::env::var("BACKPLANE_KICAD_FEED").ok().as_deref()) }
/// `BACKPLANE_KICAD_FEED` (a rig's or a gate's, never a setting a client can send): an http(s) folder holding the pinned asset and its
/// SHA256SUMS, used instead of the release's, so a staged runtime is installed by this same driver before its tag is published. The pin
/// (asset name and sha256) is checked against it as against the release.
pub fn base_url_from(p: &Package, feed: Option<&str>) -> String {
    match feed.map(str::trim).filter(|f| f.starts_with("http://") || f.starts_with("https://")) {
        Some(f) => format!("{}/", f.trim_end_matches('/')),
        None => format!("https://{}/releases/download/{}/", from_for(p), p.release),
    }
}

/// The installer's arguments (the stand-in's $1..$8).
pub fn args(parent: &Path, p: &Package) -> Vec<String> {
    [parent.to_string_lossy().as_ref(), p.platform, p.version, p.release, p.asset, p.sha256, p.format, p.cli].iter().map(|s| s.to_string()).collect()
}
/// What setup does about KiCad, from the package this computer has (`pick`), the status of the KiCad found (`ipc::publish_cad`: ok, old, stock,
/// broken, missing, checking) and the install's own state in info `kicad.install` ("", running, failed, done).
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Action {
    /// Nothing to do yet: still looking, or an install is running.
    Wait,
    /// A compatible Backplane KiCad is there.
    Nothing,
    /// None found and a package exists: setup starts the install by itself, once.
    Auto,
    /// A KiCad is there that is not a compatible Backplane KiCad (stock, old, broken), or a first try failed: one press installs the fork.
    Offer,
    /// No package for this computer: say so, offer the path field and the stock download.
    NoPackage,
}
/// Whether the Backplane KiCad found (`version`, as `kicad.version` says it) is an older build of the same line than the package: one press
/// updates it (the new one goes beside it, and `ipc::runtime` takes the newest). Stock and other lines are never "older".
pub fn older(version: &str, p: &Package) -> bool { older_than(version, p.version) }
/// `older` against a version: whether `version` is an older build of the same line than `pin`.
pub fn older_than(version: &str, pin: &str) -> bool {
    // "-bp.12" and a hotfix's "-bp.12.1" (each dot part a number; optional "+blood" metadata stripped; a dash suffix like "-851cbefda6" is not comparable)
    let bp = |v: &str| {
        let v = v.split('+').next().unwrap_or(v);
        v.split_once("-bp.").and_then(|(base, n)| n.split('.').map(|x| x.parse::<u32>().ok()).collect::<Option<Vec<u32>>>().map(|n| (base.to_string(), n)))
    };
    matches!((bp(version), bp(pin)), (Some((a, n)), Some((b, m))) if a == b && n < m)
}
pub fn decide(pkg: Option<&Package>, status: &str, version: &str, install_state: &str) -> Action {
    if install_state == "running" { return Action::Wait }
    match (status, pkg) {
        ("ok", Some(p)) if older(version, p) && install_state != "failed" => Action::Offer,
        ("ok", _) => Action::Nothing,
        ("" | "checking", _) => Action::Wait,
        (_, None) => Action::NoPackage,
        ("missing", Some(_)) if !matches!(install_state, "failed" | "cancelled") => Action::Auto,
        _ => Action::Offer,
    }
}
/// Why the update is worth taking, in one sentence, from what the installed runtime lacks (`have`: its manifest's capabilities): the
/// DRC zone guard first (a safety fix), then the editor inside Backplane. None when it lacks neither (a newer build with nothing named).
/// `version`: the installed runtime's (its manifest's), for what no capability says: the editor inside Backplane came with bp.8.
pub fn update_reason(have: &[&str], version: &str) -> Option<String> {
    update_reason_os(have, version, this_os(), package().is_some_and(to13))
}
/// Whether a pin has `cap`: its own capabilities where it says them (a feed pin), else by its release (`since`, the bp. number that brought it):
/// the compiled pins carry no list.
pub fn pin_has(p: &Package, cap: &str, since: u64) -> bool { if p.caps.is_empty() { super::kserve::bp_number(p.version) >= since } else { p.caps.contains(&cap) } }
/// Whether a pin brings what bp.13 did (the libraries everywhere, the narrow-pane fit, the OpenGL fallback): `global-tables-seeded`.
pub fn to13(p: &Package) -> bool { pin_has(p, "global-tables-seeded", 13) }
/// Whether a pin can be shown in the pane on `os` (`pane_can_show` for a runtime not installed yet): on macOS it needs `embed-macos`.
pub fn pin_in_pane(os: &str, p: &Package) -> bool { if os == "macos" { pin_has(p, "embed-macos", 13) } else { pane_can_show(os, p.version) } }
/// This hub's OS as the reasons name it.
pub fn this_os() -> &'static str { if cfg!(target_os = "macos") { "macos" } else if cfg!(windows) { "windows" } else { "linux" } }
/// Whether a Backplane runtime of `version` can be shown in the pane on `os`: macOS needs the fork's macOS embedding (bp.13,
/// embed-macos); elsewhere every fork from bp.8 can. Stock KiCad never can on macOS or Windows (`pane_takes_stock`).
pub fn pane_can_show(os: &str, version: &str) -> bool {
    let n = super::kserve::bp_number(version);
    if os == "macos" { n >= 13 } else { n >= 8 }
}
pub fn pane_takes_stock(os: &str) -> bool { os == "linux" }
/// `update_reason_on` for `os` ("linux", "windows", "macos"): on macOS a runtime before bp.13 cannot be in the pane, and the update is what
/// brings it there.
pub fn update_reason_os(have: &[&str], version: &str, os: &str, to13: bool) -> Option<String> {
    let linux = os == "linux";
    // in the pane already: a capability that says so, or a version that has it (on macOS only the version counts: the embedding there is
    // bp.13's, whatever an older runtime's list says)
    let embed = pane_can_show(os, version) || (os != "macos" && have.iter().any(|c| *c == "embed" || *c == "embedded"));
    // the Mac pane cannot show a runtime before bp.13 and the pin can: that is what the update brings (the lead's words)
    if os == "macos" && to13 && !embed && !have.contains(&"global-tables-seeded") {
        return Some("It brings KiCad into Backplane's pane on the Mac, with KiCad's standard libraries and Backplane's own.".into());
    }
    // no runtime's manifest lists the embedding (bp.12.1's does not, and it embeds): from bp.8 on it is there, whatever the list says
    let mut adds: Vec<&str> = vec![];
    if !have.contains(&"drc-zone-guard") { adds.push("fixes a DRC fault that could miss a short inside a filled zone") }
    if !embed { adds.push("brings the KiCad editor inside Backplane's viewer") }
    // bp.13 (global-tables-seeded is new in it, and every runtime that lists it also fits a narrow pane and has the OpenGL fallback fix):
    // the libraries (Windows and macOS had none; Linux had KiCad's and two of Backplane's), the editor fitting a narrow pane, no OpenGL box
    let bp13 = to13 && !have.contains(&"global-tables-seeded");
    if bp13 {
        // one sentence a person reads in the update row above the pane (the lead's words): what bp.13 brings, and nothing older, which it
        // carries too, except the zone guard's safety fix for a runtime still without it
        let libs = if linux { "adds Backplane's whole library" } else { "adds KiCad's standard libraries and Backplane's own" };
        let tail = format!("{libs}, fits the editor to a narrow pane, and no longer stops at an OpenGL notice on a computer without a GPU.");
        return Some(if have.contains(&"drc-zone-guard") { format!("It {tail}") } else { format!("It fixes a DRC fault that could miss a short inside a filled zone, {tail}") });
    }
    // the routing plan view's keys (bp.12.2): only for a runtime with the plan, which lacked them
    if have.contains(&"routing-plan") && !have.contains(&"plan-keys") { adds.push("makes A, R and W in KiCad's routing plan view act on the plan") }
    // bp.12.3: KiCad no longer rewrites what nobody changed (the load-time 3D migration, an unchanged file's save); bp.12.4: nor does an
    // open Symbol Editor refuse a board's save (no capability: every runtime without no-load-migration lacks that fix too)
    let nlm = !have.contains(&"no-load-migration") && (embed || have.contains(&"drc-zone-guard"));
    if nlm && adds.is_empty() { return Some("Opening a board no longer changes its 3D model paths or teardrops, saving an unchanged file writes nothing, and an open Symbol Editor no longer blocks saves.".into()) }
    if nlm { adds.push("stops KiCad rewriting files nobody changed or refusing saves while its Symbol Editor is open") }
    match adds.as_slice() {
        [] => None,
        [a] => Some(format!("It {a}.")),
        [rest @ .., last] => Some(format!("It {}, and {last}.", rest.join(", "))),
    }
}
/// The package the update row offers over the installed runtime: of the same line. A Backplane-eCAD (18.x) is newer than every regular pin
/// (17.x), so against that one nobody who has it was ever offered its next version.
pub fn line_package(env: &super::ipc::Env) -> Option<&'static Package> {
    package_of_line(env.status == "ok" && is_blood_env(env))
}
/// `line_package` for a line: Backplane-eCAD's (`blood`) or the regular one.
pub fn package_of_line(blood: bool) -> Option<&'static Package> { if blood { blood_package().filter(|_| OFFER_BLOOD) } else { package() } }
/// What a package is called where a person reads it.
pub fn name_of(p: &Package) -> &'static str { if is_blood_package(p) { "Backplane-eCAD" } else { "Backplane KiCad" } }
/// Info `kicad.update`: `{offer, from, to, reason, mb}` when `p` would update the installed Backplane runtime (`status` ok, `version` an
/// older build of the same line); None otherwise (stock KiCad, none found, the current one). `caps`: the installed runtime's.
pub fn update_offer(p: Option<&Package>, status: &str, version: &str, caps: &[String]) -> Option<serde_json::Value> { update_offer_os(p, status, version, caps, this_os()) }
/// `update_offer` on `os`: an older Backplane runtime, and also a stock KiCad where the pane cannot show stock (macOS, Windows) and the pin
/// can: any refusal the pin would cure is offered as the update where the person works, never only a sentence in the pane.
pub fn update_offer_os(p: Option<&Package>, status: &str, version: &str, caps: &[String], os: &str) -> Option<serde_json::Value> {
    let p = p?;
    let over_stock = status == "stock" && !pane_takes_stock(os) && pin_in_pane(os, p);
    // Never offer Blood (18.0+) in the pane strip to a regular 17.x user; Blood is offered on request in Settings > Labs.
    if status == "ok" && is_blood_package(p) && !is_blood_version(version) { return None }
    if !(over_stock || (status == "ok" && older(version, p))) { return None }
    let have: Vec<&str> = caps.iter().map(String::as_str).collect();
    let to13 = to13(p);
    // over stock KiCad (which the pane cannot show here): clarify that stock KiCad works for viewing/export and Backplane's patched build installs beside it
    let ver = if version.is_empty() { String::new() } else { format!(" {version}") };
    let reason = if over_stock { format!("Stock KiCad{ver} works for viewing and export. Install Backplane's patched KiCad ({}) alongside it to edit inside Backplane{}, with KiCad's and Backplane's libraries.", p.version, if os == "macos" { " on the Mac" } else { "" }) }
                 // (the reasons compare regular builds by their capabilities)
                 else if is_blood_package(p) { format!("Backplane-eCAD {} is available.", p.version) }
                 else { update_reason_os(&have, version, os, to13).unwrap_or_else(|| format!("Backplane KiCad {} is available.", p.version)) };
    let from = if over_stock { format!("stock KiCad {version}").trim().to_string() } else { version.to_string() };
    Some(json!({"offer": true, "stock": over_stock, "from": from, "to": p.version, "reason": reason, "mb": p.size >> 20, "size": size_words(p)}))
}
/// Why a request is refused, None when it may run. `found`: the KiCad `ipc::runtime` found ("" for none); `status` its status. Only a compatible
/// Backplane KiCad refuses: a stock or old one is what the install replaces as the runtime the hub picks (the managed folder is searched first).
pub fn refusal(found: &str, status: &str, version: &str, consent: bool, running: bool, p: Option<&Package>) -> Option<String> {
    if running { return Some("KiCad is being installed already".into()) }
    if status == "ok" && !p.map_or(false, |p| older(version, p)) { return Some(format!("Backplane KiCad is already installed: {found}")) }
    let Some(p) = p else { return Some(format!("{}. Install KiCad from kicad.org, then set its path in Settings, Editors", none_here())) };
    if !consent {
        let where_ = if is_blood_package(p) { "Labs" } else { "Editors" };
        return Some(format!("Installing needs your consent: it downloads Backplane KiCad {} from {}. Press Install in Settings, {where_}", p.version, from_for(p)))
    }
    None
}
/// The last line the installer wrote ("" for none).
pub fn last_line(text: &str) -> String { text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(300).collect() }

/// Run the installer to its end: the fetch in Rust, or `standin` (a program given `args`), detached, its output into `log`.
/// `step` hears each new last line while it runs. Ok(the installed folder) or Err(why, the installer's own last words).
async fn run_with_cancel(standin: Option<&Path>, parent: &Path, p: &Package, log: &Path, mut step: impl FnMut(String), mut bytes: impl FnMut(Bytes), cancel: Option<Arc<CancelState>>) -> Result<String, String> {
    std::fs::create_dir_all(parent).map_err(|e| format!("could not make {}: {e}", parent.display()))?;
    let Some(standin) = standin else {
        let _ = std::fs::write(log, "");
        let t = tools()?;
        let r = fetch_with_cancel(&t, &base_url(p), parent, p, log, &mut step, &mut bytes, cancel).await.map(|d| d.to_string_lossy().into_owned());
        if let Err(why) = &r {
            if why != CANCELLED_ERR {
                if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(log) { let _ = std::io::Write::write_all(&mut f, format!("Failed: {why}\n").as_bytes()); }
            }
        }
        return r;
    };
    if cancel.as_deref().is_some_and(CancelState::is_cancelled) { return Err(CANCELLED_ERR.into()) }
    let out = std::fs::File::create(log).map_err(|e| format!("could not write {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    // Net: it downloads (a copy of the log runs none)
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Net, standin);
    c.args(args(parent, p)).current_dir(parent).stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(err));
    crate::plat::proc::own_group_tokio(&mut c);
    // "Text file busy": an installer written a moment ago is still open for writing in a child another thread just forked (spawn_busy)
    let mut child = spawn_busy(&mut c).await.map_err(|e| format!("could not start the installer: {e}"))?;
    if let Some(id) = child.id() {
        crate::plat::proc::adopt(id, false);
        if let Some(cs) = cancel.as_deref() { cs.set_child(id); }
    }
    let mut said = String::new();
    let status = loop {
        let done = if let Some(cs) = cancel.as_deref() {
            tokio::select! {
                biased;
                _ = cs.wait() => {
                    cs.kill_child();
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    cs.clear_child();
                    return Err(CANCELLED_ERR.into())
                }
                r = tokio::time::timeout(std::time::Duration::from_millis(300), child.wait()) => r,
            }
        } else {
            tokio::time::timeout(std::time::Duration::from_millis(300), child.wait()).await
        };
        let now = last_line(&std::fs::read_to_string(log).unwrap_or_default());
        if !now.is_empty() && now != said { said = now.clone(); step(now) }
        if let Ok(r) = done { break r.map_err(|e| e.to_string())? }
    };
    let dir = parent.join(p.version);
    if let Some(cs) = cancel.as_deref() {
        cs.clear_child();
        if cs.is_cancelled() { return Err(CANCELLED_ERR.into()) }
        if status.success() && dir.join(p.cli).is_file() {
            let _ = cs.try_commit();
        }
    }
    if status.success() && dir.join(p.cli).is_file() { Ok(dir.to_string_lossy().into()) }
    else if status.success() { Err(format!("the installer ended without {}", dir.join(p.cli).display())) }
    else { Err(if said.is_empty() { format!("the installer stopped ({status})") } else { said }) }
}

/// Cancel an in-progress KiCad download/install immediately (kills its downloader process group, waits for cleanup and
/// terminal state publication, and records `onboard.kicad.auto = "cancelled:<ver>"` so setup and automatic managed
/// upgrades do not restart the cancelled version).
/// Returns `false` if no install is running or if the install already passed its atomic commit/finalization point.
pub async fn cancel(hub: &Arc<Hub>) -> bool {
    let active = {
        let g = active_slot().lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref().map(|a| (a.version.clone(), a.state.clone(), a.done.clone()))
    };
    if let Some((ver, state, done)) = active {
        let finished = done.notified();
        if !state.cancel() {
            // Already committed/finalized: refuse cancellation so we never contradict a finished install or failure.
            return false;
        }
        eprintln!("kicad: cancelling Backplane KiCad {ver} download");
        let marker = if ver.is_empty() { "cancelled".to_string() } else { format!("cancelled:{ver}") };
        let _ = hub.commit(&json!({"$":"SettingSet","key":"onboard.kicad.auto","value":marker,"at":crate::hub::now_ms() / 1000})).await;
        // Wait briefly for the runner task to reap its child, remove stage/partial, publish "cancelled", and release ACTIVE.
        let still_mine = || {
            let g = active_slot().lock().unwrap_or_else(|e| e.into_inner());
            g.as_ref().is_some_and(|a| Arc::ptr_eq(&a.state, &state))
        };
        if still_mine() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), finished).await;
        }
        return true;
    }
    let info = hub.info_now();
    let st: serde_json::Value = serde_json::from_str(info["kicad.install"].as_str().unwrap_or("")).unwrap_or_default();
    if st["state"] == "running" && st["cancellable"] != false {
        // Only clear a stale "running" entry if no new install started meanwhile.
        if running() { return false }
        let ver = st["version"].as_str().unwrap_or("").to_string();
        let marker = if ver.is_empty() { "cancelled".to_string() } else { format!("cancelled:{ver}") };
        let _ = hub.commit(&json!({"$":"SettingSet","key":"onboard.kicad.auto","value":marker,"at":crate::hub::now_ms() / 1000})).await;
        say(hub, "cancelled", &ver, CANCELLED_ERR).await;
        return true;
    }
    false
}

/// What Settings > Editors's row says: `{"state":"running"|"failed"|"done"|"updated"|"cancelled","version","note"}` in info `kicad.install`.
/// An info key is not in the log, so open views are told to ask again (`bump_views`): the row moves with each step.
async fn say(hub: &Arc<Hub>, state: &str, version: &str, note: &str) { say_bytes(hub, state, version, note, None).await }
/// Like `say`, marking a committed post-rename wait as non-cancellable so UIs hide Cancel.
async fn say_noncancellable(hub: &Arc<Hub>, state: &str, version: &str, note: &str) {
    let v = json!({"state": state, "version": version, "note": note, "cancellable": false});
    hub.set_info("kicad.install", &v.to_string()).await; hub.bump_views();
}
/// The same with the download's progress: `done`, `total` (bytes; 0 not known), `rate` (bytes a second), `eta` (seconds; 0 not known).
async fn say_bytes(hub: &Arc<Hub>, state: &str, version: &str, note: &str, b: Option<Bytes>) {
    let mut v = json!({"state": state, "version": version, "note": note});
    if let Some(b) = b { v["phase"] = json!("download"); v["done"] = json!(b.done); v["total"] = json!(b.total); v["rate"] = json!(b.rate); v["eta"] = json!(b.eta); }
    hub.set_info("kicad.install", &v.to_string()).await; hub.bump_views();
}
/// Whether an install runs in this hub now (a "running" left in `kicad.install` by a hub that stopped is not).
pub fn running() -> bool { active_slot().lock().unwrap_or_else(|e| e.into_inner()).is_some() }
/// A download an earlier try left (`partial`), with its size: the next install continues it.
pub fn partial_bytes(home: &Path, p: &Package) -> u64 { std::fs::metadata(partial(&parent(home), p)).map_or(0, |m| m.len()) }

/// Newest regular (non-Blood) Backplane KiCad version installed on disk under `parent(home)`, if any.
/// Used by Settings > Labs (and Editors while on Blood) to show `"Go back to <version>"` only when a regular KiCad is actually present on disk.
pub fn legacy_on_disk(home: &Path) -> Option<String> {
    installed_on_disk(home, false)
}
/// Newest Backplane-eCAD version installed on disk under `parent(home)`, if any.
/// Used by Settings > Labs to show `"Use Backplane-eCAD"` (switching `kicad.engine` back to `auto`) without re-downloading.
pub fn blood_on_disk(home: &Path) -> Option<String> {
    installed_on_disk(home, true)
}
fn installed_on_disk(home: &Path, blood: bool) -> Option<String> {
    let dir = parent(home);
    let mut vers: Vec<String> = std::fs::read_dir(&dir).ok()?.flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            if name.starts_with('.') { return None }
            let p = e.path();
            let found = if blood {
                p.join("bin/blood-kicad-cli").is_file() || p.join("bin/blood-kicad-cli.exe").is_file()
            } else {
                p.join("bin/kicad-cli").is_file() || p.join("bin/kicad-cli.exe").is_file()
            };
            found.then_some(name)
        })
        .collect();
    vers.sort_by(|a, b| if older_than(a, b) { std::cmp::Ordering::Greater } else if older_than(b, a) { std::cmp::Ordering::Less } else { b.cmp(a) });
    vers.into_iter().next()
}

/// First-time setup install (`onboard.rs`): installs `package()` (the default for new installs).
pub async fn install(hub: &Arc<Hub>, consent: bool) -> Result<String, String> {
    start_install(hub, consent, false, package().map(|p| p.version)).await
}
/// `kicad.install {consent, version?}`: refused, or started (the reply says so; the info key says the rest).
/// `version` names the offered package version; when omitted or no longer matching, Blood is never selected.
pub async fn install_version(hub: &Arc<Hub>, consent: bool, version: Option<&str>) -> Result<String, String> {
    start_install(hub, consent, false, version).await
}

/// Pick the package for an install or automatic update. Pure.
/// - Automatic updates choose by what is installed (`installed_blood`), never by `DEFAULT_BLOOD`, so regular 13.6 -> 17.3 keeps running even when `DEFAULT_BLOOD = true`.
/// - Explicit installs require `requested` to match the offered package version; when omitted (older clients), mismatched, or when `offer_blood` is false, Blood is never selected.
pub fn resolve_install_target(
    installed_blood: bool,
    automatic: bool,
    requested: Option<&str>,
    regular: Option<&'static Package>,
    blood: Option<&'static Package>,
    offer_blood: bool,
) -> Result<Option<&'static Package>, String> {
    if automatic {
        return Ok(if installed_blood { blood } else { regular });
    }
    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => {
            if blood.is_some_and(|p| p.version == v) {
                if offer_blood { Ok(blood) } else { Err(format!("Backplane KiCad {v} is not offered for download yet")) }
            }
            else if regular.is_some_and(|p| p.version == v) { Ok(regular) }
            else { Err(format!("Backplane KiCad {v} is no longer the offered version")) }
        }
        None => Ok(regular),
    }
}

pub fn is_blood_package(p: &Package) -> bool {
    p.cli.ends_with("blood-kicad-cli") || p.cli.ends_with("blood-kicad-cli.exe")
}
/// Whether a package or engine version string belongs to the Backplane-eCAD line (10.99.0-bp.18.0+ or +blood).
pub fn is_blood_version(v: &str) -> bool {
    if v.contains("+blood") { return true }
    let v = v.split('+').next().unwrap_or(v);
    v.split_once("-bp.").and_then(|(_, n)| n.split('.').next()).and_then(|x| x.parse::<u32>().ok()).is_some_and(|major| major >= 18)
}
/// The launcher path inside a package for `platform` and package kind (Blood vs regular KiCad).
pub fn cli_for(platform: &str, blood: bool) -> &'static str {
    match (platform.starts_with("windows"), blood) {
        (true, true) => "bin/blood-kicad-cli.exe",
        (false, true) => "bin/blood-kicad-cli",
        (true, false) => "bin/kicad-cli.exe",
        (false, false) => "bin/kicad-cli",
    }
}
fn is_blood_env(env: &super::ipc::Env) -> bool {
    let name = Path::new(&env.cli).file_name().and_then(|s| s.to_str()).unwrap_or("");
    name == "blood-kicad-cli" || name == "blood-kicad-cli.exe" || is_blood_version(&env.version) || is_blood_version(&super::ipc::package_version(env))
}

fn managed_upgrade(places: &super::ipc::Places, env: &super::ipc::Env, p: &Package) -> bool {
    let pkg_ver = super::ipc::package_version(env);
    if places.setting.as_deref().is_some_and(|s| !s.is_empty()) || places.env_cli.is_some()
        || !older(&pkg_ver, p) { return false }
    // Never switch between regular KiCad (17.x) and Blood (18.0+) automatically in either direction.
    // Regular -> regular and Blood -> Blood stay automatic; regular -> Blood is offered on request with losses named.
    if is_blood_package(p) != is_blood_env(env) { return false }
    let ver = pkg_ver.split('+').next().unwrap_or(&pkg_ver);
    let legacy = Path::new(&places.data).join("backplane/kicad");
    [legacy, places.install.clone(), places.hub_home.join("kicad")].iter()
        .any(|base| [p.cli, "bin/kicad-cli", "bin/kicad-cli.exe", "bin/blood-kicad-cli", "bin/blood-kicad-cli.exe"].iter().any(|c| base.join(ver).join(c) == Path::new(&env.cli)))
}

pub(crate) async fn upgrade(hub: &Arc<Hub>) {
    if running() { return }
    if let Err(why) = start_install(hub, true, true, None).await {
        if !running() { say(hub, "failed", package().map_or("", |p| p.version), &why).await; }
    }
}

fn candidates_for_engine(places: &super::ipc::Places, engine: &str) -> Vec<PathBuf> {
    let c = super::ipc::candidates(places);
    if engine == "legacy" {
        let (blood, mut regular): (Vec<_>, Vec<_>) = c.into_iter().partition(|p| super::blood::is_cli(p));
        regular.extend(blood);
        regular
    } else {
        c
    }
}

async fn start_install(hub: &Arc<Hub>, consent: bool, automatic: bool, requested: Option<&str>) -> Result<String, String> {
    if crate::copy::on() { return Err("a copy of the log installs nothing".into()) }
    let places = super::ipc::places(&hub.cfg.home, hub.setting("kicad.path").await);
    let engine = std::env::var("BACKPLANE_KICAD_ENGINE").ok().or(hub.setting("kicad.engine").await).unwrap_or_default();
    let env = super::ipc::pick(candidates_for_engine(&places, &engine));
    let pkg_ver = super::ipc::package_version(&env);
    let pkg = resolve_install_target(is_blood_env(&env), automatic, requested, regular_package(), blood_package(), OFFER_BLOOD)?;
    if automatic {
        let auto_set = hub.setting("onboard.kicad.auto").await.unwrap_or_default();
        if !pkg.is_some_and(|p| managed_upgrade(&places, &env, p) && !auto_suppressed(&auto_set, p.version)) { return Ok(String::new()) }
    }
    if let Some(why) = refusal(&env.cli, &env.status, &pkg_ver, consent, running(), pkg) { return Err(why) }
    let p = pkg.expect("refusal checks the package");
    let parent = parent(&hub.cfg.home);
    // enough space for it, before anything downloads (what an earlier try left counts: the download continues it)
    let folder = folder_words(&parent, std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).as_deref(), cfg!(windows));
    if let Some(why) = space_refusal(need_bytes(p, partial_bytes(&hub.cfg.home, p)), free_bytes(&parent), &folder) { eprintln!("kicad: install refused: {why}"); return Err(why) }
    let hold = automatic.then(|| crate::update::bundles::Hold::new(parent.join(p.version))).transpose()?;
    let cancel_state = CancelState::new();
    let done_notify = Arc::new(tokio::sync::Notify::new());
    {
        let mut g = active_slot().lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() { return Err("KiCad is being installed already".into()) }
        *g = Some(ActiveInstall { version: p.version.to_string(), state: cancel_state.clone(), done: done_notify.clone() });
    }
    // An explicit user-consented install clears a prior cancellation marker once accepted so retries and future upgrades work normally.
    if !automatic && hub.setting("onboard.kicad.auto").await.as_deref().is_some_and(|v| v == "cancelled" || v.starts_with("cancelled:")) {
        let _ = hub.commit(&json!({"$":"SettingSet","key":"onboard.kicad.auto","value":"","at":crate::hub::now_ms() / 1000})).await;
    }
    // a stand-in installer (tests and rigs): the same arguments, so no real KiCad is downloaded or touched
    let standin = std::env::var_os("BACKPLANE_KICAD_INSTALLER").filter(|s| !s.is_empty()).map(PathBuf::from);
    eprintln!("kicad: installing Backplane KiCad {} into {}{}", p.version, parent.display(), standin.as_ref().map_or(String::new(), |s| format!(" (stand-in {})", s.display())));
    let from = base_url(p); let repo = from_for(p); let from = if from.contains(repo) { repo.to_string() } else { from };
    if !cancel_state.is_cancelled() {
        say(hub, "running", p.version, &format!("Starting the download from {from}")).await;
    }
    let started = format!("installing Backplane KiCad {} into {}", p.version, parent.display());
    let h = hub.clone();
    tokio::spawn(async move {
        // the steps' words and, while it downloads, its bytes (at most twice a second to the views)
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<String, Bytes>>();
        let h2 = h.clone();
        let cancel_relay = cancel_state.clone();
        let relay = tokio::spawn(async move {
            let (mut note, mut last, mut seen) = (String::new(), std::time::Instant::now() - std::time::Duration::from_secs(1), Bytes::default());
            while let Some(m) = rx.recv().await {
                if cancel_relay.is_cancelled() { break }
                match m {
                    Ok(l) => { let dl = l.starts_with("Downloading"); note = l.clone(); if !dl { say(&h2, "running", p.version, &l).await } else { say_bytes(&h2, "running", p.version, &l, Some(Bytes::default())).await } }
                    Err(b) => { seen = b; if last.elapsed().as_millis() >= 500 || (b.total > 0 && b.done >= b.total) { last = std::time::Instant::now(); say_bytes(&h2, "running", p.version, &note, Some(b)).await } }
                }
            }
            seen
        });
        let tx2 = tx.clone();
        let r = run_with_cancel(standin.as_deref(), &parent, p, &parent.join(".install.log"), |l| { let _ = tx.send(Ok(l)); }, |b| { let _ = tx2.send(Err(b)); }, Some(cancel_state.clone())).await;
        drop(tx2);
        drop(tx); let seen = relay.await.unwrap_or_default();
        // Once committed (r.is_ok()), cancellation is refused: publish non-cancellable state while waiting on the visibility hold.
        if r.is_ok() {
            if let Some(gate) = &hold {
                let busy = async || super::ipc::busy().await || super::embed::any_session_live();
                if busy().await {
                    say_noncancellable(&h, "running", p.version, "Verified. Waiting for KiCad sessions to close or Backplane to restart").await;
                    gate.wait(busy).await;
                }
            }
        }
        drop(hold);
        // Atomically finalize non-cancelled failures before async publish_cad() so a concurrent cancel() cannot return true and then be contradicted by "failed".
        let was_cancelled = if matches!(&r, Err(why) if why == CANCELLED_ERR) || cancel_state.is_cancelled() {
            true
        } else if r.is_err() {
            !cancel_state.try_commit() && cancel_state.is_cancelled()
        } else {
            false
        };
        if was_cancelled {
            eprintln!("kicad: install of Backplane KiCad {} cancelled", p.version);
            say(&h, "cancelled", p.version, CANCELLED_ERR).await;
        } else {
            // An explicit install of Backplane-eCAD that succeeded leaves `legacy` so the newly installed runtime takes effect immediately.
            // A failed install never changes the setting.
            if r.is_ok() {
                say_noncancellable(&h, "running", p.version, "Finishing installation").await;
                if !automatic && is_blood_package(p) && h.setting("kicad.engine").await.as_deref() == Some("legacy") {
                    let _ = h.commit(&json!({"$":"SettingSet","key":"kicad.engine","value":"auto","at":crate::hub::now_ms() / 1000})).await;
                }
            }
            // Settings > Editors/Labs names the new KiCad (and its Install row goes) before the install says it is done: whoever reads "done" reads the new status with it
            super::ipc::publish_cad(&h).await;
            // the pane's `support` from the new runtime (its manifest and api.desc), before anyone reads "done": else the pane kept the missing
            // runtime's until something read it again
            if r.is_ok() { let env = super::ipc::runtime(&h).await; super::embed::refresh_support(&h.cfg.home, &env); }
            match &r {
                Ok(dir) => {
                    super::ae_theme::sync_for_runtime(p.version, "dark");
                    eprintln!("kicad: installed Backplane KiCad {} in {dir}", p.version);
                    // "done" instructs desktop clients to reopen the active pane.
                    // Background upgrades only change subsequent launches.
                    say(&h, if automatic { "updated" } else { "done" }, p.version, &format!("Installed Backplane KiCad {} in {dir}", p.version)).await
                }
                // a stopped download is not a failure for good: its own words, and its bytes (the bar stays where it got to)
                Err(why) if why.starts_with("The download stopped") => { eprintln!("kicad: download stopped: {why}"); say_bytes(&h, "failed", p.version, why, Some(Bytes { rate: 0, eta: 0, ..seen })).await }
                Err(why) => { eprintln!("kicad: install failed: {why}"); say(&h, "failed", p.version, &format!("KiCad install failed: {why}")).await }
            }
        }
        // Release lifecycle slot only AFTER terminal state is published so no subsequent install can race with this task's progress or terminal status.
        {
            let mut g = active_slot().lock().unwrap_or_else(|e| e.into_inner());
            if g.as_ref().is_some_and(|a| Arc::ptr_eq(&a.state, &cancel_state)) { *g = None; }
        }
        done_notify.notify_waiters();
        h.bump_views();
    });
    Ok(started)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("kinst-{n}")) }
    #[cfg(unix)] fn exe(p: &Path, body: &str) { crate::plat::tmp::exe(p, body) }
    #[cfg(unix)]
    fn rt() -> tokio::runtime::Runtime { tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap() }

    #[test] fn bundled_spice_requires_solver_startup_and_models() {
        let root = tmp("solver");
        let manifest = r#"{"ngspice":"bin/ngspice_con.exe"}"#;
        assert!(check_spice(&root, "{}", ".exe").is_ok());
        assert!(check_spice(&root, manifest, "").is_err());
        assert!(check_spice(&root, manifest, ".exe").is_err());
        for name in ["bin/ngspice_con.exe", "share/backplane/spice/spinit", "lib/ngspice/analog.cm",
                     "lib/ngspice/digital.cm", "lib/ngspice/spice2poly.cm", "lib/ngspice/table.cm",
                     "lib/ngspice/tlines.cm", "lib/ngspice/xtradev.cm", "lib/ngspice/xtraevt.cm"] {
            assert!(check_spice(&root, manifest, ".exe").is_err());
            let file = root.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"fixture").unwrap();
        }
        assert!(check_spice(&root, manifest, ".exe").is_ok());
    }

    #[test] fn blood_package_pin_and_version_comparison_work() {
        // Regular pins stay intact and download from Backplane_KiCad; Backplane-eCAD pins download from Backplane-eCAD
        for p in [&LINUX, &MAC, &WINDOWS, &MAC_15] {
            assert_eq!(check_package(p), Ok(()));
            assert!(!is_blood_package(p));
            assert_eq!(from_for(p), FROM);
            assert!(base_url_from(p, None).starts_with(&format!("https://{FROM}/releases/download/")));
        }
        assert!(!DEFAULT_BLOOD, "regular Backplane KiCad 17.x stays the default for new installs");
        for p in [&LINUX_BLOOD, &MAC_BLOOD, &WINDOWS_BLOOD] {
            assert_eq!(from_for(p), BLOOD_FROM);
            assert_eq!(base_url_from(p, None), format!("https://{BLOOD_FROM}/releases/download/{}/", p.release));
        }
        // Blood pins pass check_package with expected launchers and min_os
        for p in [&LINUX_BLOOD, &MAC_BLOOD, &WINDOWS_BLOOD] { assert_eq!(check_package(p), Ok(())); assert!(is_blood_package(p)); assert!(p.size > 0); }
        assert_eq!(LINUX_BLOOD.cli, "bin/blood-kicad-cli");
        assert_eq!(MAC_BLOOD.cli, "bin/blood-kicad-cli");
        assert_eq!(MAC_BLOOD.min_os, &[15, 0]);
        assert_eq!(WINDOWS_BLOOD.cli, "bin/blood-kicad-cli.exe");
        assert!(check_package(&LINUX_ARM).is_err());
        // pick_on_for with regular default (false)
        assert_eq!(pick_on_for("linux", "x86_64", "", false), Some(&LINUX));
        assert_eq!(pick_on_for("linux", "arm64", "", false), None);
        assert_eq!(pick_on_for("windows", "x86_64", "", false), Some(&WINDOWS));
        assert_eq!(pick_on_for("darwin", "arm64", "14.7", false), Some(&MAC_15));
        assert!(too_old(&MAC_15, "14.7").is_some());
        assert_eq!(pick_on_for("darwin", "arm64", "15.0", false), Some(&MAC_15));
        assert!(too_old(&MAC_15, "15.0").is_none());
        assert_eq!(pick_on_for("darwin", "arm64", "26.0", false), Some(&MAC));
        assert!(too_old(&MAC, "26.0").is_none());
        // pick_on_for with Blood default (true)
        assert_eq!(pick_on_for("linux", "x86_64", "", true), Some(&LINUX_BLOOD));
        assert_eq!(pick_on_for("linux", "arm64", "", true), None);
        assert_eq!(pick_on_for("windows", "x86_64", "", true), Some(&WINDOWS_BLOOD));
        assert_eq!(pick_on_for("darwin", "arm64", "14.7", true), Some(&MAC_BLOOD));
        assert!(too_old(&MAC_BLOOD, "14.7").is_some());
        assert_eq!(pick_on_for("darwin", "arm64", "15.0", true), Some(&MAC_BLOOD));
        assert!(too_old(&MAC_BLOOD, "15.0").is_none());
        assert_eq!(pick_on_for("darwin", "arm64", "26.0", true), Some(&MAC_BLOOD));
        assert!(too_old(&MAC_BLOOD, "26.0").is_none());
        // Version classification & comparison
        assert!(is_blood_version("10.99.0-bp.18.0"));
        assert!(is_blood_version("10.99.0-bp.17.4+blood"));
        assert!(!is_blood_version("10.99.0-bp.17.3"));
        assert!(!is_blood_version("10.99.0-bp.13.6"));
        assert!(older_than("10.99.0-bp.17.3", "10.99.0-bp.18.0"));
        assert!(older_than("10.99.0-bp.17.4+blood", "10.99.0-bp.18.0"));
        assert!(!older_than("10.99.0-bp.18.0+blood", "10.99.0-bp.18.0"));
        assert!(!older_than("10.99.0-bp.18.0", "10.99.0-bp.18.0"));
        assert!(!older_than("10.99.0-bp.12-851cbefda6", "10.99.0-bp.13"));
    }

    #[cfg(unix)] #[test] fn the_rust_fetch_installs_a_blood_package_and_requires_siblings() {
        let make = |r: &Path, omit: Option<&str>| -> (Package, PathBuf) {
            let v = "0.0.1-bp.2"; let plat = "linux-x86_64"; let root = format!("backplane-kicad-{plat}-{v}");
            let src = r.join("src").join(&root); std::fs::create_dir_all(src.join("bin")).unwrap(); std::fs::create_dir_all(src.join("share/backplane")).unwrap();
            exe(&src.join("bin/blood-kicad-cli"), &format!("#!/bin/sh\necho {v}\n"));
            if omit != Some("ipc") { exe(&src.join("bin/kicad-blood-ipc"), "#!/bin/sh\necho '{}'\n"); }
            if omit != Some("step2glb") { exe(&src.join("bin/backplane-step2glb"), "#!/bin/sh\nexit 0\n"); }
            if omit != Some("lib") { std::fs::write(src.join("bin/libkicad_blood.so"), b"elf").unwrap(); }
            std::fs::write(src.join("manifest.json"), format!(r#"{{"version": "{v}", "engineVersion": "10.99.0-bp.17.4+blood", "platform": "{plat}", "engine": "blood"}}"#)).unwrap();
            std::fs::write(src.join("share/backplane/api.desc"), "x").unwrap();
            let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap(); let asset = format!("{root}.tar.gz");
            assert!(std::process::Command::new("tar").arg("-czf").arg(serve.join(&asset)).arg("-C").arg(r.join("src")).arg(&root).status().unwrap().success());
            let sum = sha256_file(&serve.join(&asset)).unwrap();
            std::fs::write(serve.join("SHA256SUMS"), format!("{sum}  {asset}\n")).unwrap();
            let bin = r.join("bin"); std::fs::create_dir_all(&bin).unwrap();
            exe(&bin.join("curl"), &format!("#!/bin/sh\nhead=; case \"$*\" in *-fsSIL*) head=1;; esac\nwhile [ $# -gt 1 ]; do [ \"$1\" = -o ] && out=$2; shift; done\nf={}/$(basename \"$1\")\n[ -f \"$f\" ] || exit 22\nif [ -n \"$head\" ]; then echo 'HTTP/2 200'; echo \"Content-Length: $(wc -c <\"$f\")\"; exit 0; fi\ncp \"$f\" \"$out\"\n", serve.display()));
            let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
            (Package { platform: plat, version: v, release: leak(format!("backplane-kicad-v{v}")), asset: leak(asset), sha256: leak(sum), format: "tar.gz", cli: "bin/blood-kicad-cli", size: 0, caps: &[], min_os: &[] }, bin)
        };
        let r_ok = tmp("rf-blood-ok"); let (p_ok, bin_ok) = make(&r_ok, None);
        let (got, _) = fetch_run(&r_ok, &p_ok, &sysdirs(&bin_ok));
        assert_eq!(got, Ok(r_ok.join("home/kicad/0.0.1-bp.2")));
        assert!(r_ok.join("home/kicad/0.0.1-bp.2/bin/blood-kicad-cli").is_file());
        assert!(r_ok.join("home/kicad/0.0.1-bp.2/bin/kicad-blood-ipc").is_file());
        assert!(r_ok.join("home/kicad/0.0.1-bp.2/bin/backplane-step2glb").is_file());
        assert!(r_ok.join("home/kicad/0.0.1-bp.2/bin/libkicad_blood.so").is_file());
        for missing in ["ipc", "step2glb", "lib"] {
            let r_bad = tmp(&format!("rf-blood-no-{missing}")); let (p_bad, bin_bad) = make(&r_bad, Some(missing));
            let (got_bad, _) = fetch_run(&r_bad, &p_bad, &sysdirs(&bin_bad));
            assert_eq!(got_bad, Err("KiCad archive runtime layout is incomplete".into()), "missing {missing}");
        }
    }

    #[test] fn refused_when_found_running_unpublished_or_without_consent() {
        assert_eq!(refusal("/k/bin/kicad-cli", "ok", LINUX.version, true, false, Some(&LINUX)), Some("Backplane KiCad is already installed: /k/bin/kicad-cli".into()));
        assert_eq!(refusal("", "missing", "", true, true, Some(&LINUX)), Some("KiCad is being installed already".into()));
        assert!(refusal("", "missing", "", true, false, None).unwrap().starts_with("No Backplane KiCad is published for this computer"));
        for s in ["stock", "old", "broken"] { assert_eq!(refusal("/usr/bin/kicad-cli", s, "", true, false, Some(&LINUX)), None, "{s}: the fork is installed beside it"); }
        let no = refusal("", "missing", "", false, false, Some(&LINUX)).unwrap();
        assert!(no.ends_with("Press Install in Settings, Editors"), "{no}");
        let labs = refusal("", "missing", "", false, false, Some(&LINUX_BLOOD)).unwrap();
        assert!(labs.ends_with("Press Install in Settings, Labs"), "{labs}");
        assert!(no.starts_with("Installing needs your consent") && no.contains(LINUX.version) && no.contains(FROM), "{no}");
        assert_eq!(refusal("", "missing", "", true, false, Some(&LINUX)), None);
    }

    /// A disposable package for the fetch: its archive and SHA256SUMS, served by a stand-in `curl` on PATH.
    #[cfg(unix)] fn fixture(r: &Path, bad_manifest: bool) -> (Package, PathBuf) { fixture_v(r, bad_manifest, "0.0.1-bp.1") }
    #[cfg(unix)] fn fixture_v(r: &Path, bad_manifest: bool, v: &'static str) -> (Package, PathBuf) {
        let plat = "linux-x86_64"; let root = format!("backplane-kicad-{plat}-{v}");
        let src = r.join("src").join(&root); std::fs::create_dir_all(src.join("bin")).unwrap(); std::fs::create_dir_all(src.join("share/backplane")).unwrap();
        exe(&src.join("bin/kicad-cli"), &format!("#!/bin/sh\necho {v}\n"));
        std::fs::write(src.join("manifest.json"), format!(r#"{{"version": "{}", "platform": "{plat}"}}"#, if bad_manifest { "9.9" } else { v })).unwrap();
        std::fs::write(src.join("share/backplane/api.desc"), "x").unwrap();
        let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap(); let asset = format!("{root}.tar.gz");
        assert!(std::process::Command::new("tar").arg("-czf").arg(serve.join(&asset)).arg("-C").arg(r.join("src")).arg(&root).status().unwrap().success());
        let sum = sha256_file(&serve.join(&asset)).unwrap();
        std::fs::write(serve.join("SHA256SUMS"), format!("{sum}  {asset}\n")).unwrap();
        let bin = r.join("bin"); std::fs::create_dir_all(&bin).unwrap();
        // curl -fsSL -o OUT URL: the file of that name from serve/ (fails like curl -f for anything else)
        // a HEAD (-fsSIL) answers with the file's size; a serve/FAILAT file (<bytes>) stops a download there (a partial file and exit 18, as curl does)
        exe(&bin.join("curl"), &format!("#!/bin/sh\nhead=; case \"$*\" in *-fsSIL*) head=1;; esac\nwhile [ $# -gt 1 ]; do [ \"$1\" = -o ] && out=$2; shift; done\nf={}/$(basename \"$1\")\n[ -f \"$f\" ] || exit 22\nif [ -n \"$head\" ]; then echo 'HTTP/2 302'; echo 'content-length: 0'; echo; echo 'HTTP/2 200'; echo \"Content-Length: $(wc -c <\"$f\")\"; exit 0; fi\necho x >>\"$f.calls\"\nif [ -f {0}/FAILAT ] && [ \"$(basename \"$f\")\" != SHA256SUMS ]; then head -c \"$(cat {0}/FAILAT)\" \"$f\" >\"$out\"; exit 18; fi\ncp \"$f\" \"$out\"\n", serve.display()).replace("{0}", &serve.display().to_string()));
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        (Package { platform: plat, version: v, release: leak(format!("backplane-kicad-v{v}")), asset: leak(asset), sha256: leak(sum), format: "tar.gz", cli: "bin/kicad-cli", size: 0, caps: &[], min_os: &[] }, bin)
    }
    // ---- the fetch in Rust ----
    #[cfg(unix)] fn sysdirs(bin: &Path) -> Vec<PathBuf> { vec![bin.to_path_buf(), "/usr/bin".into(), "/bin".into()] }
    #[cfg(unix)] fn fetch_run(r: &Path, p: &Package, dirs: &[PathBuf]) -> (Result<PathBuf, String>, Vec<String>) {
        let t = match tools_in(false, None, dirs) { Ok(t) => t, Err(e) => return (Err(e), vec![]) };
        let mut steps = vec![];
        let got = rt().block_on(fetch(&t, "https://x/r/", &r.join("home/kicad"), p, &r.join("log"), &mut |l| steps.push(l), &mut |_| {}));
        (got, steps)
    }
    #[cfg(unix)] #[test] fn automatic_upgrade_uses_only_managed_same_line_and_holds_discovery() {
        use crate::files::kicad::ipc::{Places, pick, candidates};
        let r = tmp("auto"); let (p, bin) = fixture_v(&r, false, "0.0.1-bp.10");
        let parent = r.join("home/kicad");
        let old = parent.join("0.0.1-bp.9");
        std::fs::create_dir_all(old.join("bin")).unwrap();
        exe(&old.join(p.cli), "#!/bin/sh\necho old\n");
        std::fs::write(old.join("manifest.json"), r#"{"version":"0.0.1-bp.9"}"#).unwrap();
        let places = Places { install: parent.clone(), hub_home: r.join("home"), data: r.to_string(), ..Default::default() };
        let current = || pick(candidates(&places));
        let env = current();
        assert!(managed_upgrade(&places, &env, &p));
        assert!(!managed_upgrade(&Places { setting: Some(env.cli.clone()), ..places.clone() }, &env, &p));
        assert!(!managed_upgrade(&Places { env_cli: Some(env.cli.clone().into()), ..places.clone() }, &env, &p));
        assert!(!managed_upgrade(&places, &super::super::ipc::Env { cli: "/usr/bin/kicad-cli".into(), ..env.clone() }, &p));
        assert!(!managed_upgrade(&places, &env, &LINUX));
        let gate = crate::update::bundles::Hold::new(parent.join(p.version)).unwrap();
        let (result, steps) = fetch_run(&r, &p, &sysdirs(&bin));
        result.unwrap();
        assert!(steps.iter().any(|s| s.contains("Testing")));
        assert_eq!(current().cli, env.cli);
        drop(gate);
        assert_eq!(current().version, p.version);
        assert!(!managed_upgrade(&places, &current(), &p));
        assert!(old.join(p.cli).is_file());
    }
    #[cfg(unix)] #[test] fn regular_kicad_never_auto_upgrades_to_blood_but_blood_to_blood_does() {
        use crate::files::kicad::ipc::{Places, Env};
        let r = tmp("blood-auto");
        let parent = r.join("home/kicad");
        let places = Places { install: parent.clone(), hub_home: r.join("home"), data: r.to_string(), ..Default::default() };
        let k13 = Env {
            cli: parent.join("10.99.0-bp.13.6/bin/kicad-cli").to_string_lossy().into(),
            status: "ok".into(),
            version: "10.99.0-bp.13.6".into(),
            ..Default::default()
        };
        let reg_ver = LINUX.version;
        let k17 = Env {
            cli: parent.join(format!("{reg_ver}/bin/kicad-cli")).to_string_lossy().into(),
            status: "ok".into(),
            version: reg_ver.into(),
            ..Default::default()
        };
        // Regular -> regular stays automatic (13.6 -> current regular pin), regardless of DEFAULT_BLOOD / OFFER_BLOOD
        assert_eq!(resolve_install_target(false, true, None, Some(&LINUX), Some(&LINUX_BLOOD), false), Ok(Some(&LINUX)));
        assert_eq!(resolve_install_target(false, true, None, Some(&LINUX), Some(&LINUX_BLOOD), true), Ok(Some(&LINUX)));
        assert!(managed_upgrade(&places, &k13, &LINUX));
        // Regular -> Blood is NEVER automatic
        assert!(!managed_upgrade(&places, &k17, &LINUX_BLOOD));
        // Strip above the pane NEVER offers 18.0 to a current regular user under either pin
        assert!(update_offer_os(Some(&LINUX), "ok", reg_ver, &[], "linux").is_none());
        assert!(update_offer_os(Some(&LINUX_BLOOD), "ok", reg_ver, &[], "linux").is_none());
        // Backplane-eCAD 18.1 is offered its own line's pin, which the regular pin never was (17.x is not newer)
        assert!(update_offer_os(Some(&LINUX), "ok", "10.99.0-bp.18.1", &[], "linux").is_none());
        let o18 = update_offer_os(Some(&LINUX_BLOOD), "ok", "10.99.0-bp.18.1", &[], "linux").expect("18.1 is offered the pinned eCAD");
        assert_eq!((o18["to"].as_str(), o18["stock"].as_bool()), (Some(LINUX_BLOOD.version), Some(false)));
        assert_eq!(o18["reason"], format!("Backplane-eCAD {} is available.", LINUX_BLOOD.version));
        assert!(update_offer_os(Some(&LINUX_BLOOD), "ok", LINUX_BLOOD.version, &[], "linux").is_none(), "the pinned one is offered nothing");
        let k181 = Env { cli: parent.join("10.99.0-bp.18.1/bin/blood-kicad-cli").to_string_lossy().into(), status: "ok".into(), version: "10.99.0-bp.18.1".into(), ..Default::default() };
        assert_eq!(line_package(&k181).map(|p| p.version), blood_package().map(|p| p.version));
        assert_eq!(line_package(&k17).map(|p| p.version), package().map(|p| p.version));
        assert!(refusal(&k181.cli, "ok", "10.99.0-bp.18.1", true, false, Some(&LINUX_BLOOD)).is_none(), "and its Update press is taken");
        // Regular 13.6 on regular default offers the pinned regular version in the strip
        assert_eq!(update_offer_os(Some(&LINUX), "ok", "10.99.0-bp.13.6", &[], "linux").unwrap()["to"], reg_ver);
        // A newer regular pin over a runtime that already has every named bp.13 capability still carries a non-empty reason
        let full_caps: Vec<String> = ["embedded", "drc-zone-guard", "routing-plan", "plan-keys", "no-load-migration", "global-tables-seeded"].iter().map(|c| c.to_string()).collect();
        let o_full = update_offer_os(Some(&LINUX), "ok", "10.99.0-bp.13.6", &full_caps, "linux").expect("bp.13.6 is offered current regular pin");
        assert_eq!(o_full["reason"].as_str(), Some(format!("Backplane KiCad {reg_ver} is available.").as_str()), "{o_full}");
        // Race guard: strip offered 13.6 -> current regular pin, auto-update finished first, user presses Update -> NEVER installs Blood
        let target_no_ver = resolve_install_target(false, false, None, Some(&LINUX), Some(&LINUX_BLOOD), true).unwrap();
        assert_eq!(target_no_ver, Some(&LINUX));
        assert!(refusal(&k17.cli, "ok", reg_ver, true, false, target_no_ver).is_some(), "older client with no version is refused once current regular pin is installed, never switched to Blood");
        let target_17 = resolve_install_target(false, false, Some(reg_ver), Some(&LINUX), Some(&LINUX_BLOOD), true).unwrap();
        assert_eq!(target_17, Some(&LINUX));
        assert!(refusal(&k17.cli, "ok", reg_ver, true, false, target_17).is_some());
        // Stale offered version -> rejected, never falls back to Blood
        assert!(resolve_install_target(false, false, Some("10.99.0-bp.13.6"), Some(&LINUX), Some(&LINUX_BLOOD), true).is_err());
        // OFFER_BLOOD = false refuses an explicit request for the pinned Blood; OFFER_BLOOD = true accepts it
        assert!(resolve_install_target(false, false, Some(LINUX_BLOOD.version), Some(&LINUX), Some(&LINUX_BLOOD), false).is_err());
        assert_eq!(resolve_install_target(false, false, Some(LINUX_BLOOD.version), Some(&LINUX), Some(&LINUX_BLOOD), true), Ok(Some(&LINUX_BLOOD)));
        // Blood 18.1 -> Blood 18.2 stays automatic even when regular is default and OFFER_BLOOD is false; Blood 18.1 -> regular 17.3 NEVER happens
        assert_eq!(resolve_install_target(true, true, None, Some(&LINUX), Some(&LINUX_BLOOD), false), Ok(Some(&LINUX_BLOOD)));
        let b18_dir = parent.join("10.99.0-bp.18.1");
        std::fs::create_dir_all(b18_dir.join("bin")).unwrap();
        std::fs::write(b18_dir.join("manifest.json"), r#"{"version":"10.99.0-bp.18.1","engineVersion":"10.99.0-bp.17.4+blood","engine":"blood"}"#).unwrap();
        let b18 = Env {
            cli: b18_dir.join("bin/blood-kicad-cli").to_string_lossy().into(),
            root: b18_dir.to_string_lossy().into(),
            status: "ok".into(),
            version: "10.99.0-bp.17.4+blood".into(),
            ..Default::default()
        };
        let b18_2 = LINUX_BLOOD;
        assert!(managed_upgrade(&places, &b18, &b18_2));
        assert!(!managed_upgrade(&places, &b18, &LINUX));
        // After Go back (legacy set) with 17.2 and 18.0 on disk, start_install sees 17.2 (not 18.0):
        // explicit Update KiCad to 17.3 is allowed, and automatic updates follow 17.x rather than Blood.
        let r_leg = tmp("legacy-upd");
        let h_leg = r_leg.join("home");
        let p_leg = h_leg.join("kicad");
        let d172 = p_leg.join("10.99.0-bp.17.2");
        let d180 = p_leg.join("10.99.0-bp.18.0");
        std::fs::create_dir_all(d172.join("bin")).unwrap();
        std::fs::create_dir_all(d180.join("bin")).unwrap();
        #[cfg(unix)] {
            exe(&d172.join("bin/kicad-cli"), "#!/bin/sh\necho 10.99.0-bp.17.2\n");
            exe(&d180.join("bin/blood-kicad-cli"), "#!/bin/sh\necho 10.99.0-bp.17.4\n");
            std::fs::write(d172.join("manifest.json"), r#"{"version":"10.99.0-bp.17.2"}"#).unwrap();
            std::fs::write(d180.join("manifest.json"), r#"{"version":"10.99.0-bp.18.0","engineVersion":"10.99.0-bp.17.4+blood","engine":"blood"}"#).unwrap();
            let places_leg = super::super::ipc::Places {
                hub_home: h_leg.clone(),
                install: p_leg.clone(),
                data: r_leg.join("data").to_string_lossy().into(),
                ..Default::default()
            };
            let env_leg = super::super::ipc::pick(candidates_for_engine(&places_leg, "legacy"));
            let ver_leg = super::super::ipc::package_version(&env_leg);
            assert_eq!(ver_leg, "10.99.0-bp.17.2", "legacy prefers regular 17.2 over 18.0 on disk");
            assert!(!is_blood_env(&env_leg));
            assert_eq!(resolve_install_target(is_blood_env(&env_leg), false, Some(reg_ver), Some(&LINUX), Some(&LINUX_BLOOD), false), Ok(Some(&LINUX)));
            assert!(refusal(&env_leg.cli, &env_leg.status, &ver_leg, true, false, Some(&LINUX)).is_none(), "17.2 -> current regular pin update allowed under legacy");
            assert_eq!(resolve_install_target(is_blood_env(&env_leg), true, None, Some(&LINUX), Some(&LINUX_BLOOD), false), Ok(Some(&LINUX)));
            assert!(managed_upgrade(&places_leg, &env_leg, &LINUX));
            assert!(!managed_upgrade(&places_leg, &env_leg, &b18_2));
        }
        // On Blood 18.0 with regular default, no offer to downgrade to 17.3
        assert!(update_offer_os(Some(&LINUX), "ok", "10.99.0-bp.18.0", &[], "linux").is_none());
    }

    #[cfg(unix)] #[test] fn round_trip_17_to_18_go_back_use_new_and_restart() {
        // these name a KiCad ahead of the ones installed here, and an agent's shell has the first: once more without them
        const NAMED: [&str; 2] = ["BACKPLANE_KICAD_CLI", "BACKPLANE_KICAD_ENGINE"];
        if NAMED.iter().any(|k| std::env::var_os(k).is_some()) {
            let mut again = std::process::Command::new(std::env::current_exe().unwrap());
            for k in NAMED { again.env_remove(k); }
            let name = std::thread::current().name().unwrap().to_string();
            let out = again.args([name.as_str(), "--exact", "--nocapture"]).output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        rt().block_on(async {
            let r = tmp("roundtrip");
            let home = r.join("home");
            let parent = home.join("kicad");
            let start_hub = || {
                let cfg = crate::hub::Cfg { home: home.clone(), version: "0.0.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
                Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) }))
            };
            // 1. Start on regular 17.3 on disk
            let d17 = parent.join("10.99.0-bp.17.3");
            std::fs::create_dir_all(d17.join("bin")).unwrap();
            exe(&d17.join("bin/kicad-cli"), "#!/bin/sh\necho 10.99.0-bp.17.3\n");
            std::fs::write(d17.join("manifest.json"), r#"{"version":"10.99.0-bp.17.3"}"#).unwrap();
            let hub = start_hub().await.unwrap();
            assert_eq!(legacy_on_disk(&home).as_deref(), Some("10.99.0-bp.17.3"));
            assert_eq!(blood_on_disk(&home), None);
            let e1 = super::super::ipc::runtime(&hub).await;
            assert!(e1.cli.ends_with("10.99.0-bp.17.3/bin/kicad-cli"), "step 1: {}", e1.cli);

            // 2. Install 18.0 beside 17.3 (17.3 stays on disk)
            let d18 = parent.join("10.99.0-bp.18.0");
            std::fs::create_dir_all(d18.join("bin")).unwrap();
            exe(&d18.join("bin/blood-kicad-cli"), "#!/bin/sh\necho 10.99.0-bp.17.4\n");
            std::fs::write(d18.join("manifest.json"), r#"{"version":"10.99.0-bp.18.0","engineVersion":"10.99.0-bp.17.4+blood","engine":"blood"}"#).unwrap();
            assert_eq!(legacy_on_disk(&home).as_deref(), Some("10.99.0-bp.17.3"));
            assert_eq!(blood_on_disk(&home).as_deref(), Some("10.99.0-bp.18.0"));
            let e2 = super::super::ipc::runtime(&hub).await;
            assert!(e2.cli.ends_with("10.99.0-bp.18.0/bin/blood-kicad-cli"), "step 2: {}", e2.cli);

            // 3. Go back via the Settings action -> setting.set kicad.engine=legacy -> picks 17.3
            let out_back = crate::present::settings::act("h", &json!({"rid": 1, "drafts": {}}), "setting", "kicad.engine=legacy").unwrap();
            let cmd_back: serde_json::Value = serde_json::from_str(out_back.cmds[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(cmd_back["m"], "setting.set");
            hub.commit(&json!({"$":"SettingSet","key":cmd_back["p"]["key"],"value":cmd_back["p"]["value"],"at":1})).await.unwrap();
            let e3 = super::super::ipc::runtime(&hub).await;
            assert!(e3.cli.ends_with("10.99.0-bp.17.3/bin/kicad-cli"), "step 3 (go back): {}", e3.cli);

            // 4. Use the new KiCad via the Settings action -> setting.set kicad.engine=auto -> picks 18.0 without re-downloading
            let out_fwd = crate::present::settings::act("h", &json!({"rid": 2, "drafts": {}}), "setting", "kicad.engine=auto").unwrap();
            let cmd_fwd: serde_json::Value = serde_json::from_str(out_fwd.cmds[0]["text"].as_str().unwrap()).unwrap();
            hub.commit(&json!({"$":"SettingSet","key":cmd_fwd["p"]["key"],"value":cmd_fwd["p"]["value"],"at":2})).await.unwrap();
            let e4 = super::super::ipc::runtime(&hub).await;
            assert!(e4.cli.ends_with("10.99.0-bp.18.0/bin/blood-kicad-cli"), "step 4 (use new): {}", e4.cli);

            // 5. Real hub restart keeps auto (18.0); switching to legacy and restarting keeps legacy (17.3)
            drop(hub);
            let hub2 = start_hub().await.unwrap();
            let e5 = super::super::ipc::runtime(&hub2).await;
            assert!(e5.cli.ends_with("10.99.0-bp.18.0/bin/blood-kicad-cli"), "step 5 (restart auto): {}", e5.cli);
            hub2.commit(&json!({"$":"SettingSet","key":"kicad.engine","value":"legacy","at":3})).await.unwrap();
            drop(hub2);
            let hub3 = start_hub().await.unwrap();
            let e6 = super::super::ipc::runtime(&hub3).await;
            assert!(e6.cli.ends_with("10.99.0-bp.17.3/bin/kicad-cli"), "step 6 (restart legacy): {}", e6.cli);
        });
    }
    #[cfg(unix)] #[test] fn a_pinned_download_restarts_past_the_end_and_verifies_at_the_end() {
        for oversized in [false, true] {
            let r = tmp("rf-pinned"); let (mut p, bin) = fixture(&r, false);
            let pkg = partial(&r.join("home/kicad"), &p);
            std::fs::create_dir_all(pkg.parent().unwrap()).unwrap();
            let mut bytes = std::fs::read(r.join("serve").join(p.asset)).unwrap();
            p.size = bytes.len() as u64;
            if oversized { bytes.push(0); }
            std::fs::write(&pkg, bytes).unwrap();
            // A server without HEAD or range support. Any attempt to resume a nonempty file fails.
            exe(&bin.join("curl"), &format!(r#"#!/bin/sh
case "$*" in *-fsSIL*) exit 22;; esac
while [ $# -gt 1 ]; do [ "$1" = -o ] && out=$2; shift; done
[ ! -s "$out" ] || exit 33
cp "{}/$(basename "$1")" "$out"
"#, r.join("serve").display()));
            let (got, steps) = fetch_run(&r, &p, &sysdirs(&bin));
            assert!(got.is_ok(), "{got:?}");
            assert_eq!(steps[0].contains("already downloaded"), !oversized);
        }
    }
    #[cfg(unix)] #[test] fn the_rust_fetch_installs_a_checked_package_and_says_each_step() {
        let r = tmp("rf-ok"); let (p, bin) = fixture(&r, false);
        let (got, steps) = fetch_run(&r, &p, &sysdirs(&bin));
        let parent = r.join("home/kicad");
        assert_eq!(got, Ok(parent.join("0.0.1-bp.1")));
        assert_eq!(steps.iter().filter(|s| !s.contains(": ")).cloned().collect::<Vec<_>>(), [format!("Downloading {}", p.asset), "Checking the checksum".into(), "Unpacking".into(), format!("Installed in {}/0.0.1-bp.1", parent.display())]);
        assert!(parent.join("0.0.1-bp.1/bin/kicad-cli").is_file());
        let left: Vec<_> = std::fs::read_dir(&parent).unwrap().flatten().map(|e| e.file_name()).collect(); assert_eq!(left.len(), 1, "no stage or lock is left: {left:?}");
        assert_eq!(crate::files::kicad::ipc::read_runtime(&parent.join("0.0.1-bp.1/bin/kicad-cli")).version, "0.0.1-bp.1");
        let (again, _) = fetch_run(&r, &p, &sysdirs(&bin)); assert!(again.unwrap_err().contains("already exists; the installation there is kept"));
        assert!(std::fs::read_to_string(r.join("log")).unwrap().contains("Checking the checksum"), "the steps are in the log as before");
    }
    // ---- Windows' zip, unpacked in-process ----
    /// A zip of `entries` (name, bytes, a link when Some(target)); stored (not deflated) when `stored`, so a test can corrupt a file's bytes.
    fn zip_of(to: &Path, entries: &[(&str, &[u8])], links: &[(&str, &str)], stored: bool) {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::fs::File::create(to).unwrap());
        let o = zip::write::SimpleFileOptions::default().compression_method(if stored { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated });
        for (n, b) in entries { if n.ends_with('/') { w.add_directory(*n, o).unwrap() } else { w.start_file(*n, o).unwrap(); w.write_all(b).unwrap() } }
        for (n, t) in links { w.add_symlink(*n, *t, o).unwrap() }
        w.finish().unwrap();
    }
    fn win_runtime(root: &str, v: &str) -> Vec<(String, Vec<u8>)> {
        vec![(format!("{root}/"), vec![]), (format!("{root}/bin/kicad-cli.exe"), b"MZ\x90\0 a PE stand-in".to_vec()),
             (format!("{root}/manifest.json"), format!(r#"{{"version": "{v}", "platform": "windows-x86_64"}}"#).into_bytes()),
             (format!("{root}/share/backplane/api.desc"), b"x".to_vec()), (format!("{root}/share/kicad/big.bin"), vec![7u8; 3 << 20])]
    }
    #[test] fn a_zip_unpacks_here_and_anything_climbing_out_or_linking_is_refused() {
        let r = tmp("rf-zip"); let root = "backplane-kicad-windows-x86_64-0.0.1-bp.1";
        let ents = win_runtime(root, "0.0.1-bp.1"); let e: Vec<(&str, &[u8])> = ents.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        zip_of(&r.join("ok.zip"), &e, &[], false);
        let out = r.join("out"); std::fs::create_dir(&out).unwrap();
        assert_eq!(unzip(&r.join("ok.zip"), root, &out), Ok(()));
        assert_eq!(std::fs::read(out.join(root).join("share/kicad/big.bin")).unwrap(), vec![7u8; 3 << 20]);
        assert!(std::fs::read(out.join(root).join("bin/kicad-cli.exe")).unwrap().starts_with(b"MZ"));
        // each refused before anything is written
        let bad = |name: &str, extra: &[(&str, &[u8])], links: &[(&str, &str)], why: &str| {
            let z = r.join(format!("{name}.zip")); let mut e2 = e.clone(); e2.extend_from_slice(extra); zip_of(&z, &e2, links, false);
            let o = r.join(name); std::fs::create_dir(&o).unwrap();
            let got = unzip(&z, root, &o).unwrap_err(); assert!(got.contains(why), "{name}: {got}");
            assert!(!r.join("evil").exists(), "{name}: nothing outside");
        };
        bad("dotdot", &[(&format!("{root}/../../evil"), b"x")], &[], "Unsafe runtime archive path");
        bad("backslash", &[(&format!("{root}\\..\\..\\evil"), b"x")], &[], "Unsafe runtime archive path");
        bad("drive", &[("C:/evil", b"x")], &[], "Unsafe runtime archive path");
        bad("absolute", &[("/evil", b"x")], &[], "Unsafe runtime archive path");
        bad("root", &[("another-root/evil", b"x")], &[], "Unexpected runtime archive root");
        bad("link", &[], &[(&format!("{root}/bin/out"), "../../../evil")], "Unsafe link in the KiCad archive");
        // Windows: two names one file there, a device name, a name Windows trims
        bad("case", &[(&format!("{root}/BIN/kicad-cli.exe"), b"x")], &[], "differ only in case");
        bad("case2", &[(&format!("{root}/Manifest.json"), b"x")], &[], "differ only in case");
        for (k, dev) in ["CON", "nul.txt", "com1", "LPT9.dll", "aux.", "x "].iter().enumerate() {
            bad(&format!("dev{k}"), &[(&format!("{root}/share/{dev}"), b"x")], &[], "A name Windows reserves");
        }
        bad("devdir", &[(&format!("{root}/Prn/a"), b"x")], &[], "A name Windows reserves");
        assert!(!windows_reserved("console.txt") && !windows_reserved("com10") && !windows_reserved("nullable.h") && !windows_reserved("lpt"));
        // more than the cap, refused before anything is written
        let o = r.join("cap"); std::fs::create_dir(&o).unwrap();
        assert!(unzip_capped(&r.join("ok.zip"), root, &o, 1 << 20).unwrap_err().contains("more than the 1 MB allowed"));
        assert_eq!(std::fs::read_dir(&o).unwrap().count(), 0, "nothing written");
        // a file whose bytes changed after it was written (its CRC no longer matches) is not taken
        zip_of(&r.join("crc.zip"), &[(&format!("{root}/manifest.json"), b"0123456789abcdef")], &[], true);
        let mut b = std::fs::read(r.join("crc.zip")).unwrap(); let at = b.windows(16).position(|w| w == b"0123456789abcdef").unwrap(); b[at] = b'X'; std::fs::write(r.join("crc.zip"), b).unwrap();
        let o = r.join("crc"); std::fs::create_dir(&o).unwrap();
        assert!(unzip(&r.join("crc.zip"), root, &o).unwrap_err().contains("Could not unpack KiCad"));
    }
    #[cfg(unix)] #[test] fn the_rust_fetch_refuses_a_wrong_digest_or_manifest_and_leaves_nothing() {
        let r = tmp("rf-bad"); let (mut p, bin) = fixture(&r, false); p.sha256 = "0000000000000000000000000000000000000000000000000000000000000000";
        let (got, _) = fetch_run(&r, &p, &sysdirs(&bin)); assert_eq!(got, Err("KiCad archive checksum mismatch (the download was removed; Try again downloads it anew)".into()));
        assert_eq!(std::fs::read_dir(r.join("home/kicad")).unwrap().count(), 0, "the stage and the lock are gone");
        let r = tmp("rf-man"); let (p, bin) = fixture(&r, true);
        let (got, _) = fetch_run(&r, &p, &sysdirs(&bin)); assert_eq!(got, Err("KiCad manifest version mismatch".into()));
        assert!(!r.join("home/kicad/0.0.1-bp.1").exists());
    }
    #[test] fn a_download_resumes_and_retries() {
        let a = get_args(&Getter::Curl("/c".into()), "https://h/f", Path::new("/t/f")).join(" ");
        assert!(a.contains("-C - ") && a.contains("--retry 2") && a.contains("--speed-limit 1024 --speed-time 30") && a.contains("--connect-timeout 30") && a.contains("--proto =https") && a.ends_with("-o /t/f https://h/f"), "{a}");
        assert_eq!(get_args(&Getter::Wget("/w".into()), "https://h/f", Path::new("/t/f")).join(" "), "-q --https-only -c --tries=3 --waitretry=2 --connect-timeout=30 --read-timeout=30 -O /t/f https://h/f");
    }
    #[cfg(unix)] #[test] fn a_link_out_of_the_runtime_is_refused() {
        let r = tmp("rf-link"); let rt_ = r.join("u/root"); std::fs::create_dir_all(rt_.join("lib")).unwrap();
        std::os::unix::fs::symlink("libx.so.1", rt_.join("lib/libx.so")).unwrap(); std::os::unix::fs::symlink("lib", rt_.join("bin")).unwrap(); std::os::unix::fs::symlink("../lib/libx.so.1", rt_.join("lib/up")).unwrap();
        assert_eq!(links_inside(&r.join("u"), &rt_), Ok(()));
        std::os::unix::fs::symlink("../../../etc", rt_.join("lib/out")).unwrap();
        assert!(links_inside(&r.join("u"), &rt_).unwrap_err().starts_with("Unsafe link"));
    }
    #[cfg(unix)] #[test] fn a_lock_left_by_a_gone_hub_is_taken_over_and_a_live_one_is_not() {
        let r = tmp("rf-lock"); let parent = r.join("k"); let lock = parent.join(".install-1.lock"); std::fs::create_dir_all(&lock).unwrap();
        std::fs::write(lock.join("pid"), std::process::id().to_string()).unwrap();
        assert!(take_lock(&parent, "1").err().unwrap().starts_with("Another KiCad installation is active"));
        std::fs::write(lock.join("pid"), "999999999").unwrap(); let old = parent.join(".install-999999999-100");
        let other = take_lock(&parent, "2").unwrap();
        let live = parent.join(format!(".install-{}-101", std::process::id()));
        for d in [&old, &live, &parent.join(".install-old")] { std::fs::create_dir(d).unwrap(); }
        let h = take_lock(&parent, "1").expect("a dead holder's lock is taken over");
        assert!(!old.exists(), "its stage is gone");
        assert!(live.is_dir() && other.lock.is_dir(), "the other version can finish unpacking");
        assert!(parent.join(".install-old").exists(), "unrecognized directory");
        drop(h); assert!(!lock.exists());
    }

    /// Several at a dead lock at once: one has it, and its stage stays.
    #[cfg(unix)] #[test] fn a_dead_lock_is_taken_over_by_one_of_several() {
        let r = tmp("rf-many"); let parent = r.join("k"); let lock = parent.join(".install-1.lock"); let inside = std::sync::atomic::AtomicUsize::new(0);
        use std::sync::atomic::Ordering::SeqCst;
        for n in 0..200 {
            std::fs::create_dir_all(&lock).unwrap(); std::fs::write(lock.join("pid"), "999999999").unwrap();
            let gate = std::sync::Barrier::new(8);
            std::thread::scope(|s| for i in 0..8 { let (gate, parent, inside) = (&gate, &parent, &inside); s.spawn(move || {
                gate.wait();
                if let Ok(mut h) = take_lock(parent, "1") {
                    assert_eq!(inside.fetch_add(1, SeqCst), 0, "round {n}: two at once");
                    let stage = parent.join(format!(".install-s{i}")); std::fs::create_dir(&stage).unwrap(); h.stage = Some(stage.clone());
                    std::thread::sleep(std::time::Duration::from_millis(1)); assert!(stage.is_dir() && h.lock.is_dir(), "round {n}: cleared by another");
                    inside.fetch_sub(1, SeqCst); drop(h);
                }
            }); });
            assert!(std::fs::read_dir(&parent).unwrap().next().is_none(), "round {n}: nothing left");
        }
    }

    #[test] fn stock_kicad_and_cancelled_download_never_trigger_auto_install() {
        assert_eq!(decide(Some(&WINDOWS), "stock", "10.0.9", ""), Action::Offer);
        assert_eq!(decide(Some(&WINDOWS), "missing", "", ""), Action::Auto);
        assert_eq!(decide(Some(&WINDOWS), "missing", "", "cancelled"), Action::Offer);
        assert_eq!(decide(Some(&WINDOWS), "missing", "", "failed"), Action::Offer);
        let offer = update_offer_os(Some(&WINDOWS), "stock", "10.0.9", &[], "windows").expect("stock offer on windows");
        assert_eq!(offer["stock"], true);
        let reason = offer["reason"].as_str().unwrap();
        assert!(reason.contains("Stock KiCad 10.0.9 works for viewing and export"), "{reason}");
        assert!(reason.contains("Backplane's patched KiCad"), "{reason}");
        assert!(!reason.to_lowercase().contains("too old"), "{reason}");
        // Commit point prevents post-rename cancellation; cancellation before commit prevents commit.
        let cs_commit = CancelState::new();
        assert!(cs_commit.try_commit());
        assert!(cs_commit.is_committed());
        assert!(!cs_commit.cancel(), "cannot cancel after commit point");
        assert!(!cs_commit.is_cancelled());
        let cs_cancel = CancelState::new();
        assert!(cs_cancel.cancel());
        assert!(cs_cancel.is_cancelled());
        assert!(!cs_cancel.try_commit(), "cannot commit after cancellation");
        // Cancelled version suppresses automatic managed upgrades until a newer version or explicit retry.
        assert!(auto_suppressed("cancelled", WINDOWS.version));
        assert!(auto_suppressed(&format!("cancelled:{}", WINDOWS.version), WINDOWS.version));
        assert!(!auto_suppressed("cancelled:10.99.0-bp.17.2", WINDOWS.version));
        assert!(!auto_suppressed("", WINDOWS.version));
    }

    #[cfg(unix)] #[test] fn cancelling_tool_kills_descendant_holding_stdout_pipe() {
        let r = tmp("rf-cancel-desc");
        let prog = r.join("parent.sh");
        let pid_file = r.join("child.pid");
        let ready = r.join("child.ready");
        // Parent spawns a background descendant that inherits stdout and exits immediately; stdout stays open until killed.
        exe(&prog, &format!(
            "#!/bin/sh\nsleep 60 &\necho $! > {}\ntouch {}\nexit 0\n",
            pid_file.display(), ready.display()
        ));
        let cancel = CancelState::new();
        let cancel_trigger = cancel.clone();
        let ready_watch = ready.clone();
        let log = r.join("log");
        let res = rt().block_on(async {
            let trigger = tokio::spawn(async move {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while !ready_watch.is_file() && std::time::Instant::now() < deadline {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                assert!(ready_watch.is_file(), "descendant should have started");
                cancel_trigger.cancel();
            });
            let got = tool_with_cancel(&prog, &[], &log, || {}, Some(cancel.as_ref())).await;
            trigger.await.unwrap();
            got
        });
        assert_eq!(res, Err(CANCELLED_ERR.into()));
        let desc_pid: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        // Wait briefly for the kernel to reap the killed grandchild (which is reparented to init/subreaper after parent exits).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while crate::plat::proc::alive(desc_pid) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!crate::plat::proc::alive(desc_pid), "descendant process {desc_pid} holding stdout must be killed on cancel");
    }

    #[cfg(unix)] #[test] fn cancelling_fetch_kills_downloader_and_cleans_stage_and_partial() {
        let r = tmp("rf-cancel");
        let (p, _) = fixture_v(&r, false, "0.0.1-bp.9");
        let bin = r.join("slowbin"); std::fs::create_dir_all(&bin).unwrap();
        let pid_file = r.join("curl.pid");
        let started = r.join("curl.started");
        exe(&bin.join("curl"), &format!(
            "#!/bin/sh\ncase \"$*\" in *-fsSIL*) echo 'HTTP/2 200'; echo 'Content-Length: 1000000'; exit 0;; esac\nwhile [ $# -gt 1 ]; do [ \"$1\" = -o ] && out=$2; shift; done\necho $$ > {}\nprintf partial > \"$out\"\ntouch {}\nsleep 60\n",
            pid_file.display(), started.display()
        ));
        let t = tools_in(false, None, &sysdirs(&bin)).unwrap();
        let cancel = CancelState::new();
        let cancel_trigger = cancel.clone();
        let started_watch = started.clone();
        let parent = r.join("home/kicad");
        let log = r.join("log");
        let res = rt().block_on(async {
            let trigger = tokio::spawn(async move {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while !started_watch.is_file() && std::time::Instant::now() < deadline {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                assert!(started_watch.is_file(), "stand-in curl should have started");
                cancel_trigger.cancel();
            });
            let got = fetch_with_cancel(&t, "https://x/r/", &parent, &p, &log, &mut |_| {}, &mut |_| {}, Some(cancel)).await;
            trigger.await.unwrap();
            got
        });
        assert_eq!(res, Err(CANCELLED_ERR.into()));
        let child_pid: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        assert!(!crate::plat::proc::alive(child_pid), "downloader process {child_pid} must be terminated on cancel");
        assert!(!parent.join(p.version).exists(), "cancelled install must not move runtime into place");
        assert!(!partial(&parent, &p).exists(), "cancelled install removes partial download");
        assert!(!parent.join(format!(".install-{}.lock", p.version)).exists(), "lock removed on cancel");
    }

    #[test]
    fn managed_parent_honors_windows_prefix_and_builds_and_keeps_default() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| {
            pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string()).filter(|v| !v.is_empty())
        };
        let home = Path::new("/h/hub");
        let default_win = env(&[("LOCALAPPDATA", r"C:\Users\Some Name\AppData\Local")]);
        assert_eq!(managed_parent_in(true, &default_win, None, home), PathBuf::from(r"C:\Users\Some Name\AppData\Local\Backplane").join("kicad"));
        assert_eq!(managed_parent_in(true, &default_win, Some(r"D:\InstalledBP"), home), PathBuf::from(r"D:\InstalledBP").join("kicad"));
        let with_pfx = env(&[("LOCALAPPDATA", r"C:\Users\Some Name\AppData\Local"), ("BACKPLANE_PREFIX", r"E:\Backplane")]);
        assert_eq!(managed_parent_in(true, &with_pfx, Some(r"D:\InstalledBP"), home), PathBuf::from(r"E:\Backplane").join("kicad"));
        let bad_pfx = env(&[("LOCALAPPDATA", r"C:\Users\Some Name\AppData\Local"), ("BACKPLANE_PREFIX", "/e/Backplane")]);
        assert_eq!(managed_parent_in(true, &bad_pfx, None, home), PathBuf::from(r"C:\Users\Some Name\AppData\Local\Backplane").join("kicad"));
        assert_eq!(managed_parent_in(true, &env(&[]), None, home), home.join("kicad"));
        assert_eq!(managed_parent_in(false, &with_pfx, Some(r"D:\InstalledBP"), home), home.join("kicad"));
    }

    // ---- the real thing, for CI (windows-latest) and any machine with a network: `cargo test real_ -- --ignored --nocapture --test-threads=1` ----
    /// A hub on a temp home whose "user folder" is a temp folder with a space in its name (so Windows' %LOCALAPPDATA% and the home hold one too).
    async fn real_hub(name: &str) -> (Arc<Hub>, crate::plat::tmp::TempDir) {
        let root = crate::plat::tmp::dir(&format!("bp real {name}"));
        let user = root.join("Some Name"); let local = user.join("AppData").join("Local"); std::fs::create_dir_all(&local).unwrap();
        // SAFETY of the process env: these tests run one at a time (--test-threads=1) and nothing else reads them
        for (k, v) in [("HOME", &user), ("USERPROFILE", &user), ("LOCALAPPDATA", &local), ("XDG_DATA_HOME", &user.join(".local/share"))] { std::env::set_var(k, v); }
        std::env::set_var("BACKPLANE_KICAD_NO_SYSTEM", "1");
        let home = root.join("hub home"); std::fs::create_dir_all(&home).unwrap();
        let os = match std::env::consts::OS { "macos" => "darwin", o => o };
        let arch = match std::env::consts::ARCH { "x86_64" => "x64", "aarch64" => "arm64", a => a };
        let cfg = crate::hub::Cfg { home: home.clone(), version: "0.0.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: os.into(), arch: arch.into() };
        (Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap(), root)
    }
    async fn wait_state(hub: &Arc<Hub>, key: &str, tool: Option<&str>, secs: u64) -> (String, String) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        loop {
            let v: serde_json::Value = serde_json::from_str(hub.info_now()[key].as_str().unwrap_or("")).unwrap_or_default();
            let v = match tool { Some(t) => v[t].clone(), None => v };
            let (s, n) = (v["state"].as_str().unwrap_or("").to_string(), v["note"].as_str().unwrap_or("").to_string());
            if s == "done" || s == "failed" || std::time::Instant::now() > end { return (s, n) }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }
    /// kicad.install through the hub's own path with the real download and both checksums, then the hub reports status ok and the version.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)] #[ignore]
    async fn real_kicad_install_ends_with_status_ok() {
        let (hub, root) = real_hub("kicad").await;
        super::super::ipc::publish_cad(&hub).await;
        assert_eq!(hub.info_now()["kicad.status"], "missing", "a clean machine");
        let p = package().expect("a package for this runner");
        let parent = parent(&hub.cfg.home);
        if cfg!(windows) { assert!(parent.to_string_lossy().contains("Some Name") && parent.ends_with("Backplane/kicad"), "{parent:?}"); }
        install(&hub, true).await.expect("started");
        let (state, note) = wait_state(&hub, "kicad.install", None, 25 * 60).await;
        assert_eq!(state, "done", "{note}");
        let info = hub.info_now();
        assert_eq!(info["kicad.status"], "ok", "{info}"); assert_eq!(info["kicad.version"], p.version);
        assert!(parent.join(p.version).join(p.cli).is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
    /// Claude Code and Codex through setup's own installers; each then answers --version from where the hub looks for it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)] #[ignore]
    async fn real_agent_installs_answer_version() {
        let (hub, root) = real_hub("agents").await;
        for tool in ["claude", "codex"] {
            crate::settings::tools_install::start(&hub, tool, false, false, |_| Box::pin(async {})).await.expect("started");
            let (state, note) = wait_state(&hub, "onboard.installs", Some(tool), 15 * 60).await;
            assert_eq!(state, "done", "{tool}: {note}");
            let found = crate::agents::proc::Cli::from_env().resolve(tool).unwrap_or_else(|e| panic!("{tool}: {e}"));
            let out = std::process::Command::new(&found).arg("--version").output().unwrap();
            assert!(out.status.success(), "{tool} --version at {found:?}: {}", String::from_utf8_lossy(&out.stderr));
            println!("{tool}: {}", String::from_utf8_lossy(&out.stdout).trim());
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
