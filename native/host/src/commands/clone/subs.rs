//! A clone's submodules, a step of its own after the main repository: one that cannot be fetched is named in a note, and the project stays.
//!
//! First git fetches all of them, eight at once. When one fails twice git stops there, and what it had fetched by then is left without its
//! files, although a plain `submodule update` says it is done (its commit matches already). So after a failure each is taken by itself with
//! `--force` (the folder is a new one of ours: there is no work in it to lose), and what is inside it in the same way.
//!
//! A submodule's address can hold a password or a token, also as the user name alone: what is said names its path, its host and one of the
//! reasons below, never its address or git's own words.
use super::*;
use std::collections::{BTreeMap, HashMap};

/// How many submodules git fetches at once (sshd by default refuses some of more than ten sign-ins at a time).
const JOBS_ARG: &str = "8";
/// A server that sends nothing at all for this many seconds is given up (git's own default is never). Only for submodules over http(s).
const SILENT_S: &str = if cfg!(test) { "1" } else { "30" };
/// Submodules named in the note; the rest are counted.
const NAMED: usize = 20;
/// A host that did not answer for this many submodules in a row is not asked for the rest.
const DEAD: u32 = 2;

fn cmd(url: &str, dir: &Path) -> tokio::process::Command {
    let mut c = git_cmd(url);
    c.current_dir(dir).env("GIT_HTTP_LOW_SPEED_LIMIT", "1").env("GIT_HTTP_LOW_SPEED_TIME", SILENT_S);
    c
}
/// What a short git command in `dir` prints ("" when it fails).
async fn read(url: &str, dir: &Path, args: &[&str]) -> String {
    let mut c = cmd(url, dir); c.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    c.output().await.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}
/// The submodules of the repository in `dir` that have an address: (path, host, whether the address is relative), in the tree's order.
async fn list(url: &str, dir: &Path) -> Vec<(String, String, bool)> {
    let links = read(url, dir, &["ls-files", "-s", "-z"]).await;
    let conf = read(url, dir, &["config", "-z", "-f", ".gitmodules", "--get-regexp", r"^submodule\..*\.(path|url)$"]).await;
    let mut by: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    for (k, v) in conf.split('\0').filter_map(|e| e.split_once('\n')) {
        if let Some(n) = k.strip_suffix(".path") { by.entry(n).or_default().0 = v } else if let Some(n) = k.strip_suffix(".url") { by.entry(n).or_default().1 = v }
    }
    let of: BTreeMap<&str, &str> = by.into_values().filter(|(p, u)| !p.is_empty() && !u.is_empty()).collect();
    links.split('\0').filter_map(|l| l.strip_prefix("160000 ")?.split_once('\t')).filter_map(|(_, p)| { let a = of.get(p)?; Some((p.to_string(), host_of(a, url), relative(a))) }).collect()
}
/// As git tells them: a relative address is one of these two.
fn relative(addr: &str) -> bool { addr.starts_with("./") || addr.starts_with("../") }
/// The host of a submodule's address (`parent`'s for a relative one), without a user, password or port. "" when there is none to name.
fn host_of(addr: &str, parent: &str) -> String {
    let a = if relative(addr) { parent } else { addr };
    let auth = match a.split_once("://") { Some((_, r)) => r.split('/').next().unwrap_or(""), None => a.split_once(':').map_or("", |(h, _)| h) };
    let h = auth.rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("");
    if h.len() <= 100 && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') { h.to_lowercase() } else { String::new() }
}

/// Why a submodule was not fetched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Why { Offline, DiskFull, SignIn, Key, HostKey, Missing, Commit, Kind, LongName, Other }
pub(super) fn why(tail: &str) -> Why {
    let t = tail.to_lowercase(); let any = |w: &[&str]| w.iter().any(|w| t.contains(w));
    if any(&["no space left on device"]) { Why::DiskFull }
    else if any(&["filename too long", "file name too long"]) { Why::LongName }
    else if any(&["host key verification failed"]) { Why::HostKey }
    else if any(&["permission denied (publickey"]) { Why::Key }
    else if any(&["could not read username", "could not read password", "terminal prompts disabled", "authentication failed", "invalid username or password", "returned error: 401", "returned error: 403"]) { Why::SignIn }
    else if any(&["could not resolve", "unreachable", "timed out", "timeout", "failed to connect", "couldn't connect", "could not connect", "unable to connect", "connection refused", "connection reset", "operation too slow"]) { Why::Offline }
    else if any(&["did not contain", "not our ref"]) { Why::Commit }
    else if any(&["not allowed"]) { Why::Kind }
    else if any(&["not found", "not exported", "does not appear to be a git repository", "does not exist"]) { Why::Missing }
    else { Why::Other }
}
fn words(w: Why, host: &str) -> String {
    let h = match host { "" => "its server", "github.com" => "GitHub", h => h };
    match w {
        Why::Offline => format!("no connection to {h}"),
        Why::DiskFull => "the disk is full".into(),
        Why::SignIn => format!("{h} needs you to sign in, or it isn't there"),
        Why::Key => format!("{h} didn't accept this machine's SSH key"),
        Why::HostKey => format!("SSH couldn't check the host key of {h}"),
        Why::Missing => "not found, or private".into(),
        Why::Commit => "the version this project uses isn't in its repository".into(),
        Why::Kind => "Git doesn't fetch submodules from that kind of address".into(),
        Why::LongName => "a file name in it is too long for this machine".into(),
        Why::Other => "Git couldn't fetch it".into(),
    }
}
/// The note about the submodules that are not there: each one's path and reason, and how to get them later.
pub(super) fn note(bad: &[(String, String)]) -> String {
    let clean = |p: &str| p.chars().filter(|c| !c.is_control()).take(200).collect::<String>();
    let mut l: Vec<String> = bad.iter().take(NAMED).map(|(p, w)| format!("{} ({w})", clean(p))).collect();
    if bad.len() > NAMED { l.push(format!("and {} more", bad.len() - NAMED)) }
    let (n, them) = if bad.len() == 1 { ("1 submodule".to_string(), "it") } else { (format!("{} submodules", bad.len()), "them") };
    format!("{n} didn't download: {}. The rest of the project is here. To get {them} later, run git submodule update --init --recursive in the folder.", l.join("; "))
}

/// A submodule that is not there. `follows`: its address is relative, and so is that of every submodule it is in: it is where the main repository is.
struct Miss { dir: PathBuf, path: String, shown: String, host: String, why: Why, follows: bool }
/// A repository whose submodules are to be fetched: its folder, what its submodules' paths are shown under, and `Miss::follows` of it.
type Todo = Vec<(PathBuf, String, bool)>;
struct Fetch<'a> { id: &'a str, url: &'a str, cancel: &'a tokio::sync::Notify, cancelled: &'a AtomicBool, /** submodules in a row a host did not answer for */ silent: HashMap<String, u32>, full: bool }
impl Fetch<'_> {
    async fn run(&self, c: tokio::process::Command) -> Result<(), Option<String>> { watch(self.id, c, self.cancel, self.cancelled).await }
    /// One submodule by itself. Ok(None): it is there; Ok(Some): why not; Err: cancelled.
    async fn one(&mut self, dir: &Path, path: &str, host: &str) -> Result<Option<Why>, ()> {
        let fetched = dir.join(path).join(".git").exists(); // only its files are missing: that needs no connection
        if self.full { return Ok(Some(Why::DiskFull)) }
        if !fetched && !host.is_empty() && self.silent.get(host).is_some_and(|n| *n >= DEAD) { return Ok(Some(Why::Offline)) }
        let mut c = cmd(self.url, dir); c.args(["--literal-pathspecs", "submodule", "update", "--init", "--checkout", "--force", "--progress", "--", path]);
        let w = match self.run(c).await { Ok(()) => None, Err(None) => return Err(()), Err(Some(tail)) => Some(why(&tail)) };
        match w { Some(Why::DiskFull) => self.full = true, Some(Why::Offline) => *self.silent.entry(host.to_string()).or_default() += 1, _ => { self.silent.remove(host); } }
        // left as one that was never fetched: an empty folder, which a later `submodule update --init` fills
        if w.is_some() { read(self.url, dir, &["--literal-pathspecs", "submodule", "deinit", "-q", "-f", "--", path]).await; }
        Ok(w)
    }
    /// Every submodule of `todo`, and those inside them. Ok: the ones that are not there; Err: cancelled.
    async fn all(&mut self, mut todo: Todo) -> Result<Vec<Miss>, ()> {
        let mut bad = vec![];
        while let Some((dir, at, follows)) = todo.pop() {
            if !dir.join(".gitmodules").is_file() { continue }
            let mut c = cmd(self.url, &dir); c.args(["submodule", "update", "--init", "--recursive", "--progress", "--jobs", JOBS_ARG]);
            match self.run(c).await { Ok(()) => continue, Err(None) => return Err(()), Err(Some(_)) => {} }
            for (path, host, relative) in list(self.url, &dir).await {
                let (shown, follows) = (format!("{at}{path}"), follows && relative);
                match self.one(&dir, &path, &host).await? {
                    None => todo.push((dir.join(&path), format!("{shown}/"), follows)),
                    Some(why) => bad.push(Miss { dir: dir.clone(), path, shown, host, why, follows }),
                }
            }
        }
        Ok(bad)
    }
}
/// The main repository's address, and with it that of every submodule that follows it, made `to` (git's own `submodule sync`).
async fn move_to(url: &str, top: &Path, to: &str) { read(url, top, &["remote", "set-url", "origin", to]).await; read(url, top, &["submodule", "sync", "-q", "--recursive"]).await; }

/// Fetch the submodules of the clone in `top`, which came from `url`. Ok: those that are not there and why; Err: cancelled.
///
/// `other`: the address that would have been tried next (ssh after https). A submodule with a relative address is where the main repository is, so
/// one refused for access may be let in there: the clone is moved to that address, when it lets this machine in at all, and they are taken again.
/// Nothing that is here already is fetched twice. When none comes that way either, the clone is moved back.
pub(super) async fn fetch(id: &str, url: &str, other: Option<&str>, top: &Path, cancel: &tokio::sync::Notify, cancelled: &AtomicBool) -> Result<Vec<(String, String)>, ()> {
    let mut f = Fetch { id, url, cancel, cancelled, silent: HashMap::new(), full: false };
    let mut bad = f.all(vec![(top.to_path_buf(), String::new(), true)]).await?;
    let refused = |m: &Miss| m.follows && matches!(m.why, Why::SignIn | Why::Missing);
    if let Some(to) = other.filter(|_| bad.iter().any(refused)) {
        let mut c = cmd(to, top); c.args(["ls-remote", "-q", "--", to, "HEAD"]);
        if ssh_is_ours() { c.env("GIT_SSH_COMMAND", format!("{SSH} -o ConnectTimeout=20")); } // a network that drops ssh is not waited for longer
        match f.run(c).await {
            Err(None) => return Err(()),
            Err(Some(_)) => {}
            Ok(()) => {
                move_to(url, top, to).await;
                let (again, mut left): (Vec<Miss>, Vec<Miss>) = bad.into_iter().partition(refused);
                let mut came: Todo = vec![];
                for m in again { if f.one(&m.dir, &m.path, &m.host).await?.is_none() { came.push((m.dir.join(&m.path), format!("{}/", m.shown), true)) } else { left.push(m) } }
                if came.is_empty() { move_to(url, top, url).await }
                left.extend(f.all(came).await?);
                bad = left;
            }
        }
    }
    Ok(bad.into_iter().map(|m| (m.shown, words(m.why, &m.host))).collect())
}
