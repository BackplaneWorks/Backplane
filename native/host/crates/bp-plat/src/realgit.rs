//! The git a wrapper would start, started without the wrapper. macOS's `/usr/bin/git` is Apple's shim, which looks the real program up in
//! the selected developer folder on every start; Git for Windows' `cmd\git.exe` and `bin\git.exe` start `ucrt64\bin\git.exe` (or
//! `mingw64\bin`) as a second process. `find` answers that program with the variables its wrapper adds, so what it starts sees the same
//! environment, or None: start `git` as before. Looked at again on every call (a few stats), so a git installed, upgraded, removed or
//! switched with `xcode-select` while the hub runs is seen. Never used for an agent's or a person's own shell; Linux has no wrapper.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, PartialEq)]
pub struct RealGit { pub program: PathBuf, pub env: Vec<(String, String)> }

/// What an answer was made from; another one is looked up when any of it changes.
#[derive(Clone, Debug, PartialEq)]
struct Seen { program: PathBuf, len: u64, modified: Option<std::time::SystemTime>, path: std::ffi::OsString }
impl Seen {
    fn of(program: PathBuf, path: &std::ffi::OsStr) -> Option<Seen> {
        let m = std::fs::metadata(&program).ok().filter(|m| m.is_file())?;
        Some(Seen { len: m.len(), modified: m.modified().ok(), program, path: path.to_os_string() })
    }
}
type Kept = Mutex<Option<(Seen, Option<Arc<RealGit>>)>>;

#[cfg(target_os = "macos")]
pub fn find() -> Option<Arc<RealGit>> {
    static KEPT: Kept = Mutex::new(None);
    // a developer folder named by the environment is the shim's business
    if std::env::var_os("DEVELOPER_DIR").is_some() { return None }
    // no link: the shim's own default, when the Command Line Tools are there (`ask` checks that the shim means the same one)
    let dev = std::fs::read_link("/var/db/xcode_select_link").unwrap_or_else(|_| "/Library/Developer/CommandLineTools".into());
    find_mac(&KEPT, Path::new("/usr/bin/git"), &dev, &std::env::var_os("PATH")?)
}
/// The git under `dev` when the first git on `path` is `shim`. None until the shim has answered once, on a thread of its own: nobody waits
/// for it, and a shim that fails or hangs leaves everything as it was. A folder without a git never gets that far, so nothing here can
/// make macOS offer to install the tools.
#[cfg(any(target_os = "macos", all(unix, test)))]
fn find_mac(kept: &'static Kept, shim: &Path, dev: &Path, path: &std::ffi::OsStr) -> Option<Arc<RealGit>> {
    let first = std::env::split_paths(path).map(|d| d.join("git")).find(|f| !f.is_absolute() || f.is_file())?;
    if first != shim || !dev.is_absolute() { return None }
    let seen = Seen::of(dev.join("usr/bin/git"), path)?;
    let mut g = kept.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, git)) = g.as_ref() { if *s == seen { return git.clone() } }
    *g = Some((seen.clone(), None)); drop(g);
    let shim = shim.to_path_buf();
    std::thread::spawn(move || {
        let env = ask(&shim).zip(ask(&seen.program)).and_then(|(a, b)| added(&a, &b));
        let mut g = kept.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some((s, git)), Some(env)) = (g.as_mut(), env) { if *s == seen { *git = Some(Arc::new(RealGit { program: seen.program.clone(), env })) } }
    });
    None
}
/// The environment a program started by `git` sees.
#[cfg(any(target_os = "macos", all(unix, test)))]
fn ask(git: &Path) -> Option<String> {
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, git).args(["-c", "alias.bp-env=!/usr/bin/env", "bp-env"]).current_dir("/").stdin(std::process::Stdio::null()).output().ok()?;
    if o.status.success() { String::from_utf8(o.stdout).ok() } else { None }
}
/// What the shim adds: the variables of `shim` (its `env` output) that `real` has not, or has with another value. None when that is not all
/// there is between them: one is missing, or the search path or git's own (GIT_EXEC_PATH: another git) differs.
#[cfg(any(target_os = "macos", test))]
fn added(shim: &str, real: &str) -> Option<Vec<(String, String)>> {
    let (s, r): (Vec<&str>, Vec<&str>) = (shim.lines().collect(), real.lines().collect());
    if !s.iter().any(|l| l.starts_with("GIT_EXEC_PATH=")) { return None }
    let mut add = vec![];
    for l in s.iter().filter(|l| !r.contains(l)) {
        let (k, v) = l.split_once('=')?;
        if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') || k == "PATH" || k.starts_with("GIT_") { return None }
        add.push((k.to_string(), v.to_string()));
    }
    let known = |l: &str| l.split_once('=').is_some_and(|(k, _)| add.iter().any(|(a, _)| a == k));
    if r.iter().any(|l| !s.contains(l) && !known(l)) { return None }
    Some(add)
}

#[cfg(windows)]
pub fn find() -> Option<Arc<RealGit>> {
    static KEPT: Kept = Mutex::new(None);
    let path = std::env::var_os("PATH")?;
    // the git a bare `git` starts: beside this program and in Windows' folders first, as std looks (none of those is a Git's `cmd`)
    let own = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from);
    let first = own.into_iter().chain(sys.iter().map(|s| s.join("System32"))).chain(sys.clone()).chain(std::env::split_paths(&path))
        .find(|d| !d.is_absolute() || d.join("git.exe").is_file() || d.join("git").is_file())?;
    if !first.join("git.exe").is_file() || !first.file_name().is_some_and(|n| n.eq_ignore_ascii_case("cmd") || n.eq_ignore_ascii_case("bin")) { return None }
    let mut have = ["ucrt64", "mingw64", "clangarm64", "mingw32"].into_iter().filter_map(|s| Some((s, Seen::of(first.parent()?.join(s).join("bin").join("git.exe"), &path)?)));
    let (name, seen) = have.next()?;
    if have.next().is_some() { return None }
    let mut g = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, git)) = g.as_ref() { if *s == seen { return git.clone() } }
    // the wrapper names its folders by their real path
    let git = crate::plat::fs::canonicalize(first.parent()?).ok().and_then(|top| {
        // settings of the wrapper's own (MSYS=...), or a Git without the shell's folder: its business
        if top.join("etc").join("git-bash.config").exists() || !top.join("usr").join("bin").is_dir() { return None }
        let system32 = sys.map(|s| s.join("System32").to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let env = wrapper_env(top.to_str()?, name, &|k| std::env::var(k).ok(), &|d| !d.eq_ignore_ascii_case(&system32) && Path::new(d).is_dir())?;
        Some(Arc::new(RealGit { program: top.join(name).join("bin").join("git.exe"), env }))
    });
    *g = Some((seen, git.clone()));
    git
}
/// What Git for Windows' wrapper sets before it starts `<top>\<name>\bin\git.exe` (git-wrapper.c, setup_environment): git.exe does this by
/// itself only in newer versions, and in another order.
#[cfg(any(windows, test))]
fn wrapper_env(top: &str, name: &str, var: &dyn Fn(&str) -> Option<String>, folder: &dyn Fn(&str) -> bool) -> Option<Vec<(String, String)>> {
    let mut env = vec![("MSYSTEM".to_string(), name.to_ascii_uppercase())];
    if var("PLINK_PROTOCOL").is_none() { env.push(("PLINK_PROTOCOL".into(), "ssh".into())) }
    let home = match var("HOME") {
        Some(h) => h,
        None => {
            let h = var("HOMEPATH").map(|p| format!("{}{p}", var("HOMEDRIVE").unwrap_or_default())).filter(|h| folder(h)).or_else(|| var("USERPROFILE"))?;
            env.push(("HOME".into(), h.clone())); h
        }
    };
    // the wrapper leaves a long one out
    if home.is_empty() || home.len() > 240 || top.starts_with(r"\\") { return None }
    env.push(("PATH".into(), format!(r"{top}\{name}\bin;{top}\usr\bin;{home}{}bin;{}", if home.ends_with('\\') { "" } else { r"\" }, var("PATH")?)));
    Some(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn only_what_the_shim_adds_is_taken_and_anything_else_is_left_to_it() {
        let real = "A=1\nMANPATH=/m\nPATH=/x:/usr/bin\nGIT_EXEC_PATH=/d/git-core\n";
        let shim = "A=1\nCPATH=/usr/local/include\nMANPATH=/sdk/man:/m\nPATH=/x:/usr/bin\nGIT_EXEC_PATH=/d/git-core\nSDKROOT=/sdk\n";
        let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(added(shim, real), Some(vec![kv("CPATH", "/usr/local/include"), kv("MANPATH", "/sdk/man:/m"), kv("SDKROOT", "/sdk")]));
        assert_eq!(added(real, real), Some(vec![]));
        assert_eq!(added(&shim.replace("A=1\n", ""), real), None, "the shim takes one away");
        assert_eq!(added(&shim.replace("/x:", "/y:"), real), None, "another search path");
        assert_eq!(added(&shim.replace("/d/", "/e/"), real), None, "another git");
        assert_eq!(added("", ""), None, "no answer");
    }

    #[test] fn windows_gets_what_the_wrapper_sets() {
        let get = |vars: &'static [(&'static str, &'static str)]| move |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let run = |vars, folder: bool| wrapper_env(r"C:\Program Files\Git", "ucrt64", &get(vars), &|_| folder).map(|e| e.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>());
        const FRESH: &[(&str, &str)] = &[("HOMEDRIVE", "C:"), ("HOMEPATH", r"\Users\alex"), ("USERPROFILE", r"D:\p"), ("PATH", r"C:\a;C:\b")];
        assert_eq!(run(FRESH, true).unwrap(), ["MSYSTEM=UCRT64", "PLINK_PROTOCOL=ssh", r"HOME=C:\Users\alex", r"PATH=C:\Program Files\Git\ucrt64\bin;C:\Program Files\Git\usr\bin;C:\Users\alex\bin;C:\a;C:\b"]);
        assert_eq!(run(FRESH, false).unwrap()[2], r"HOME=D:\p", "a home share that is away");
        assert_eq!(run(&[("HOME", r"C:\h"), ("PLINK_PROTOCOL", "x"), ("PATH", "P")], true).unwrap(), ["MSYSTEM=UCRT64", r"PATH=C:\Program Files\Git\ucrt64\bin;C:\Program Files\Git\usr\bin;C:\h\bin;P"], "what is set stays");
        assert_eq!(run(&[("PATH", "P")], true), None); assert_eq!(run(&[("HOME", ""), ("PATH", "P")], true), None);
    }

    /// A shim and a git that count their starts, as macOS has them.
    /// `-u _`: macOS's sh loses the shell's `_` on the way through two scripts and keeps it through one; the real shim and git are no scripts.
    #[cfg(unix)] #[test] fn the_shim_is_started_once_and_again_only_when_the_git_changes() {
        use std::os::unix::fs::PermissionsExt;
        static KEPT: Kept = Mutex::new(None);
        let d = crate::plat::tmp::dir("realgit"); let (bin, dev, log) = (d.join("bin"), d.join("dev"), d.join("log"));
        let write = |f: &Path, body: String| { std::fs::create_dir_all(f.parent().unwrap()).unwrap(); let t = f.with_extension("new"); std::fs::write(&t, body).unwrap(); std::fs::set_permissions(&t, std::fs::Permissions::from_mode(0o755)).unwrap(); std::fs::rename(&t, f).unwrap(); };
        let (shim, real) = (bin.join("git"), dev.join("usr/bin/git"));
        write(&shim, format!("#!/bin/sh\necho shim >> '{}'\nSDKROOT=/sdk exec '{}' \"$@\"\n", log.display(), real.display()));
        let find = |dev: &Path| find_mac(&KEPT, &shim, dev, bin.as_os_str());
        let wait = |dev: &Path| { for _ in 0..500 { if let Some(g) = find(dev) { return g } std::thread::sleep(std::time::Duration::from_millis(10)) } panic!("no answer from the shim") };
        let shims = || std::fs::read_to_string(&log).unwrap_or_default().lines().count();
        assert_eq!(find(&dev), None, "no git in the developer folder"); assert_eq!(shims(), 0, "and the shim, which would offer to install one, is not started");
        write(&real, "#!/bin/sh\nGIT_EXEC_PATH=/core exec /usr/bin/env -u _\n".into());
        assert_eq!(find(&dev), None, "the first start does not wait");
        let g = wait(&dev);
        assert_eq!((g.program.as_path(), g.env.as_slice()), (real.as_path(), &[("SDKROOT".to_string(), "/sdk".to_string())][..]));
        for _ in 0..100 { assert!(find(&dev).is_some()) }
        assert_eq!(shims(), 1, "a hundred gits, one look");
        write(&real, "#!/bin/sh\n# upgraded\nGIT_EXEC_PATH=/core exec /usr/bin/env -u _\n".into());
        assert_eq!(find(&dev), None, "an upgraded git is looked at again"); wait(&dev); assert_eq!(shims(), 2);
        // a git of the person's own before it on the PATH: never the shim's
        let mine = d.join("mine"); write(&mine.join("git"), "#!/bin/sh\n".into());
        assert_eq!(find_mac(&KEPT, &shim, &dev, &std::env::join_paths([&mine, &bin]).unwrap()), None);
        std::fs::remove_file(&real).unwrap(); assert_eq!(find(&dev), None, "gone: back to the shim");
        let _ = std::fs::remove_dir_all(&d);
    }
}
