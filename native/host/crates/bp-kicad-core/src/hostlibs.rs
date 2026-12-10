//! Backplane KiCad's GUI on the computer's own C library and graphics drivers (Linux).
//!
//! The runtime brings its own loader and glibc (`lib/ld-linux-*.so.*`, `lib/libc.so.6`) and its wrapper `bin/kicad` starts KiCad on
//! them. The graphics driver is the computer's (`libGLX_nvidia.so.0`, Mesa's `libGLX_mesa.so.0`), built for the computer's glibc: on
//! a computer whose glibc is newer than the runtime's, no driver loads (`libm.so.6: version 'GLIBC_2.44' not found`, or the host's
//! `librt.so.1` asking for a private symbol of its own libc), KiCad says "Could not use OpenGL, falling back to software rendering",
//! and the 3D viewer, which has no software path, draws nothing.
//!
//! So where the computer's glibc is at least the runtime's, the GUI is started on the computer's loader with a view of the runtime's
//! `lib/` that leaves out what must be the computer's: glibc itself, the GL dispatch libraries and what they talk to the driver with,
//! and the compiler runtime when the computer's is at least as new (Mesa's LLVM needs the newer libstdc++). Everything else stays the
//! runtime's. The view is a folder of links beside a copy of the wrapper whose last line names the computer's loader; `--library-path`
//! is not inherited, so what KiCad starts (a browser, a Python) runs as it does today.
//!
//! Anything unexpected (another wrapper, an older glibc here, a library that does not resolve) leaves the runtime's own wrapper in use.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// glibc's own libraries: always the computer's in the view.
const GLIBC: &[&str] = &["libc.so.6", "libm.so.6", "libmvec.so.1", "libresolv.so.2", "libpthread.so.0", "libdl.so.2", "librt.so.1", "libutil.so.1", "libanl.so.1", "libnsl.so.1", "libthread_db.so.1", "libBrokenLocale.so.1", "libc_malloc_debug.so.0"];
/// What loads the graphics driver, and what the driver shares with the program: always the computer's in the view.
const GRAPHICS: &[&str] = &["libGL.so.1", "libGLX.so.0", "libEGL.so.1", "libGLdispatch.so.0", "libOpenGL.so.0", "libGLESv2.so.2", "libdrm.so.2", "libgbm.so.1"];
/// The compiler's runtime: the computer's when it is at least as new as the runtime's.
const GCC: &[&str] = &["libstdc++.so.6", "libgcc_s.so.1", "libatomic.so.1", "libgomp.so.1"];
/// The image loader library replaced with the host's when the bundled one requires glycin loaders that are absent (#2070).
const GDK_PIXBUF: &str = "libgdk_pixbuf-2.0.so.0";

/// Whether `name` (a file of the runtime's `lib/`) is left out of the view. `host_gcc`: the computer's compiler runtime is used.
pub fn left_out(name: &str, host_gcc: bool) -> bool {
    left_out_with(name, host_gcc, false)
}
/// Like `left_out`, also omitting `libgdk_pixbuf-2.0.so.0` when `host_pixbuf` is true.
pub fn left_out_with(name: &str, host_gcc: bool, host_pixbuf: bool) -> bool {
    name.starts_with("ld-linux")
        || GLIBC.contains(&name)
        || GRAPHICS.contains(&name)
        || name.starts_with("libwayland-")
        || name.starts_with("libnss_")
        || (host_gcc && GCC.contains(&name))
        || (host_pixbuf && name == GDK_PIXBUF)
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}
/// Whether a `libgdk_pixbuf-2.0.so.0` binary delegates image loading to glycin (`gdk-pixbuf >= 2.43` built with glycin).
pub fn uses_glycin(bytes: &[u8]) -> bool {
    contains_bytes(bytes, b"glycin-loaders") || contains_bytes(bytes, b"libglycin")
}
/// Whether any candidate `glycin-loaders` directory contains at least one loader configuration file.
pub fn has_glycin_loaders(dirs: &[PathBuf]) -> bool {
    fn dir_has_file(p: &Path, depth: u8) -> bool {
        let Ok(rd) = std::fs::read_dir(p) else { return false };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_file() { return true }
            if depth > 0 && path.is_dir() && dir_has_file(&path, depth - 1) { return true }
        }
        false
    }
    dirs.iter().any(|d| dir_has_file(d, 2))
}
fn glycin_loader_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![
        root.join("share").join("glycin-loaders"),
        PathBuf::from("/usr/share/glycin-loaders"),
        PathBuf::from("/usr/local/share/glycin-loaders"),
    ];
    if let Ok(xdg) = std::env::var("XDG_DATA_DIRS") {
        for base in xdg.split(':').filter(|s| !s.is_empty()) {
            let p = Path::new(base).join("glycin-loaders");
            if !dirs.contains(&p) { dirs.push(p); }
        }
    }
    dirs
}
/// The host's classic (non-glycin) `libgdk_pixbuf-2.0.so.0`, if present.
fn host_gdk_pixbuf() -> Option<PathBuf> {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux-gnu" } else { "x86_64-linux-gnu" };
    [
        format!("/usr/lib/{arch}/{GDK_PIXBUF}"),
        format!("/lib/{arch}/{GDK_PIXBUF}"),
        format!("/usr/lib64/{GDK_PIXBUF}"),
        format!("/usr/lib/{GDK_PIXBUF}"),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file() && std::fs::read(p).is_ok_and(|b| !uses_glycin(&b)))
}
/// Returns the host's classic `libgdk_pixbuf-2.0.so.0` when the runtime bundles a glycin-backed
/// `libgdk_pixbuf-2.0.so.0` without any glycin loaders available in the runtime or on the host (#2070).
fn pixbuf_fallback(root: &Path) -> Option<PathBuf> {
    let bundled = root.join("lib").join(GDK_PIXBUF);
    let bytes = std::fs::read(&bundled).ok()?;
    if !uses_glycin(&bytes) || has_glycin_loaders(&glycin_loader_dirs(root)) {
        return None;
    }
    host_gdk_pixbuf()
}
fn bundled_loader(lib: &Path) -> Option<PathBuf> {
    let name = if cfg!(target_arch = "x86_64") { "ld-linux-x86-64.so.2" } else if cfg!(target_arch = "aarch64") { "ld-linux-aarch64.so.1" } else { return None };
    let p = lib.join(name);
    p.is_file().then_some(p)
}

/// The highest `<prefix><number>` in `bytes` as (major, minor) for "GLIBC_2." -> (2, n), or (0, n) for a prefix that ends in its only dot.
pub fn highest(bytes: &[u8], prefix: &str) -> Option<u32> {
    let p = prefix.as_bytes();
    let mut best = None;
    let mut i = 0;
    while i + p.len() < bytes.len() {
        if &bytes[i..i + p.len()] == p {
            let mut j = i + p.len(); let mut n: u32 = 0; let mut any = false;
            while j < bytes.len() && bytes[j].is_ascii_digit() && n < 100_000 { n = n * 10 + (bytes[j] - b'0') as u32; j += 1; any = true; }
            if any && best.map_or(true, |b| n > b) { best = Some(n); }
            i = j;
        } else { i += 1; }
    }
    best
}
fn highest_in(file: &Path, prefix: &str) -> Option<u32> { highest(&std::fs::read(file).ok()?, prefix) }

/// The wrapper's text with the runtime's place written in and its last line starting KiCad on `loader` with `lib`. None when the wrapper
/// is not the one known (no `root=`, `program=` or `exec "$root/lib/ld-linux` line): then it is used as it is.
pub fn rewrap(wrapper: &str, root: &str, loader: &str, lib: &str) -> Option<String> {
    let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let (mut r, mut p, mut e) = (false, false, false);
    let lines: Vec<String> = wrapper.lines().map(|l| {
        if l.starts_with("root=") { r = true; format!("root={}", q(root)) }
        else if l.starts_with("program=") { p = true; "program=kicad".to_string() }
        else if l.starts_with("exec \"$root/lib/ld-linux") && l.contains("\"$root/bin/$program.real\" \"$@\"") { e = true; format!("exec {} --library-path {} \"$root/bin/$program.real\" \"$@\"", q(loader), q(lib)) }
        else { l.to_string() }
    }).collect();
    (r && p && e).then(|| lines.join("\n") + "\n")
}

/// The computer's loader for this build's architecture, when it is there.
fn host_loader() -> Option<&'static str> {
    let l = if cfg!(target_arch = "x86_64") { "/lib64/ld-linux-x86-64.so.2" } else if cfg!(target_arch = "aarch64") { "/lib/ld-linux-aarch64.so.1" } else { return None };
    Path::new(l).is_file().then_some(l)
}
/// The computer's glibc minor version (2.N), from the running hub's own libc.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn host_glibc() -> Option<u32> {
    let v = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) }.to_str().ok()?;
    v.strip_prefix("2.")?.split('.').next()?.parse().ok()
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn host_glibc() -> Option<u32> { None }
/// The computer's libstdc++, where distributions keep it.
fn host_stdcxx() -> Option<PathBuf> {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux-gnu" } else { "x86_64-linux-gnu" };
    [format!("/usr/lib/{arch}/libstdc++.so.6"), format!("/lib/{arch}/libstdc++.so.6"), "/usr/lib64/libstdc++.so.6".into(), "/usr/lib/libstdc++.so.6".into()].into_iter().map(PathBuf::from).find(|p| p.is_file())
}

fn cache_map() -> &'static Mutex<HashMap<(PathBuf, PathBuf), (u64, u128, PathBuf)>> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, PathBuf), (u64, u128, PathBuf)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn wrapper_stamp(root: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(root.join("bin").join("kicad")).ok()?;
    let mtime = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some((meta.len(), mtime))
}

/// Clear cached `gui_program` wrapper paths (e.g., when a runtime directory is reinstalled).
pub fn clear_cache() {
    cache_map().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The program to start instead of `<root>/bin/kicad`: the wrapper's copy in the view (made or refreshed here), or None to start the
/// runtime's own. `cache`: a folder of the hub's to keep views in (one per runtime version).
pub fn gui_program(root: &Path, cache: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "linux") || std::env::var("BACKPLANE_KICAD_HOSTLIBS").is_ok_and(|v| v == "0") { return None }
    let key = (root.to_path_buf(), cache.to_path_buf());
    let stamp = wrapper_stamp(root);
    if let Some((len, mtime)) = stamp {
        let guard = cache_map().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((c_len, c_mtime, prog)) = guard.get(&key) {
            if *c_len == len && *c_mtime == mtime && prog.is_file() {
                return Some(prog.clone());
            }
        }
    }
    let res = gui_program_uncached(root, cache);
    if let (Some(prog), Some((len, mtime))) = (&res, stamp.or_else(|| wrapper_stamp(root))) {
        cache_map().lock().unwrap_or_else(|e| e.into_inner()).insert(key, (len, mtime, prog.clone()));
    } else {
        cache_map().lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
    }
    res
}

fn gui_program_uncached(root: &Path, cache: &Path) -> Option<PathBuf> {
    let lib = root.join("lib");
    let bundled = highest_in(&lib.join("libc.so.6"), "GLIBC_2.")?; // a runtime with no glibc of its own already runs on the computer's
    let host_pixbuf = pixbuf_fallback(root);
    let use_host_loader = host_loader().is_some() && host_glibc().is_some_and(|h| h >= bundled);
    if !use_host_loader && host_pixbuf.is_none() { return None }
    let loader: PathBuf = if use_host_loader { PathBuf::from(host_loader()?) } else { bundled_loader(&lib)? };
    let loader_s = loader.to_string_lossy().into_owned();
    let host_gcc = use_host_loader && match (host_stdcxx().and_then(|p| highest_in(&p, "GLIBCXX_3.4.")), highest_in(&lib.join("libstdc++.so.6"), "GLIBCXX_3.4.")) { (Some(h), Some(b)) => h >= b, (Some(_), None) => true, _ => false };
    let wrapper = std::fs::read_to_string(root.join("bin").join("kicad")).ok()?;
    let view = cache.join(root.file_name()?);
    let (vlib, prog, mark) = (view.join("lib"), view.join("kicad"), view.join("made"));
    let text = rewrap(&wrapper, &root.to_string_lossy(), &loader_s, &vlib.to_string_lossy())?;
    let mut names: Vec<String> = std::fs::read_dir(&lib).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| {
        if use_host_loader { !left_out_with(n, host_gcc, host_pixbuf.is_some()) } else { n != GDK_PIXBUF }
    }).collect();
    names.sort();
    let pixbuf_tag = host_pixbuf.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    // what the view was made from: the same again is used as it is (a refused view stays refused until the runtime or the computer changes)
    let stamp = format!("{}\n{loader_s}\nhost_loader {use_host_loader} glibc {:?}>={bundled} gcc {host_gcc} pixbuf {pixbuf_tag}\n{}\n{text}", root.display(), host_glibc(), names.join(" "));
    match std::fs::read_to_string(&mark) {
        Ok(m) if m == format!("ok\n{stamp}") && prog.is_file() => return Some(prog),
        Ok(m) if m == format!("refused\n{stamp}") => return None,
        _ => {}
    }
    let _ = std::fs::remove_dir_all(&view);
    std::fs::create_dir_all(&vlib).ok()?;
    #[cfg(unix)]
    {
        for n in &names { std::os::unix::fs::symlink(lib.join(n), vlib.join(n)).ok()?; }
        if !use_host_loader {
            if let Some(hp) = &host_pixbuf {
                std::os::unix::fs::symlink(hp, vlib.join(GDK_PIXBUF)).ok()?;
            }
        }
    }
    std::fs::write(&prog, &text).ok()?;
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).ok()?; }
    // every library KiCad and its editors name resolves in the view: else the runtime's own wrapper (software drawing, as before)
    let bin = root.join("bin");
    let ok = ["kicad.real", "_pcbnew.kiface", "_eeschema.kiface"].iter().map(|f| bin.join(f)).filter(|f| f.is_file()).all(|f| {
        crate::proc::std_cmd(crate::proc::Kind::Local, &loader).arg("--library-path").arg(&vlib).arg("--list").arg(&f).stdin(std::process::Stdio::null()).output()
            .is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).contains("not found") && !String::from_utf8_lossy(&o.stderr).contains("not found"))
    });
    let _ = std::fs::write(&mark, format!("{}\n{stamp}", if ok { "ok" } else { "refused" }));
    if !ok { eprintln!("kicad embed: {} does not resolve on this computer's libraries: started on its own (software drawing)", root.display()); return None }
    if use_host_loader {
        eprintln!("kicad embed: {} starts on this computer's loader and graphics driver (glibc 2.{} here, 2.{bundled} in the runtime{})", root.display(), host_glibc().unwrap_or(0), if host_pixbuf.is_some() { ", host gdk-pixbuf" } else { "" });
    } else {
        eprintln!("kicad embed: {} starts with host gdk-pixbuf ({pixbuf_tag}) because bundled glycin loaders are absent", root.display());
    }
    Some(prog)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_view_leaves_out_glibc_the_gl_dispatch_and_an_older_compiler_runtime() {
        for n in ["ld-linux-x86-64.so.2", "libc.so.6", "libm.so.6", "libGL.so.1", "libGLX.so.0", "libEGL.so.1", "libGLdispatch.so.0", "libdrm.so.2", "libwayland-client.so.0"] { assert!(left_out(n, false), "{n}"); }
        for n in ["libwx_gtk3u_gl-3.2.so.0", "libGLU.so.1", "libX11.so.6", "libnng.so.1", "libnss3.so", "kicad", "libgdk_pixbuf-2.0.so.0"] { assert!(!left_out(n, true), "{n}"); }
        assert!(left_out("libstdc++.so.6", true) && !left_out("libstdc++.so.6", false), "the compiler runtime only when the computer's is as new");
        assert!(left_out_with("libgdk_pixbuf-2.0.so.0", false, true));
        assert!(!left_out_with("libgdk_pixbuf-2.0.so.0", true, false));
    }
    #[test]
    fn glycin_pixbuf_detection_and_loader_dir_check() {
        assert!(uses_glycin(b"ELF\0No image loaders are configured. You might need to install a package like glycin-loaders.\0"));
        assert!(uses_glycin(b"\0libglycin-2.so.0\0"));
        assert!(!uses_glycin(b"ELF\0gdk-pixbuf-2.0/2.10.0/loaders.cache\0libpng16.so.16\0"));

        let dir = crate::plat::tmp::dir("hostlibs-glycin");
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(!has_glycin_loaders(&[empty.clone(), dir.join("missing")]));
        let populated = dir.join("glycin-loaders").join("2+");
        std::fs::create_dir_all(&populated).unwrap();
        std::fs::write(populated.join("glycin-svg.conf"), "[loader]\n").unwrap();
        assert!(has_glycin_loaders(&[empty, dir.join("glycin-loaders")]));
    }
    #[test]
    fn the_highest_version_named_in_a_library() {
        assert_eq!(highest(b"xx GLIBC_2.4\0GLIBC_2.43\0GLIBC_2.17\0GLIBC_PRIVATE", "GLIBC_2."), Some(43));
        assert_eq!(highest(b"GLIBCXX_3.4.9\0GLIBCXX_3.4.36\0GLIBCXX_3.4", "GLIBCXX_3.4."), Some(36));
        assert_eq!(highest(b"nothing here", "GLIBC_2."), None);
    }
    #[test]
    fn the_wrapper_is_rewritten_only_when_it_is_the_known_one() {
        let w = "#!/usr/bin/env sh\nset -eu\nroot=$(CDPATH= cd -- \"$(dirname -- \"$0\")/..\" && pwd)\nexport KICAD_KIFACE_HOME=\"$root/bin\"\nprogram=$(basename \"$0\")\nexec \"$root/lib/ld-linux-x86-64.so.2\" --library-path \"$root/lib\" \"$root/bin/$program.real\" \"$@\"\n";
        let t = rewrap(w, "/opt/it's/rt", "/lib64/ld-linux-x86-64.so.2", "/c/v/lib").unwrap();
        assert!(t.contains("root='/opt/it'\\''s/rt'\n") && t.contains("program=kicad\n") && t.contains("export KICAD_KIFACE_HOME=\"$root/bin\"\n"), "{t}");
        assert!(t.ends_with("exec '/lib64/ld-linux-x86-64.so.2' --library-path '/c/v/lib' \"$root/bin/$program.real\" \"$@\"\n"), "{t}");
        assert!(rewrap("#!/bin/sh\nexec /usr/bin/kicad \"$@\"\n", "/r", "/l", "/v").is_none(), "another wrapper is used as it is");
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn gui_program_uses_in_memory_cache_and_respects_disable_flag() {
        if std::env::var("BACKPLANE_KICAD_HOSTLIBS").is_ok_and(|v| v == "0") { return }
        let dir = crate::plat::tmp::dir("hostlibs-cache");
        let root = dir.join("10.99.0-bp.test");
        let bin = root.join("bin");
        let cache = dir.join("cache");
        let view = cache.join("10.99.0-bp.test");
        let prog = view.join("kicad");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&view).unwrap();
        let wrapper = bin.join("kicad");
        std::fs::write(&wrapper, "#!/bin/sh\necho orig\n").unwrap();
        std::fs::write(&prog, "#!/bin/sh\n").unwrap();
        let (len, mtime) = wrapper_stamp(&root).unwrap();
        let key = (root.clone(), cache.clone());
        cache_map().lock().unwrap().insert(key.clone(), (len, mtime, prog.clone()));
        assert_eq!(gui_program(&root, &cache), Some(prog));
        // Updating the wrapper changes len/mtime so the cache entry is invalidated cleanly (misses because no bundled libc.so.6).
        std::fs::write(&wrapper, "#!/bin/sh\necho updated-wrapper\n").unwrap();
        assert_eq!(gui_program(&root, &cache), None);
        assert!(!cache_map().lock().unwrap().contains_key(&key), "None must not stay cached");
    }
}
