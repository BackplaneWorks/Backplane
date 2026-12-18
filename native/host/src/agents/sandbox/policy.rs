//! The sandbox policy a person chooses: a profile (Off, Workspace, Strict), the network switch and extra folders, for the hub
//! (`sandbox.*`) and for one project (`sandbox.project.<id>.*`, empty: the hub's). Pure: settings in, policy out, and the checks
//! `setting.set` runs on every value before it is stored (a folder an agent must never be given is refused here, not at launch).
use std::path::{Component, Path, PathBuf};

pub const PROFILE: &str = "sandbox.profile";
pub const NET: &str = "sandbox.net";
pub const RW: &str = "sandbox.rw";
pub const RO: &str = "sandbox.ro";
pub const PROJECT_PREFIX: &str = "sandbox.project.";
/// The most extra folders of one kind (a list longer than a page is a mistake, and every folder is a mount and a rule).
pub const MAX_PATHS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile { Off, Workspace, Strict }
impl Profile {
    pub fn parse(s: &str) -> Option<Profile> { match s { "off" => Some(Profile::Off), "workspace" => Some(Profile::Workspace), "strict" => Some(Profile::Strict), _ => None } }
    pub fn id(self) -> &'static str { match self { Profile::Off => "off", Profile::Workspace => "workspace", Profile::Strict => "strict" } }
    pub fn title(self) -> &'static str { match self { Profile::Off => "Off", Profile::Workspace => "Workspace", Profile::Strict => "Strict" } }
}

/// What applies to one launch. `from_project`: which parts the project set itself (the rest is the hub's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy { pub profile: Profile, pub net: bool, pub rw: Vec<PathBuf>, pub ro: Vec<PathBuf>, pub profile_from_project: bool, pub net_from_project: bool }
impl Policy {
    pub fn off() -> Policy { Policy { profile: Profile::Off, net: true, rw: vec![], ro: vec![], profile_from_project: false, net_from_project: false } }
}

pub fn project_key(project: &str, part: &str) -> String { format!("{PROJECT_PREFIX}{project}.{part}") }
/// `sandbox.project.<id>.<part>` → (id, part). Project ids hold no dot.
pub fn split_project_key(key: &str) -> Option<(&str, &str)> { let rest = key.strip_prefix(PROJECT_PREFIX)?; let (id, part) = rest.rsplit_once('.')?; (!id.is_empty()).then_some((id, part)) }

pub fn lines(v: &str) -> Vec<String> { v.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect() }

/// The policy for a launch in `project` ("" for none): the project's own profile and network choice where set, the hub's
/// otherwise; extra folders are the hub's and the project's together. A stored value that no longer parses counts as unset.
pub fn resolve(get: &dyn Fn(&str) -> String, project: &str, home: &Path) -> Policy {
    let own = |part: &str| if project.is_empty() { String::new() } else { get(&project_key(project, part)) };
    let (pp, pn) = (Profile::parse(&own("profile")), match own("net").as_str() { "on" => Some(true), "off" => Some(false), _ => None });
    let profile = pp.or_else(|| Profile::parse(&get(PROFILE))).unwrap_or(Profile::Off);
    let net = pn.unwrap_or(get(NET) != "off");
    let paths = |hub_key: &str, part: &str| { let mut out: Vec<PathBuf> = vec![];
        for l in lines(&get(hub_key)).into_iter().chain(lines(&own(part))) { if let Ok(p) = check_path(&l, home) { if !out.contains(&p) { out.push(p) } } }
        out };
    Policy { profile, net, rw: paths(RW, "rw"), ro: paths(RO, "ro"), profile_from_project: pp.is_some(), net_from_project: pn.is_some() }
}

/// Folders under a home that hold logins and keys: never writable by an agent, hidden from it in Strict, and never accepted as an extra folder.
pub const CREDENTIALS: &[&str] = &[".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".config/gcloud", ".config/gh", ".config/op", ".password-store", ".netrc", ".git-credentials", ".npmrc", ".pypirc",
    ".local/share/keyrings", "Library/Keychains", "AppData/Roaming/Microsoft/Credentials", "AppData/Local/Microsoft/Credentials", "AppData/Roaming/Microsoft/Protect", "AppData/Roaming/gcloud", "AppData/Roaming/GitHub CLI"];
/// Windows' own trees, under any drive: as SYSTEM, for a path that starts with a drive letter.
const WINDOWS_SYSTEM: &[&str] = &["windows", "program files", "program files (x86)", "programdata"];
/// System trees no extra folder may name (or lie in): writable they are the machine, and readable they already are.
const SYSTEM: &[&str] = &["/bin", "/sbin", "/lib", "/lib32", "/lib64", "/usr", "/etc", "/boot", "/dev", "/proc", "/sys", "/var/lib", "/var/log", "/var/run", "/root", "/System", "/Library", "/private/etc", "/private/var/db",
    "/Applications", "/snap", "/nix"];

pub fn credentials(home: &Path) -> Vec<PathBuf> { CREDENTIALS.iter().map(|c| home.join(c)).collect() }

/// `~` and `~/x` under `home`; anything else as written.
pub fn expand(raw: &str, home: &Path) -> PathBuf {
    if raw == "~" { return home.to_path_buf() }
    if let Some(r) = raw.strip_prefix("~/") { return home.join(r) }
    PathBuf::from(raw)
}
/// The path without `.` and doubled separators. `..` is refused before this is called.
fn tidy(p: &Path) -> PathBuf { let mut out = PathBuf::new(); for c in p.components() { match c { Component::CurDir => {}, c => out.push(c.as_os_str()) } } out }

/// `p` is `base` or inside it. Windows compares names without case and with either separator, as its file system does.
fn within(p: &Path, base: &Path) -> bool {
    if cfg!(windows) { let low = |x: &Path| PathBuf::from(x.to_string_lossy().to_lowercase().replace('/', "\\")); low(p).starts_with(low(base)) } else { p.starts_with(base) }
}

/// An extra folder a person typed, as the absolute path to allow, or why it is refused (said in Settings as written here).
pub fn check_path(raw: &str, home: &Path) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() { return Err("Type a folder.".into()) }
    if raw.len() > 1024 || raw.chars().any(|c| c.is_control()) { return Err("That is not a folder path.".into()) }
    let p = expand(raw, home);
    let windows_abs = { let b = raw.as_bytes(); b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') };
    if !p.is_absolute() && !windows_abs { return Err("Use a full path: it starts with / or ~/.".into()) }
    if p.components().any(|c| c == Component::ParentDir) { return Err("Write the folder without \"..\".".into()) }
    let p = tidy(&p);
    if p.parent().is_none() || (windows_abs && p.components().count() <= 2) { return Err("The whole disk cannot be opened to agents. Name one folder.".into()) }
    if within(&p, home) && within(home, &p) { return Err("Your whole home folder cannot be opened to agents. Name one folder in it.".into()) }
    if within(home, &p) { return Err(format!("{} holds your home folder. Name one folder in it.", p.display())) }
    for c in credentials(home) { if within(&p, &c) || within(&c, &p) { return Err(format!("{} holds logins and keys. It stays closed to agents.", short(&c, home))) } }
    for s in SYSTEM { let s = Path::new(s); if p == s || p.starts_with(s) { return Err(format!("{} is part of the system. Agents can read it already and never write it.", s.display())) } }
    if windows_abs { if let Some(top) = raw[3..].split(['\\', '/']).find(|x| !x.is_empty()) { if WINDOWS_SYSTEM.contains(&top.to_lowercase().as_str()) { return Err(format!("{}{top} is part of the system. Agents can read it already and never write it.", &raw[..3])) } } }
    Ok(p)
}
/// A path as a person reads it: `~/x` under their home.
pub fn short(p: &Path, home: &Path) -> String { match p.strip_prefix(home) { Ok(r) if !home.as_os_str().is_empty() => if r.as_os_str().is_empty() { "~".into() } else { format!("~/{}", r.display()).replace('\\', "/") }, _ => p.display().to_string() } }

/// `setting.set`'s check of a `sandbox.*` value; Ok for any other key. An empty value (the setting removed) is always accepted.
pub fn validate_setting(key: &str, value: &str, home: &Path) -> Result<(), String> {
    let part = if let Some((_, part)) = split_project_key(key) { part } else { match key { PROFILE => "profile", NET => "net", RW => "rw", RO => "ro", _ if key.starts_with("sandbox.") => return Err("There is no such sandbox setting.".into()), _ => return Ok(()) } };
    if value.is_empty() { return Ok(()) }
    match part {
        "profile" => Profile::parse(value).map(|_| ()).ok_or_else(|| "The sandbox is off, workspace or strict.".to_string()),
        "net" => matches!(value, "on" | "off").then_some(()).ok_or_else(|| "The sandbox's network is on or off.".to_string()),
        "rw" | "ro" => { let l = lines(value); if l.len() > MAX_PATHS { return Err(format!("At most {MAX_PATHS} folders.")) } for x in &l { check_path(x, home)?; } Ok(()) }
        _ => Err("There is no such sandbox setting.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    fn home() -> PathBuf { PathBuf::from("/home/user") }
    #[cfg(unix)] #[test] fn dangerous_folders_are_refused_with_a_reason() {
        let h = home();
        for bad in ["/", "~", "/home", "/home/user", "~/", "~/.ssh", "~/.ssh/keys", "~/.aws", "~/.gnupg", "~/.config", "~/.config/gh", "/etc", "/etc/ssh", "/usr/local/bin", "relative/dir", "../x", "/data/../etc", "", "  ", "/proc/1", "/var/lib", "~/.netrc", "/home/user/.git-credentials", "C:\\", "a\nb"] {
            assert!(check_path(bad, &h).is_err(), "{bad:?} must be refused");
        }
        assert!(check_path("~/.ssh", &h).unwrap_err().contains("logins and keys"));
        assert!(check_path("/", &h).unwrap_err().contains("whole disk"));
        assert!(check_path("~", &h).unwrap_err().contains("whole home"));
        assert_eq!(check_path("~/datasets", &h).unwrap(), PathBuf::from("/home/user/datasets"));
        assert_eq!(check_path("/data/./models//x/", &h).unwrap(), PathBuf::from("/data/models/x"));
        assert_eq!(check_path("  /mnt/parts lib ", &h).unwrap(), PathBuf::from("/mnt/parts lib"));
        assert!(check_path("C:\\Users\\user\\parts", Path::new("C:\\Users\\user")).is_ok() || cfg!(not(windows)));
    }
    #[cfg(unix)] #[test] fn a_project_overrides_the_profile_and_network_and_adds_folders() {
        let s = |k: &str| match k { PROFILE => "workspace", NET => "on", RW => "/data/shared\n~/.ssh\n", "sandbox.project.p1.profile" => "strict", "sandbox.project.p1.net" => "off", "sandbox.project.p1.rw" => "/data/p1\n/data/shared", "sandbox.project.p2.profile" => "bogus", _ => "" }.to_string();
        let hub = resolve(&s, "", &home());
        assert_eq!((hub.profile, hub.net, hub.profile_from_project), (Profile::Workspace, true, false));
        assert_eq!(hub.rw, vec![PathBuf::from("/data/shared")], "a stored folder that is refused today is not used");
        let p1 = resolve(&s, "p1", &home());
        assert_eq!((p1.profile, p1.net, p1.profile_from_project, p1.net_from_project), (Profile::Strict, false, true, true));
        assert_eq!(p1.rw, vec![PathBuf::from("/data/shared"), PathBuf::from("/data/p1")]);
        let p2 = resolve(&s, "p2", &home());
        assert_eq!((p2.profile, p2.profile_from_project), (Profile::Workspace, false), "a value that does not parse is the hub's");
        assert_eq!(resolve(&|_| String::new(), "p", &home()), Policy::off(), "nothing set: off, as before the sandbox existed");
    }
    #[cfg(unix)] #[test] fn setting_values_are_checked_before_they_are_stored() {
        let h = home();
        assert!(validate_setting("agent.model", "anything", &h).is_ok());
        assert!(validate_setting(PROFILE, "strict", &h).is_ok() && validate_setting(PROFILE, "", &h).is_ok() && validate_setting(PROFILE, "Strict", &h).is_err());
        assert!(validate_setting(NET, "off", &h).is_ok() && validate_setting(NET, "maybe", &h).is_err());
        assert!(validate_setting(RW, "/data/a\n~/b", &h).is_ok());
        assert!(validate_setting(RW, "/data/a\n~/.ssh", &h).unwrap_err().contains("~/.ssh"));
        assert!(validate_setting("sandbox.project.p1.ro", "/", &h).is_err() && validate_setting("sandbox.project.p1.profile", "off", &h).is_ok());
        assert!(validate_setting("sandbox.project.p1.nope", "x", &h).is_err() && validate_setting("sandbox.nope", "x", &h).is_err());
        let many = (0..MAX_PATHS + 1).map(|i| format!("/data/{i}")).collect::<Vec<_>>().join("\n");
        assert!(validate_setting(RO, &many, &h).unwrap_err().contains("At most"));
        assert_eq!(split_project_key("sandbox.project.p1794-5.rw"), Some(("p1794-5", "rw")));
    }
    /// The same refusals in Windows' own paths: a drive, either separator, names in any case.
    #[cfg(windows)] #[test] fn windows_folders_are_checked_as_windows_reads_them() {
        let h = PathBuf::from("C:\\Users\\user");
        for bad in ["C:\\", "D:/", "C:\\Users", "C:\\Users\\user", "c:\\users\\USER", "~", "~/.ssh", "C:\\Users\\user\\.SSH\\keys", "C:/Users/user/.aws", "C:\\Windows\\System32", "c:\\program files\\x", "C:\\ProgramData", "\\data", "/data/shared", "relative\\dir", "C:\\data\\..\\Windows", "~/AppData/Roaming/Microsoft/Credentials", ""] {
            assert!(check_path(bad, &h).is_err(), "{bad:?} must be refused");
        }
        assert!(check_path("~/.ssh", &h).unwrap_err().contains("logins and keys"));
        assert!(check_path("C:\\Windows", &h).unwrap_err().contains("part of the system"));
        assert_eq!(check_path("~/datasets", &h).unwrap(), PathBuf::from("C:\\Users\\user\\datasets"));
        assert_eq!(check_path("D:\\parts lib", &h).unwrap(), PathBuf::from("D:\\parts lib"));
        assert!(validate_setting(RW, "D:\\data\\a\n~/b", &h).is_ok() && validate_setting(RW, "D:\\data\n~/.ssh", &h).unwrap_err().contains("~/.ssh"));
        let s = |k: &str| match k { PROFILE => "workspace", RW => "D:\\shared\n~/.ssh\n", "sandbox.project.p1.rw" => "D:\\p1", _ => "" }.to_string();
        assert_eq!(resolve(&s, "p1", &h).rw, vec![PathBuf::from("D:\\shared"), PathBuf::from("D:\\p1")]);
        assert_eq!(short(Path::new("C:\\Users\\user\\a\\b"), &h), "~/a/b");
    }
    #[cfg(unix)] #[test] fn paths_read_as_a_person_wrote_them() {
        assert_eq!(short(Path::new("/home/user/a/b"), &home()), "~/a/b"); assert_eq!(short(Path::new("/data/x"), &home()), "/data/x"); assert_eq!(short(&home(), &home()), "~");
    }
}
