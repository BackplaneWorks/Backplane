//! `mech.list`'s listing, `<cksum> <bytes> <path>` a line for the CAD files and pictures under `mech`, read in this process: scripts/mech_list.sh
//! starts one `cksum` for each file. The answer is the script's, byte for byte (the test below runs both). Whatever could read differently there
//! (a name that is not UTF-8 or holds a newline, carriage return or backslash, a file or folder that cannot be read) is left to the script itself: `Sums::list` says None.
use super::git::{proc_ro, Ran};
use std::{collections::HashMap, fs::File, io::Read, path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering::Relaxed}, LazyLock, Mutex}, time::{Duration, SystemTime}};

const SCRIPT: &str = include_str!("scripts/mech_list.sh");
const EXTS: [&str; 15] = ["stpx", "stpz", "stepz", "osd", "step", "stp", "sc", "solidcraft", "iges", "igs", "stl", "3mf", "obj", "glb", "png"];
static SUMS: LazyLock<Sums> = LazyLock::new(Sums::default);

pub async fn run(cwd: &str) -> Ran {
    let root = PathBuf::from(cwd);
    match tokio::task::spawn_blocking(move || SUMS.list(&root)).await { Ok(Some(out)) => Ran::of(0, out), _ => script(cwd).await }
}
async fn script(cwd: &str) -> Ran { proc_ro("sh", &["-c", SCRIPT], cwd, &[]).await }

/// What must be unchanged for a kept sum to stand. Unix's ctime moves with every write, also one that puts the old mtime back.
#[derive(PartialEq, Clone)]
struct Stamp { len: u64, modified: SystemTime, other: [i64; 4] }
fn stamp(f: &File) -> Option<Stamp> {
    let m = f.metadata().ok()?;
    #[cfg(unix)] let other = { use std::os::unix::fs::MetadataExt; [m.dev() as i64, m.ino() as i64, m.ctime(), m.ctime_nsec()] };
    #[cfg(windows)] let other = { use std::os::windows::fs::MetadataExt; [m.creation_time() as i64, 0, 0, 0] };
    Some(Stamp { len: m.len(), modified: m.modified().ok()?, other })
}

#[derive(Default)]
struct Sums { kept: Mutex<HashMap<PathBuf, (Stamp, u32)>>, read: AtomicU64 }
impl Sums {
    fn list(&self, root: &Path) -> Option<String> {
        let mech = root.join("mech");
        match mech.symlink_metadata() {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Some(String::new()), // a link: `find` does not follow it
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && root.is_dir() => return Some(String::new()),
            Err(_) => return None,
        }
        let mut files = vec![]; walk(&mech, "mech", 1, &mut files)?;
        files.sort_unstable(); files.truncate(400);
        let mut out = String::new();
        for f in files { let (sum, len) = self.sum(&root.join(&f))?; out.push_str(&format!("{sum} {len} {f}\n")); }
        Some(out)
    }
    /// A file's cksum and size. It is opened each time (it may have become unreadable), and read when its stamp is new.
    fn sum(&self, path: &Path) -> Option<(u32, u64)> {
        let mut f = crate::plat::open_file(path).ok()?;
        let (now, before) = (SystemTime::now(), stamp(&f)?);
        if let Some((s, sum)) = self.kept.lock().unwrap_or_else(|e| e.into_inner()).get(path) { if *s == before { return Some((*sum, s.len)) } }
        let (sum, len) = cksum(&mut f).ok()?;
        self.read.fetch_add(len, Relaxed);
        // a file written a moment ago can be written again within the same clock tick, so its stamp proves nothing yet
        let settled = now.duration_since(before.modified).is_ok_and(|d| d > Duration::from_secs(3));
        if settled && len == before.len && stamp(&f)? == before {
            let mut k = self.kept.lock().unwrap_or_else(|e| e.into_inner());
            if k.len() >= 4096 { k.clear(); }
            k.insert(path.to_path_buf(), (before, sum));
        }
        Some((sum, len))
    }
}

/// `find mech -maxdepth 4 -type f`, no hidden name on the way; None for what the script must answer.
fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>) -> Option<()> {
    for e in std::fs::read_dir(dir).ok()? {
        let e = e.ok()?; let name = e.file_name();
        if name.as_encoded_bytes().starts_with(b".") { continue }
        let t = e.file_type().ok()?;
        if t.is_dir() && depth == 4 || !t.is_dir() && !t.is_file() { continue }
        let name = name.to_str()?;
        // Git for Windows' sh shows U+F000..U+F0FF as the characters Windows forbids in a name;
        // uutils `cksum` escapes `\n`, `\r` and `\` in paths where GNU and BSD `cksum` print them verbatim
        if name.contains(['\n', '\r', '\\']) || cfg!(windows) && name.contains(|c| ('\u{f000}'..='\u{f0ff}').contains(&c)) { return None }
        let path = format!("{rel}/{name}");
        if t.is_dir() { walk(&e.path(), &path, depth + 1, out)?; continue }
        let Some((_, ext)) = name.rsplit_once('.') else { continue };
        if EXTS.iter().any(|x| ext.eq_ignore_ascii_case(x)) || (ext.eq_ignore_ascii_case("gz") && crate::solidcraft::is_packed_step(&path)) { out.push(path) }
        // the one other letter that folds to one of these: whether `find` folds it depends on the locale
        else if ext.contains('İ') && EXTS.iter().any(|x| ext.replace('İ', "i").eq_ignore_ascii_case(x)) { return None }
    }
    Some(())
}

/// POSIX `cksum`: CRC-32 (0x04C11DB7) with the high bit first, from 0, over the bytes and then their count, low byte first, inverted. crc32fast
/// takes the low bit first, so every byte goes in mirrored and the sum comes out mirrored; it inverts at both ends, so `!0` starts from 0.
fn cksum(r: &mut impl Read) -> std::io::Result<(u32, u64)> {
    let mut h = crc32fast::Hasher::new_with_initial(!0);
    let mut buf = vec![0u8; 256 * 1024]; let mut len = 0u64;
    loop {
        let n = match r.read(&mut buf) { Ok(0) => break, Ok(n) => n, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue, Err(e) => return Err(e) };
        len += n as u64;
        for b in &mut buf[..n] { *b = b.reverse_bits(); }
        h.update(&buf[..n]);
    }
    let mut n = len;
    while n > 0 { h.update(&[(n as u8).reverse_bits()]); n >>= 8; }
    Ok((h.finalize().reverse_bits(), len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test] fn cksum_is_posix() {
        // the values `cksum` prints
        for (b, want) in [(&b""[..], 4294967295), (b"123456789", 930766865), (b"a", 1220704766)] { assert_eq!(cksum(&mut &b[..]).unwrap(), (want, b.len() as u64)); }
    }

    fn rng(s: &mut u64) -> usize { *s ^= *s << 13; *s ^= *s >> 7; *s ^= *s << 17; (*s >> 11) as usize }
    fn old(p: &Path) { File::options().write(true).open(p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap() }

    /// Script and hub on the same random folders. `None` (the script answers) is right only where something odd was put.
    #[tokio::test] async fn answers_as_the_script_does() {
        let top = crate::plat::tmp::dir("mech-list");
        let dirs = ["", "a", "a b", "a/b", "a/b/c", "a/b/c/d", "B", ".hid", "a/.git", "a/ü"];
        let names = ["p.step", "x.STEP.gz", "x.stp.GZ", "x.stepz", "x.stpz", "x.STPX", "x.osd", "x.gz", "P.STEP", "q.StP", "x.sc", "x.solidcraft", "i.IGES", "i.igs", "s.stl", "m.3MF", "o.obj", "g.glb", "v.png", "n.txt", "step", ".step", "a.step.bak", "two  spaces .step", " lead.step", "tail.step ", "tab\t.step",
            "-n.step", "$(x)`y`'\".step", "ü ñ 日本.step", "\u{1}\u{81}.step", "a.b.png", "*.step"];
        let mut s = 0x9E3779B97F4A7C15u64;
        for round in 0..60 {
            let root = top.join(format!("r{round}"));
            for d in dirs { if rng(&mut s) % 3 > 0 { fs::create_dir_all(root.join("mech").join(d)).unwrap(); } }
            fs::create_dir_all(&root).unwrap();
            for _ in 0..rng(&mut s) % 40 {
                let d = root.join("mech").join(dirs[rng(&mut s) % dirs.len()]); if !d.is_dir() { continue }
                let n = names[rng(&mut s) % names.len()];
                if cfg!(windows) && (n.contains(['\\', '\t', '\r', '"', '*', '\u{1}']) || n.ends_with(' ')) { continue }
                let len = [0, 1, 255, 256, 65535, 65536, 262144, 262145, 700001][rng(&mut s) % 9];
                let body: Vec<u8> = (0..len).map(|_| rng(&mut s) as u8).collect();
                let _ = fs::write(d.join(n), body);
            }
            #[cfg(unix)] if round % 3 == 0 && root.join("mech").is_dir() {
                use std::os::unix::fs::symlink;
                fs::write(root.join("out.step"), "outside").unwrap(); fs::create_dir_all(root.join("far")).unwrap(); fs::write(root.join("far/f.step"), "far").unwrap();
                let _ = symlink("../out.step", root.join("mech/link.step")); let _ = symlink("../far", root.join("mech/linkdir")); let _ = symlink("nowhere", root.join("mech/dead.step")); let _ = fs::create_dir(root.join("mech/dir.step"));
            }
            let sums = Sums::default(); let want = script(&root.to_string_lossy()).await;
            for _ in 0..2 { assert_eq!((want.code, Some(&want.out)), (0, sums.list(&root).as_ref()), "round {round}"); }
        }
        let _ = fs::remove_dir_all(&top);
    }

    #[tokio::test] async fn four_hundred_at_most_and_none_without_a_folder() {
        let top = crate::plat::tmp::dir("mech-list-400"); let sums = Sums::default();
        assert_eq!(sums.list(&top).as_deref(), Some("")); assert_eq!(script(&top.to_string_lossy()).await.out, "");
        assert_eq!(sums.list(&top.join("gone")), None);
        fs::create_dir_all(top.join("mech/z")).unwrap();
        for i in 0..430 { fs::write(top.join(format!("mech/{}p{i}.step", if i % 5 == 0 { "z/" } else { "" })), format!("{i}")).unwrap(); }
        let got = sums.list(&top).unwrap(); assert_eq!(got.lines().count(), 400); assert_eq!(got, script(&top.to_string_lossy()).await.out);
        let _ = fs::remove_dir_all(&top);
    }

    /// What the hub does not decide itself is the script's answer, its errors and exit code included.
    #[cfg(unix)] #[tokio::test] async fn odd_files_are_left_to_the_script() {
        use std::os::unix::{ffi::OsStrExt, fs::{symlink, PermissionsExt}};
        let top = crate::plat::tmp::dir("mech-list-odd");
        let odd: [(&str, &dyn Fn(&Path)); 10] = [
            ("newline", &|m| fs::write(m.join("a\nb.step"), "x").unwrap()),
            ("newline-dir", &|m| { fs::create_dir(m.join("x\nmech")).unwrap(); fs::write(m.join("x\nmech/ok.step"), "x").unwrap() }),
            ("cr", &|m| fs::write(m.join("cr\r.step"), "x").unwrap()),
            ("cr-dir", &|m| { fs::create_dir(m.join("a\rb")).unwrap(); fs::write(m.join("a\rb/ok.step"), "x").unwrap() }),
            ("backslash", &|m| fs::write(m.join("back\\slash.step"), "x").unwrap()),
            ("backslash-dir", &|m| { fs::create_dir(m.join("a\\b")).unwrap(); fs::write(m.join("a\\b/ok.step"), "x").unwrap() }),
            ("turkish", &|m| fs::write(m.join("a.İGS"), "x").unwrap()),
            ("not-utf8", &|m| { let _ = fs::write(m.join(std::ffi::OsStr::from_bytes(b"\xff.step")), "x"); }),
            ("no-read", &|m| { fs::write(m.join("z.step"), "x").unwrap(); fs::set_permissions(m.join("z.step"), fs::Permissions::from_mode(0)).unwrap() }),
            ("no-dir", &|m| { fs::create_dir(m.join("d")).unwrap(); fs::write(m.join("d/z.step"), "x").unwrap(); fs::set_permissions(m.join("d"), fs::Permissions::from_mode(0)).unwrap() }),
        ];
        for (n, make) in odd {
            let root = top.join(n); let m = root.join("mech"); fs::create_dir_all(&m).unwrap(); fs::write(m.join("ok.step"), "ok").unwrap(); make(&m);
            // root reads everything, and macOS makes no name that is not UTF-8: then the hub's own answer has to be the script's
            let (a, b) = (run(&root.to_string_lossy()).await, script(&root.to_string_lossy()).await); assert_eq!((a.code, &a.out), (b.code, &b.out), "{n}");
            if let Some(o) = Sums::default().list(&root) { assert_eq!((0, &o), (b.code, &b.out), "{n}"); assert!(n.starts_with("no"), "{n} is the script's"); }
            if n == "no-dir" { fs::set_permissions(m.join("d"), fs::Permissions::from_mode(0o700)).unwrap(); }
        }
        let root = top.join("linked"); fs::create_dir_all(root.join("real")).unwrap(); fs::write(root.join("real/a.step"), "x").unwrap(); symlink("real", root.join("mech")).unwrap();
        assert_eq!(Sums::default().list(&root).as_deref(), Some("")); assert_eq!(script(&root.to_string_lossy()).await.out, "");
        let _ = fs::remove_dir_all(&top);
    }

    /// The second listing reads no file; a changed file, also one of the same size, is read again.
    #[test] fn unchanged_files_are_read_once() {
        let top = crate::plat::tmp::dir("mech-list-once"); fs::create_dir_all(top.join("mech")).unwrap(); let sums = Sums::default();
        for i in 0..20 { let p = top.join(format!("mech/p{i}.step")); fs::write(&p, vec![b's'; 1000]).unwrap(); old(&p); }
        let first = sums.list(&top).unwrap(); assert_eq!(sums.read.load(Relaxed), 20_000);
        assert_eq!(sums.list(&top).unwrap(), first); assert_eq!(sums.read.load(Relaxed), 20_000, "nothing changed");
        fs::write(top.join("mech/p3.step"), vec![b't'; 1000]).unwrap();
        assert_ne!(sums.list(&top).unwrap(), first); assert_eq!(sums.read.load(Relaxed), 21_000);
        sums.list(&top); assert_eq!(sums.read.load(Relaxed), 22_000, "just written: not kept yet");
        let _ = fs::remove_dir_all(&top);
    }
}
