//! Install KiCad (0.14's `kicad-install` on Settings > CAD: core/kicad_install and server/kicad's `KiCad.install`). The published Backplane
//! KiCad for this hub's OS and architecture, downloaded from its GitHub release, checked against the digest pinned here and the release's
//! SHA256SUMS, unpacked beside the hub's data (`<home>/kicad/<version>`, where `ipc::runtime` looks) and only then moved into place.
//! Nothing privileged ever runs: no sudo, no package manager, nothing outside that folder, so there is no password to ask for.
//! `kicad.install {consent:true}` runs it detached (its own process group, its output into `<home>/kicad/.install.log`, so a hub
//! restart neither kills it nor leaves it half-placed) and says how it goes in the info key `kicad.install` (Settings > CAD's row).
//! It refuses without the person's consent, while one runs, on a hub with no published package, and when KiCad is already found.
use crate::hub::Hub;
use serde_json::json;
use std::{path::{Path, PathBuf}, process::Stdio, sync::{atomic::{AtomicBool, Ordering}, Arc}};

#[derive(Debug, PartialEq)]
pub struct Package { pub platform: &'static str, pub version: &'static str, pub release: &'static str, pub asset: &'static str, pub sha256: &'static str, pub format: &'static str, pub cli: &'static str, pub size: u64,
    /// The runtime's manifest capabilities, where the pin says them (a feed pin, `pins.rs`); empty for a compiled pin, whose gates go by its version.
    pub caps: &'static [&'static str],
    /// The oldest OS it starts on where the pin says it (a feed pin's `min_os`); empty: the platform's (`os_floor`).
    pub min_os: &'static [u32] }
// Keep a compatible Apple silicon runtime for Macs below the current build's deployment target.
const MAC_15: Package = Package { platform: "darwin-arm64", version: "10.99.0-bp.13.6", release: "backplane-kicad-v10.99.0-bp.13.6", asset: "backplane-kicad-darwin-arm64-10.99.0-bp.13.6.tar.gz", sha256: "bf8ac75a6e009dbe9941397ab3188901c25b2f3c1e123f128ce1f381f3723808", format: "tar.gz", cli: "bin/kicad-cli", size: 1118273079, caps: &[], min_os: &[15, 0] };
// scripts/kicad-pin.py updates one line per platform. The signed feed can supply a newer compatible pin.
pub const LINUX: Package = Package { platform: "linux-x86_64", version: "10.99.0-bp.17.3", release: "backplane-kicad-v10.99.0-bp.17.3", asset: "backplane-kicad-linux-x86_64-10.99.0-bp.17.3.tar.gz", sha256: "fedefdc866a843acd2247dcdd97b3a672cd6e8e1700bb20ccb75ec084d151623", format: "tar.gz", cli: "bin/kicad-cli", size: 1036206624, caps: &[], min_os: &[] };
// linux-aarch64 (#1871): no runtime with this asset is published yet. Until scripts/kicad-pin.py writes this line from one, its fields fail
// `check_package` and `pick` says none is published for this computer (NoPackage), as before.
pub const LINUX_ARM: Package = Package { platform: "linux-aarch64", version: "", release: "", asset: "", sha256: "PIN-ME", format: "tar.gz", cli: "bin/kicad-cli", size: 0, caps: &[], min_os: &[] };
pub const MAC: Package = Package { platform: "darwin-arm64", version: "10.99.0-bp.17.3", release: "backplane-kicad-v10.99.0-bp.17.3", asset: "backplane-kicad-darwin-arm64-10.99.0-bp.17.3.tar.gz", sha256: "2754b32f9f99739af60ed0e66f4a096ea7f379004aa5248059a7c6f8db84fa6d", format: "tar.gz", cli: "bin/kicad-cli", size: 1119681963, caps: &[], min_os: &[26, 0] };
pub const WINDOWS: Package = Package { platform: "windows-x86_64", version: "10.99.0-bp.17.3", release: "backplane-kicad-v10.99.0-bp.17.3", asset: "backplane-kicad-windows-x86_64-10.99.0-bp.17.3.zip", sha256: "ea8d926579529898c7a55d49b5aae3c924566ecee56d8522448025013bc337f4", format: "zip", cli: "bin/kicad-cli.exe", size: 877410300, caps: &[], min_os: &[] };
/// A package's download in words: "about 1.1 GB", "about 980 MB"; "about 1 GB" while its size is not known (a placeholder pin).
pub fn size_words(p: &Package) -> String {
    let mb = p.size >> 20;
    if mb == 0 { "about 1 GB".into() } else if mb >= 1000 { format!("about {:.1} GB", p.size as f64 / (1u64 << 30) as f64) } else { format!("about {mb} MB") }
}
/// Where the releases are (said in the consent note, and the script's download base).
pub const FROM: &str = "github.com/BackplaneWorks/Backplane_KiCad";

/// Install.pick: the package for an OS and architecture (Rust's names or uname's), None where none is published.
pub fn pick(os: &str, arch: &str) -> Option<&'static Package> {
    pick_on(os, arch, &os_version())
}
fn pick_on(os: &str, arch: &str, have: &str) -> Option<&'static Package> {
    let os = os.to_lowercase(); let arch = arch.to_lowercase();
    let os = if ["cygwin_nt-", "mingw64_nt-", "msys_nt-"].iter().any(|p| os.starts_with(p)) || os == "windows_nt" || os == "win32" { "windows".to_string() } else if os == "macos" { "darwin".into() } else { os };
    let arch = match arch.as_str() { "amd64" | "x64" => "x86_64", "aarch64" => "arm64", a => a };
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
/// Where installs go: the folder `ipc::runtime` searches newest first. Windows: %LOCALAPPDATA%\Backplane\kicad, because the hub's home is in the
/// roaming profile and a runtime of about a gigabyte does not belong there; everywhere else `<home>/kicad`.
pub fn parent(home: &Path) -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA");
    // a test never reads or writes the machine's own %LOCALAPPDATA%: only one the test made (under the tests' scratch, `real_hub`) counts, else
    // beside its temp home (Nov 19: onboard's kept-download test left a fake 3 MB download in the runner's real folder, and the next test's
    // failed install read as a paused one; on a developer's Windows it would have been continued by a real install)
    #[cfg(test)] let local = local.filter(|d| { let b = crate::plat::tmp::base(); let (d, b) = (crate::plat::fs::canonicalize(Path::new(d)).unwrap_or_else(|_| d.into()), crate::plat::fs::canonicalize(&b).unwrap_or(b)); d.starts_with(&b) });
    managed_parent(cfg!(windows), local.as_deref(), home)
}
pub fn managed_parent(windows: bool, local_app_data: Option<&std::ffi::OsStr>, home: &Path) -> PathBuf {
    match local_app_data.filter(|d| windows && !d.is_empty()) { Some(d) => Path::new(d).join("Backplane").join("kicad"), None => home.join("kicad") }
}
/// How many times its archive a runtime takes unpacked, for the free-space check before an install (no pin says its unpacked size; the
/// pin format is not changed for it). Measured Nov 21 on the bp.13.3 packages: macOS 4.11× (on disk, APFS), Linux 4.66×, Windows 4.73×
/// (its zip's file sizes): the largest, rounded up, for every platform.
pub const UNPACK_X: u64 = 5;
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
/// Windows (%LOCALAPPDATA%\Backplane\kicad). Pure.
pub fn folder_words(folder: &Path, user_home: Option<&Path>, windows: bool) -> String {
    let f = folder.to_string_lossy().to_string();
    if windows { return f }
    match user_home.and_then(|h| folder.strip_prefix(h).ok()) { Some(rest) if rest.as_os_str().is_empty() => "~".into(), Some(rest) => format!("~/{}", rest.to_string_lossy()), None => f }
}
/// Whether installing into Backplane's own folder needs an administrator's password: never, on every platform (`managed_parent` is the
/// person's own: %LOCALAPPDATA% on Windows, the hub's home elsewhere). The offer says "with no administrator password" only while this holds.
pub fn needs_admin(_os: &str) -> bool { false }
/// The offer at Edit when no KiCad is found (`status` "missing"): published in `kicad.update` as {missing, to, size, mb, folder, admin} (no `offer`: not an update)
/// for a package this computer has, or {missing, nopackage, words} when none is published for it; None when KiCad is not missing. The
/// client shows it only after the person's Edit press (kicad_update.rs); only its Install press installs. Pure.
pub fn missing_offer(p: Option<&Package>, status: &str, folder: &str, os: &str) -> Option<serde_json::Value> {
    if status != "missing" { return None }
    Some(match p {
        Some(p) => json!({"missing": true, "to": p.version, "size": size_words(p), "mb": p.size >> 20, "folder": folder, "admin": needs_admin(os)}),
        None => json!({"missing": true, "nopackage": true, "words": none_here()}),
    })
}
/// This computer in words, for "none is published for …".
pub fn this_computer() -> String { format!("{} {}", std::env::consts::OS, std::env::consts::ARCH) }

/// 0.14's install script (Install.script), with a line on stdout per step. Arguments come only from the catalog above, never a client.
/// It never unpacks over an existing runtime, holds a lock folder, stages beside the destination and removes the stage however it ends.
pub const SCRIPT: &str = r#"set -eu
parent=$1; platform=$2; version=$3; release=$4; asset=$5; pinned=$6; format=$7; cli=$8
fail() { echo "$*" >&2; exit 1; }
case "$platform:$format:$cli" in
  linux-x86_64:tar.gz:bin/kicad-cli|linux-aarch64:tar.gz:bin/kicad-cli|darwin-arm64:tar.gz:bin/kicad-cli|windows-x86_64:zip:bin/kicad-cli.exe) ;;
  *) fail 'No published Backplane KiCad package for this hub platform' ;;
esac
# Windows: the hub hands over a native path (C:\Users\Some Name\...): the shell works on its unix form, and every use below is quoted
case "$platform" in windows-*) parent=$(cygpath -u "$parent") || fail 'cygpath could not read the install folder' ;; esac
case "$version" in ''|*[!0-9A-Za-z.-]*) fail 'Invalid runtime version' ;; esac
[ "$release" = "backplane-kicad-v$version" ] || fail 'Invalid runtime release'
root=backplane-kicad-$platform-$version
[ "$asset" = "$root.$format" ] || fail 'Invalid runtime archive'
case "$pinned" in ''|*[!0-9a-f]*) fail 'Invalid pinned digest' ;; esac
[ "${#pinned}" -eq 64 ] || fail 'Invalid pinned digest'
# curl, else wget: a stock Ubuntu desktop has wget and no curl
if command -v curl >/dev/null 2>&1; then get() { curl --proto '=https' --tlsv1.2 -fsSL --connect-timeout 30 --speed-limit 1024 --speed-time 30 -o "$1" "$2"; }
elif command -v wget >/dev/null 2>&1; then get() { wget -q --https-only --connect-timeout=30 --read-timeout=30 -O "$1" "$2"; }
else fail 'curl or wget is needed to download KiCad, and neither was found'; fi
dir=$parent/$version
# Never unpack over an existing runtime (including an incomplete old install).
[ ! -e "$dir" ] && [ ! -L "$dir" ] || fail "$dir already exists; the installation there is kept. Set its path in Settings, CAD, or remove it and try again"
umask 077
mkdir -p "$parent" || fail "Could not make $parent"
lock=$parent/.install-$version.lock
mkdir "$lock" 2>/dev/null || fail 'Another KiCad installation is active; retry when it finishes'
stage=
cleanup() { if [ -n "$stage" ]; then rm -rf "$stage"; fi; rmdir "$lock"; }
trap cleanup 0
trap 'exit 1' 1 2 15
stage=$(mktemp -d "$parent/.install-XXXXXX")
pkg=$stage/$asset
base=https://github.com/BackplaneWorks/Backplane_KiCad/releases/download/$release/
case ${BACKPLANE_KICAD_FEED:-} in http://*|https://*) base=${BACKPLANE_KICAD_FEED%/}/;; esac
echo "Downloading $asset"
get "$pkg" "$base$asset" || fail "Could not download $base$asset"
get "$stage/SUMS" "${base}SHA256SUMS" || fail "Could not download ${base}SHA256SUMS"
echo 'Checking the checksum'
want=$(awk -v n="$asset" '{ f=$2; sub(/\r$/, "", f); sub(/^\*/, "", f); sub(/^\.\//, "", f); if (f==n) print $1 }' "$stage/SUMS")
if command -v sha256sum >/dev/null 2>&1; then
  got=$(sha256sum "$pkg" | cut -d' ' -f1)
else
  got=$(shasum -a 256 "$pkg" | cut -d' ' -f1)
fi
[ "$want" = "$got" ] && [ "$got" = "$pinned" ] || fail 'KiCad archive checksum mismatch'
magic=$(od -An -N4 -tx1 "$pkg" | tr -d ' \n')
mkdir "$stage/unpack"
echo 'Unpacking'
case "$format:$magic" in
  tar.gz:1f8b08*)
    tar -tzf "$pkg" > "$stage/members"
    while IFS= read -r member; do
      case "$member" in ./*) member=${member#./} ;; esac
      case "/$member/" in *'/../'*|*'/./'*) fail 'Unsafe runtime archive path' ;; esac
      case "$member" in "$root"|"$root/"*) ;; *) fail 'Unexpected runtime archive root' ;; esac
    done < "$stage/members"
    tar -xzf "$pkg" -C "$stage/unpack"
    ;;
  zip:504b0304*)
    # Windows ships PowerShell outside the packaged runtime PATH.
    powershell=$(cygpath -S)/WindowsPowerShell/v1.0/powershell.exe
    [ -x "$powershell" ] || fail 'Windows PowerShell is missing from the system directory'
    # Pass native paths as environment values, never interpolate shell text.
    BP_KICAD_ZIP=$(cygpath -w "$pkg") \
    BP_KICAD_OUT=$(cygpath -w "$stage/unpack") \
    BP_KICAD_ROOT=$root "$powershell" -NoProfile -NonInteractive -Command '
      $ErrorActionPreference="Stop"
      Add-Type -AssemblyName System.IO.Compression.FileSystem
      $zip=[IO.Compression.ZipFile]::OpenRead($env:BP_KICAD_ZIP)
      try {
        foreach($entry in $zip.Entries) {
          $n=$entry.FullName.Replace("\", "/")
          if (!$n.StartsWith($env:BP_KICAD_ROOT+"/", [StringComparison]::Ordinal) -or
              @($n.Split("/") | Where-Object {$_ -eq ".." -or $_ -eq "."}).Count -gt 0 -or
              $n.Contains(":")) { throw "Unsafe runtime archive path" }
        }
      } finally { $zip.Dispose() }
      Expand-Archive -LiteralPath $env:BP_KICAD_ZIP -DestinationPath $env:BP_KICAD_OUT -ErrorAction Stop
    '
    ;;
  *) fail 'KiCad archive header does not match its platform format' ;;
esac
runtime=$stage/unpack/$root
[ -f "$runtime/$cli" ] && [ -s "$runtime/manifest.json" ] && [ -s "$runtime/share/backplane/api.desc" ] || fail 'KiCad archive runtime layout is incomplete'
if [ "$platform" = windows-x86_64 ]; then
  [ "$(od -An -N2 -tx1 "$runtime/$cli" | tr -d ' \n')" = 4d5a ] || fail 'Windows KiCad CLI is not a PE executable'
else
  [ -x "$runtime/$cli" ] || fail 'KiCad launcher is not executable'
fi
tr -d '[:space:]' < "$runtime/manifest.json" > "$stage/manifest"
grep -Fq "\"version\":\"$version\"" "$stage/manifest" || fail 'KiCad manifest version mismatch'
grep -Fq "\"platform\":\"$platform\"" "$stage/manifest" || fail 'KiCad manifest platform mismatch'
[ ! -e "$dir" ] && [ ! -L "$dir" ] || fail 'Runtime destination appeared; existing installation preserved'
mv "$runtime" "$dir"
echo "Installed in $dir"
"#;

// ---- The fetch in Rust (Linux and macOS; Windows next): the same steps as SCRIPT, with no shell. The system's own downloader (curl, else wget;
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
/// The package's fields as SCRIPT checks them (they come only from the catalog, but a pin is a one-line change and is checked here too).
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
    let f = std::fs::File::open(zip).map_err(|e| format!("Could not read the KiCad archive: {e}"))?;
    let mut a = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("Could not read the KiCad archive: {e}"))?;
    let names: Vec<String> = (0..a.len()).map(|i| a.name_for_index(i).unwrap_or("").replace('\\', "/")).collect();
    members_ok(&names.join("\n"), root, true)?;
    names_ok_for_windows(&names)?;
    let mut total = 0u64;
    for i in 0..a.len() { total = total.saturating_add(a.by_index_raw(i).map_err(|e| format!("Could not read the KiCad archive: {e}"))?.size()); }
    if total > cap { return Err(format!("The KiCad archive would unpack to {} MB, more than the {} MB allowed", total >> 20, cap >> 20)) }
    for (i, n) in names.iter().enumerate() {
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
pub(crate) async fn tool(prog: &Path, args: &[String], log: &Path, mut tick: impl FnMut()) -> Result<String, String> {
    let out = std::fs::OpenOptions::new().create(true).append(true).open(log).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Net, prog);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::from(err));
    crate::plat::proc::own_group_tokio(&mut c);
    let from = std::fs::metadata(log).map_or(0, |m| m.len());
    let mut child = spawn_busy(&mut c).await.map_err(|e| format!("could not start {}: {e}", prog.display()))?;
    let mut so = child.stdout.take();
    let read = tokio::spawn(async move { let mut s = String::new(); if let Some(o) = so.as_mut() { let _ = tokio::io::AsyncReadExt::read_to_string(o, &mut s).await; } s });
    let status = loop { match tokio::time::timeout(std::time::Duration::from_secs(1), child.wait()).await { Ok(r) => break r.map_err(|e| e.to_string())?, Err(_) => tick() } };
    let text = read.await.unwrap_or_default(); drop(out);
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
async fn length(g: &Getter, url: &str) -> u64 {
    let (prog, args): (&Path, Vec<&str>) = match g { Getter::Curl(x) => (x, vec!["--proto", "=https", "--tlsv1.2", "-fsSIL", "--max-time", "20", url]), Getter::Wget(x) => (x, vec!["--spider", "-S", "--https-only", "--timeout=20", "--tries=1", url]) };
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Net, prog); c.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c.kill_on_drop(true);
    let Ok(child) = spawn_busy(&mut c).await else { return 0 };
    let Ok(Ok(o)) = tokio::time::timeout(std::time::Duration::from_secs(25), child.wait_with_output()).await else { return 0 };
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
                let pid: u32 = std::fs::read_to_string(lock.join("pid")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
                if pid != 0 && crate::plat::proc::alive(pid) { return Err("Another KiCad installation is active; retry when it finishes".into()) }
                if pid == 0 && std::fs::metadata(&lock).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map_or(false, |a| a.as_secs() < 3600) { return Err("Another KiCad installation is active; retry when it finishes".into()) }
                for e in std::fs::read_dir(parent).into_iter().flatten().flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.starts_with(".install-") && !n.ends_with(".lock") && e.path().is_dir() { let _ = std::fs::remove_dir_all(e.path()); } }
                let _ = std::fs::remove_dir_all(&lock);
            }
        }
    }
    Err("Another KiCad installation is active; retry when it finishes".into())
}
/// The fetch, step by step; each step's words go to `step` and the log, as SCRIPT's lines did. Ok(the installed folder).
pub async fn fetch(t: &Tools, base: &str, parent: &Path, p: &Package, log: &Path, step: &mut impl FnMut(String), bytes: &mut impl FnMut(Bytes)) -> Result<PathBuf, String> {
    check_package(p)?;
    let say = |step: &mut dyn FnMut(String), s: String| { if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) { let _ = std::io::Write::write_all(&mut f, format!("{s}\n").as_bytes()); } step(s) };
    let dir = parent.join(p.version);
    if dir.exists() || dir.symlink_metadata().is_ok() { return Err(format!("{} already exists; the installation there is kept. Set its path in Settings, CAD, or remove it and try again", dir.display())) }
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
    let total = length(&t.get, &url).await;
    let before = have(&pkg);
    // megabytes rounded as Bytes::words rounds them (the stop said 102, the continue said 101 for the same file)
    let mb = |b: u64| (b + (1 << 19)) >> 20;
    say(step, if total > 0 && before >= total { format!("Downloading {} (already downloaded)", p.asset) } else if before > 0 { format!("Downloading {} (continuing from {} MB)", p.asset, mb(before)) } else { format!("Downloading {}", p.asset) });
    let mut meter = Meter::default();
    bytes(meter.at(std::time::Instant::now(), before, total));
    // a download already whole (an earlier try ended after it) is not asked for again: a server answers a range past the end with an error
    if !(total > 0 && before == total) {
        let mut ok = Err(String::new());
        for _ in 0..3 { ok = tool(&gp, &get_args(&t.get, &url, &pkg), log, || bytes(meter.at(std::time::Instant::now(), have(&pkg), total))).await; if ok.is_ok() { break } tokio::time::sleep(std::time::Duration::from_secs(2)).await }
        if let Err(why) = ok {
            bytes(Bytes { done: have(&pkg), total, rate: 0, eta: 0 }); // the row's bar where it stopped (the failure carries these bytes)
            let got = have(&pkg);
            let at = if got == 0 { String::new() } else { format!(" at {}", Bytes { done: got, total, rate: 0, eta: 0 }.words().replace(" so far", "")) };
            return Err(format!("The download stopped{at} ({})", if why.is_empty() { "no answer".to_string() } else { why }))
        }
    }
    let got = have(&pkg); bytes(Bytes { done: got, total: total.max(got), rate: 0, eta: 0 });
    tool(&gp, &get_args(&t.get, &format!("{base}SHA256SUMS"), &sums), log, || {}).await.map_err(|_| format!("Could not download {base}SHA256SUMS"))?;
    say(step, "Checking the checksum".into());
    let want = sum_for(&std::fs::read_to_string(&sums).unwrap_or_default(), p.asset).unwrap_or_default();
    let pk = pkg.clone(); let got = tokio::task::spawn_blocking(move || sha256_file(&pk)).await.map_err(|e| e.to_string())??; // the digest
    if want != got || got != p.sha256 { let _ = std::fs::remove_file(&pkg); if let Some(d) = pkg.parent() { let _ = std::fs::remove_dir(d); } return Err("KiCad archive checksum mismatch (the download was removed; Try again downloads it anew)".into()) }
    let mut magic = [0u8; 4]; let _ = std::io::Read::read(&mut std::fs::File::open(&pkg).map_err(|e| e.to_string())?, &mut magic);
    let fmt_ok = match p.format { "tar.gz" => magic[..3] == [0x1f, 0x8b, 0x08], "zip" => magic == [0x50, 0x4b, 0x03, 0x04], _ => false };
    if !fmt_ok { return Err("KiCad archive header does not match its platform format".into()) }
    say(step, "Unpacking".into());
    let root = format!("backplane-kicad-{}-{}", p.platform, p.version);
    let unpack = stage.join("unpack"); std::fs::create_dir(&unpack).map_err(|e| e.to_string())?;
    if p.format == "zip" {
        let (z, r, u) = (pkg.clone(), root.clone(), unpack.clone());
        tokio::task::spawn_blocking(move || unzip(&z, &r, &u)).await.map_err(|e| e.to_string())??;
    } else {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let members = tool(&t.tar, &s(&["-tzf", &pkg.to_string_lossy()]), log, || {}).await.map_err(|e| format!("Could not read the KiCad archive: {e}"))?;
        members_ok(&members, &root, p.platform.starts_with("windows"))?;
        tool(&t.tar, &s(&["-xzf", &pkg.to_string_lossy(), "-C", &unpack.to_string_lossy()]), log, || {}).await.map_err(|e| format!("Could not unpack KiCad: {e}"))?;
    }
    let runtime = unpack.join(&root);
    links_inside(&unpack, &runtime)?;
    let cli = runtime.join(p.cli);
    let has = |f: &Path| std::fs::metadata(f).map_or(false, |m| m.is_file() && m.len() > 0);
    if !cli.is_file() || !has(&runtime.join("manifest.json")) || !has(&runtime.join("share/backplane/api.desc")) { return Err("KiCad archive runtime layout is incomplete".into()) }
    if p.platform == "windows-x86_64" {
        let mut mz = [0u8; 2]; let _ = std::io::Read::read(&mut std::fs::File::open(&cli).map_err(|e| e.to_string())?, &mut mz);
        if mz != *b"MZ" { return Err("Windows KiCad CLI is not a PE executable".into()) }
    } else {
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; if std::fs::metadata(&cli).map_or(0, |m| m.permissions().mode()) & 0o111 == 0 { return Err("KiCad launcher is not executable".into()) } }
    }
    manifest_ok(&std::fs::read_to_string(runtime.join("manifest.json")).unwrap_or_default(), p)?;
    if !crate::update::bundles::visible(&dir) {
        say(step, "Testing the new KiCad CLI".into());
        let ok = tokio::task::spawn_blocking(move || super::ipc::cli_version_output_path(&cli)
            .is_some_and(|out| out.status.success() && !out.stdout.is_empty())).await.map_err(|e| e.to_string())?;
        if !ok { return Err("KiCad failed its startup check. Keeping the previous version".into()) }
    }
    if dir.exists() || dir.symlink_metadata().is_ok() { return Err("Runtime destination appeared; existing installation preserved".into()) }
    std::fs::rename(&runtime, &dir).map_err(|e| format!("Could not move KiCad into {}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(&pkg); if let Some(d) = pkg.parent() { let _ = std::fs::remove_dir(d); }
    say(step, format!("Installed in {}", dir.display()));
    drop(held);
    Ok(dir)
}
/// Where the fetch downloads from (the script's base).
pub fn base_url(p: &Package) -> String { base_url_from(p, std::env::var("BACKPLANE_KICAD_FEED").ok().as_deref()) }
/// `BACKPLANE_KICAD_FEED` (a rig's or a gate's, never a setting a client can send): an http(s) folder holding the pinned asset and its
/// SHA256SUMS, used instead of the release's, so a staged runtime is installed by this same driver before its tag is published. The pin
/// (asset name and sha256) is checked against it as against the release.
pub fn base_url_from(p: &Package, feed: Option<&str>) -> String {
    match feed.map(str::trim).filter(|f| f.starts_with("http://") || f.starts_with("https://")) {
        Some(f) => format!("{}/", f.trim_end_matches('/')),
        None => format!("https://{FROM}/releases/download/{}/", p.release),
    }
}
/// Every system uses the fetch in Rust (Windows too: System32's curl.exe and the zip unpacked here, so no Git for Windows is needed); SCRIPT
/// runs only as the stand-in path's reference and in its own tests.
pub fn rust_fetch() -> bool { true }

/// The installer's arguments (the script's $1..$8).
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
    // "-bp.12" and a hotfix's "-bp.12.1" (each dot part a number; a build suffix like "-851cbefda6" is not one, so not comparable)
    let bp = |v: &str| v.split_once("-bp.").and_then(|(base, n)| n.split('.').map(|x| x.parse::<u32>().ok()).collect::<Option<Vec<u32>>>().map(|n| (base.to_string(), n)));
    matches!((bp(version), bp(pin)), (Some((a, n)), Some((b, m))) if a == b && n < m)
}
pub fn decide(pkg: Option<&Package>, status: &str, version: &str, install_state: &str) -> Action {
    if install_state == "running" { return Action::Wait }
    match (status, pkg) {
        ("ok", Some(p)) if older(version, p) && install_state != "failed" => Action::Offer,
        ("ok", _) => Action::Nothing,
        ("" | "checking", _) => Action::Wait,
        (_, None) => Action::NoPackage,
        ("missing", Some(_)) if install_state != "failed" => Action::Auto,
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
/// `update_reason` for a hub on Linux or not: a Linux runtime has always carried KiCad's libraries and Backplane's (its launcher sets
/// them up); a Windows or macOS one has them only with `global-tables-seeded` (bp.13), so an update to it brings them.
/// `to13`: the update brings bp.13 or later (its libraries, the narrow-pane fit, the OpenGL fallback); before that pin they are not said.
pub fn update_reason_on(have: &[&str], version: &str, linux: bool, to13: bool) -> Option<String> {
    update_reason_os(have, version, if linux { "linux" } else { "windows" }, to13)
}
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
/// Info `kicad.update`: `{offer, from, to, reason, mb}` when `p` would update the installed Backplane runtime (`status` ok, `version` an
/// older build of the same line); None otherwise (stock KiCad, none found, the current one). `caps`: the installed runtime's.
pub fn update_offer(p: Option<&Package>, status: &str, version: &str, caps: &[String]) -> Option<serde_json::Value> { update_offer_os(p, status, version, caps, this_os()) }
/// `update_offer` on `os`: an older Backplane runtime, and also a stock KiCad where the pane cannot show stock (macOS, Windows) and the pin
/// can: any refusal the pin would cure is offered as the update where the person works, never only a sentence in the pane.
pub fn update_offer_os(p: Option<&Package>, status: &str, version: &str, caps: &[String], os: &str) -> Option<serde_json::Value> {
    let p = p?;
    let over_stock = status == "stock" && !pane_takes_stock(os) && pin_in_pane(os, p);
    if !(over_stock || (status == "ok" && older(version, p))) { return None }
    let have: Vec<&str> = caps.iter().map(String::as_str).collect();
    let to13 = to13(p);
    // over stock KiCad (which the pane cannot show here): the pane, with the libraries
    let reason = if over_stock { format!("It brings KiCad into Backplane's pane{}, with KiCad's standard libraries and Backplane's own.", if os == "macos" { " on the Mac" } else { "" }) }
                 else { update_reason_os(&have, version, os, to13).unwrap_or_default() };
    let from = if over_stock { format!("stock KiCad {version}").trim().to_string() } else { version.to_string() };
    Some(json!({"offer": true, "from": from, "to": p.version, "reason": reason, "mb": p.size >> 20, "size": size_words(p)}))
}
/// Why a request is refused, None when it may run. `found`: the KiCad `ipc::runtime` found ("" for none); `status` its status. Only a compatible
/// Backplane KiCad refuses: a stock or old one is what the install replaces as the runtime the hub picks (the managed folder is searched first).
pub fn refusal(found: &str, status: &str, version: &str, consent: bool, running: bool, p: Option<&Package>) -> Option<String> {
    if running { return Some("KiCad is being installed already".into()) }
    if status == "ok" && !p.map_or(false, |p| older(version, p)) { return Some(format!("Backplane KiCad is already installed: {found}")) }
    let Some(p) = p else { return Some(format!("{}. Install KiCad from kicad.org, then set its path in Settings, CAD", none_here())) };
    if !consent { return Some(format!("Installing needs your consent: it downloads Backplane KiCad {} from {FROM}. Press Install in Settings, CAD", p.version)) }
    None
}
/// The last line the installer wrote ("" for none).
pub fn last_line(text: &str) -> String { text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(300).collect() }

/// Run the installer to its end: `standin` (a program given the same arguments) or the script under `sh`, detached, its output into `log`.
/// `step` hears each new last line while it runs. Ok(the installed folder) or Err(why, the installer's own last words).
pub async fn run(standin: Option<&Path>, parent: &Path, p: &Package, log: &Path, mut step: impl FnMut(String), mut bytes: impl FnMut(Bytes)) -> Result<String, String> {
    std::fs::create_dir_all(parent).map_err(|e| format!("could not make {}: {e}", parent.display()))?;
    if standin.is_none() && rust_fetch() {
        let _ = std::fs::write(log, "");
        let t = tools()?;
        let r = fetch(&t, &base_url(p), parent, p, log, &mut step, &mut bytes).await.map(|d| d.to_string_lossy().into_owned());
        if let Err(why) = &r { if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(log) { let _ = std::io::Write::write_all(&mut f, format!("Failed: {why}\n").as_bytes()); } }
        return r;
    }
    let out = std::fs::File::create(log).map_err(|e| format!("could not write {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    // Net: it downloads (a copy of the log runs none)
    let mut c = match standin { Some(s) => crate::proc::tokio_cmd(crate::proc::Kind::Net, s), None => { let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Net, "sh"); c.arg("-c").arg(SCRIPT).arg("sh"); c } };
    c.args(args(parent, p)).current_dir(parent).stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(err));
    crate::plat::proc::own_group_tokio(&mut c);
    // "Text file busy": an installer written a moment ago is still open for writing in a child another thread just forked (spawn_busy)
    let mut child = spawn_busy(&mut c).await.map_err(|e| format!("could not start the installer: {e}"))?;
    if let Some(id) = child.id() { crate::plat::proc::adopt(id, false) }
    let mut said = String::new();
    let status = loop {
        let done = tokio::time::timeout(std::time::Duration::from_millis(300), child.wait()).await;
        let now = last_line(&std::fs::read_to_string(log).unwrap_or_default());
        if !now.is_empty() && now != said { said = now.clone(); step(now) }
        if let Ok(r) = done { break r.map_err(|e| e.to_string())? }
    };
    let dir = parent.join(p.version);
    if status.success() && dir.join(p.cli).is_file() { Ok(dir.to_string_lossy().into()) }
    else if status.success() { Err(format!("the installer ended without {}", dir.join(p.cli).display())) }
    else { Err(if said.is_empty() { format!("the installer stopped ({status})") } else { said }) }
}

static RUNNING: AtomicBool = AtomicBool::new(false);
/// What Settings > CAD's row says: `{"state":"running"|"failed"|"done"|"updated","version","note"}` in info `kicad.install`.
/// An info key is not in the log, so open views are told to ask again (`bump_views`): the row moves with each step.
async fn say(hub: &Arc<Hub>, state: &str, version: &str, note: &str) { say_bytes(hub, state, version, note, None).await }
/// The same with the download's progress: `done`, `total` (bytes; 0 not known), `rate` (bytes a second), `eta` (seconds; 0 not known).
async fn say_bytes(hub: &Arc<Hub>, state: &str, version: &str, note: &str, b: Option<Bytes>) {
    let mut v = json!({"state": state, "version": version, "note": note});
    if let Some(b) = b { v["phase"] = json!("download"); v["done"] = json!(b.done); v["total"] = json!(b.total); v["rate"] = json!(b.rate); v["eta"] = json!(b.eta); }
    hub.set_info("kicad.install", &v.to_string()).await; hub.bump_views();
}
/// Whether an install runs in this hub now (a "running" left in `kicad.install` by a hub that stopped is not).
pub fn running() -> bool { RUNNING.load(Ordering::SeqCst) }
/// A download an earlier try left (`partial`), with its size: the next install continues it.
pub fn partial_bytes(home: &Path, p: &Package) -> u64 { std::fs::metadata(partial(&parent(home), p)).map_or(0, |m| m.len()) }

/// `kicad.install {consent}`: refused, or started (the reply says so; the info key says the rest).
pub async fn install(hub: &Arc<Hub>, consent: bool) -> Result<String, String> {
    start_install(hub, consent, false).await
}

fn managed_upgrade(places: &super::ipc::Places, env: &super::ipc::Env, p: &Package) -> bool {
    if places.setting.as_deref().is_some_and(|s| !s.is_empty()) || places.env_cli.is_some()
        || !older(&env.version, p) { return false }
    let legacy = Path::new(&places.data).join("backplane/kicad");
    [legacy, places.install.clone(), places.hub_home.join("kicad")].iter()
        .any(|base| base.join(&env.version).join(p.cli) == Path::new(&env.cli))
}

pub(crate) async fn upgrade(hub: &Arc<Hub>) {
    if running() { return }
    if let Err(why) = start_install(hub, true, true).await {
        if !running() { say(hub, "failed", package().map_or("", |p| p.version), &why).await; }
    }
}

async fn start_install(hub: &Arc<Hub>, consent: bool, automatic: bool) -> Result<String, String> {
    if crate::copy::on() { return Err("a copy of the log installs nothing".into()) }
    let places = super::ipc::places(&hub.cfg.home, hub.setting("kicad.path").await);
    let env = super::ipc::pick(super::ipc::candidates(&places));
    let pkg = package();
    if automatic && !pkg.is_some_and(|p| managed_upgrade(&places, &env, p)) { return Ok(String::new()) }
    if let Some(why) = refusal(&env.cli, &env.status, &env.version, consent, running(), pkg) { return Err(why) }
    let p = pkg.expect("refusal checks the package");
    let parent = parent(&hub.cfg.home);
    // enough space for it, before anything downloads (what an earlier try left counts: the download continues it)
    let folder = folder_words(&parent, std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).as_deref(), cfg!(windows));
    if let Some(why) = space_refusal(need_bytes(p, partial_bytes(&hub.cfg.home, p)), free_bytes(&parent), &folder) { eprintln!("kicad: install refused: {why}"); return Err(why) }
    let hold = automatic.then(|| crate::update::bundles::Hold::new(parent.join(p.version))).transpose()?;
    if RUNNING.swap(true, Ordering::SeqCst) { return Err("KiCad is being installed already".into()) }
    // a stand-in installer (tests and rigs): the same arguments, so no real KiCad is downloaded or touched
    let standin = std::env::var_os("BACKPLANE_KICAD_INSTALLER").filter(|s| !s.is_empty()).map(PathBuf::from);
    eprintln!("kicad: installing Backplane KiCad {} into {}{}", p.version, parent.display(), standin.as_ref().map_or(String::new(), |s| format!(" (stand-in {})", s.display())));
    let from = base_url(p); let from = if from.contains(FROM) { FROM.to_string() } else { from };
    say(hub, "running", p.version, &format!("Starting the download from {from}")).await;
    let started = format!("installing Backplane KiCad {} into {}", p.version, parent.display());
    let h = hub.clone();
    tokio::spawn(async move {
        // the steps' words and, while it downloads, its bytes (at most twice a second to the views)
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<String, Bytes>>();
        let h2 = h.clone();
        let relay = tokio::spawn(async move {
            let (mut note, mut last, mut seen) = (String::new(), std::time::Instant::now() - std::time::Duration::from_secs(1), Bytes::default());
            while let Some(m) = rx.recv().await { match m {
                Ok(l) => { let dl = l.starts_with("Downloading"); note = l.clone(); if !dl { say(&h2, "running", p.version, &l).await } else { say_bytes(&h2, "running", p.version, &l, Some(Bytes::default())).await } }
                Err(b) => { seen = b; if last.elapsed().as_millis() >= 500 || (b.total > 0 && b.done >= b.total) { last = std::time::Instant::now(); say_bytes(&h2, "running", p.version, &note, Some(b)).await } }
            } }
            seen
        });
        let tx2 = tx.clone();
        let r = run(standin.as_deref(), &parent, p, &parent.join(".install.log"), |l| { let _ = tx.send(Ok(l)); }, |b| { let _ = tx2.send(Err(b)); }).await;
        drop(tx2);
        drop(tx); let seen = relay.await.unwrap_or_default();
        if r.is_ok() {
            if let Some(gate) = &hold {
                let busy = async || super::ipc::busy().await || super::embed::any_session_live();
                if busy().await {
                    say(&h, "running", p.version, "Verified. Waiting for KiCad sessions to close or Backplane to restart").await;
                    gate.wait(busy).await;
                }
            }
        }
        drop(hold);
        RUNNING.store(false, Ordering::SeqCst);
        // Settings > CAD names the new KiCad (and its Install row goes) before the install says it is done: whoever reads "done" reads the new status with it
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
        h.bump_views();
    });
    Ok(started)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)] use std::os::unix::fs::PermissionsExt;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("kinst-{n}")) }
    #[cfg(unix)] fn exe(p: &Path, body: &str) { std::fs::write(p, body).unwrap(); std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap() }
    fn rt() -> tokio::runtime::Runtime { tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap() }

    #[test] fn nothing_privileged_ever_runs() {
        for w in ["sudo", "pkexec", "doas", "apt", "dnf", "yum", "pacman", "zypper", "brew", "flatpak", "snap", "winget", "choco", "/usr", "/opt", "/Applications"] {
            assert!(!SCRIPT.split(|c: char| !(c.is_alphanumeric() || c == '/')).any(|t| t == w), "{w} in the script");
        }
    }
    #[test] fn refused_when_found_running_unpublished_or_without_consent() {
        assert_eq!(refusal("/k/bin/kicad-cli", "ok", LINUX.version, true, false, Some(&LINUX)), Some("Backplane KiCad is already installed: /k/bin/kicad-cli".into()));
        assert_eq!(refusal("", "missing", "", true, true, Some(&LINUX)), Some("KiCad is being installed already".into()));
        assert!(refusal("", "missing", "", true, false, None).unwrap().starts_with("No Backplane KiCad is published for this computer"));
        for s in ["stock", "old", "broken"] { assert_eq!(refusal("/usr/bin/kicad-cli", s, "", true, false, Some(&LINUX)), None, "{s}: the fork is installed beside it"); }
        let no = refusal("", "missing", "", false, false, Some(&LINUX)).unwrap();
        assert!(no.starts_with("Installing needs your consent") && no.contains(LINUX.version) && no.contains(FROM), "{no}");
        assert_eq!(refusal("", "missing", "", true, false, Some(&LINUX)), None);
    }

    /// A disposable package for the real script: its archive and SHA256SUMS, served by a stand-in `curl` on PATH.
    #[cfg(unix)] fn fixture(r: &Path, bad_manifest: bool) -> (Package, PathBuf) { fixture_v(r, bad_manifest, "0.0.1-bp.1") }
    #[cfg(unix)] fn fixture_v(r: &Path, bad_manifest: bool, v: &'static str) -> (Package, PathBuf) {
        let plat = "linux-x86_64"; let root = format!("backplane-kicad-{plat}-{v}");
        let src = r.join("src").join(&root); std::fs::create_dir_all(src.join("bin")).unwrap(); std::fs::create_dir_all(src.join("share/backplane")).unwrap();
        exe(&src.join("bin/kicad-cli"), &format!("#!/bin/sh\necho {v}\n"));
        std::fs::write(src.join("manifest.json"), format!(r#"{{"version": "{}", "platform": "{plat}"}}"#, if bad_manifest { "9.9" } else { v })).unwrap();
        std::fs::write(src.join("share/backplane/api.desc"), "x").unwrap();
        let serve = r.join("serve"); std::fs::create_dir_all(&serve).unwrap(); let asset = format!("{root}.tar.gz");
        assert!(std::process::Command::new("tar").arg("-czf").arg(serve.join(&asset)).arg("-C").arg(r.join("src")).arg(&root).status().unwrap().success());
        let sum = String::from_utf8(std::process::Command::new("sha256sum").arg(serve.join(&asset)).output().unwrap().stdout).unwrap().split(' ').next().unwrap().to_string();
        std::fs::write(serve.join("SHA256SUMS"), format!("{sum}  {asset}\n")).unwrap();
        let bin = r.join("bin"); std::fs::create_dir_all(&bin).unwrap();
        // curl -fsSL -o OUT URL: the file of that name from serve/ (fails like curl -f for anything else)
        // a HEAD (-fsSIL) answers with the file's size; a serve/FAILAT file (<bytes>) stops a download there (a partial file and exit 18, as curl does)
        exe(&bin.join("curl"), &format!("#!/bin/sh\nhead=; case \"$*\" in *-fsSIL*) head=1;; esac\nwhile [ $# -gt 1 ]; do [ \"$1\" = -o ] && out=$2; shift; done\nf={}/$(basename \"$1\")\n[ -f \"$f\" ] || exit 22\nif [ -n \"$head\" ]; then echo 'HTTP/2 302'; echo 'content-length: 0'; echo; echo 'HTTP/2 200'; echo \"Content-Length: $(wc -c <\"$f\")\"; exit 0; fi\necho x >>\"$f.calls\"\nif [ -f {0}/FAILAT ] && [ \"$(basename \"$f\")\" != SHA256SUMS ]; then head -c \"$(cat {0}/FAILAT)\" \"$f\" >\"$out\"; exit 18; fi\ncp \"$f\" \"$out\"\n", serve.display()).replace("{0}", &serve.display().to_string()));
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        (Package { platform: plat, version: v, release: leak(format!("backplane-kicad-v{v}")), asset: leak(asset), sha256: leak(sum), format: "tar.gz", cli: "bin/kicad-cli", size: 0, caps: &[], min_os: &[] }, bin)
    }
    #[cfg(unix)] fn script(bin: &Path, parent: &Path, p: &Package) -> (bool, String) {
        let o = std::process::Command::new("sh").arg("-c").arg(SCRIPT).arg("sh").args(args(parent, p)).env("PATH", format!("{}:/usr/bin:/bin", bin.display())).output().unwrap();
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    }
    #[cfg(unix)] #[test] fn the_real_script_installs_a_checked_package_and_says_each_step() {
        let r = tmp("ok"); let (p, bin) = fixture(&r, false); let parent = r.join("home/kicad");
        let (ok, out) = script(&bin, &parent, &p);
        assert!(ok, "{out}");
        assert_eq!(out.lines().collect::<Vec<_>>(), [format!("Downloading {}", p.asset).as_str(), "Checking the checksum", "Unpacking", &format!("Installed in {}/0.0.1-bp.1", parent.display())]);
        assert!(parent.join("0.0.1-bp.1/bin/kicad-cli").is_file());
        let left: Vec<_> = std::fs::read_dir(&parent).unwrap().flatten().map(|e| e.file_name()).collect(); assert_eq!(left.len(), 1, "no stage or lock is left: {left:?}");
        // ipc::runtime finds it there (newest_in the hub's kicad folder reads its manifest)
        let env = crate::files::kicad::ipc::read_runtime(&parent.join("0.0.1-bp.1/bin/kicad-cli")); assert_eq!(env.version, "0.0.1-bp.1");
        // a second run keeps what is there
        let (ok, out) = script(&bin, &parent, &p); assert!(!ok && out.contains("already exists; the installation there is kept"), "{out}");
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
        std::fs::write(lock.join("pid"), "999999999").unwrap(); std::fs::create_dir_all(parent.join(".install-old")).unwrap();
        let h = take_lock(&parent, "1").expect("a dead holder's lock is taken over");
        assert!(!parent.join(".install-old").exists(), "its stage is gone"); drop(h); assert!(!lock.exists());
    }
    #[cfg(unix)] #[test] fn the_real_script_refuses_a_digest_that_is_not_pinned_or_a_wrong_manifest_and_leaves_nothing() {
        let r = tmp("bad"); let (mut p, bin) = fixture(&r, false); let parent = r.join("home/kicad");
        p.sha256 = "0000000000000000000000000000000000000000000000000000000000000000";
        let (ok, out) = script(&bin, &parent, &p); assert!(!ok && out.trim_end().ends_with("KiCad archive checksum mismatch"), "{out}");
        assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 0, "the stage and the lock are gone");
        let r = tmp("man"); let (p, bin) = fixture(&r, true); let parent = r.join("home/kicad");
        let (ok, out) = script(&bin, &parent, &p); assert!(!ok && out.contains("KiCad manifest version mismatch"), "{out}");
        assert!(!parent.join("0.0.1-bp.1").exists());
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
