//! Bloodroute (Settings > Labs, off by default): XZCendence's PCB autorouter, written in Blood, beside the bundled router (kroute.rs),
//! which stays the default. docs/bloodroute.md.
//!
//! Its repository carries no licence, so Backplane ships neither its source nor a program made from it. Turning the switch on fetches one
//! exact commit from GitHub onto this computer, with the official Blood compiler by its checksum, and builds it here. The compiler is
//! deleted afterwards. Nothing of it runs before that, and the program only ever sees copies of a board (agents/mcp/bloodroute.rs).
use super::sexpr;
use crate::{
    hub::Hub,
    proc::{tokio_cmd, Kind},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub const SETTING: &str = "labs.bloodroute";
/// What the hub tells its clients about the install (`set_info`): {"state": "working" | "failed" | "ready", "note"}.
pub const INFO: &str = "bloodroute";
pub const LABEL: &str = "Bloodroute";
/// The fork Backplane builds from, and the one commit of it. A new pin is read before it is set here (docs/bloodroute.md).
pub const REPO: &str = "https://github.com/BackplaneWorks/bloodroute.git";
pub const COMMIT: &str = "3732799a59425a4d2529447df665660daf58f9ce";
const COMPILER: &str = "0.0.30";
/// (os, arch, the compiler's archive, its sha256 as the release lists it, the least Clang it needs)
type Pin = (&'static str, &'static str, &'static str, &'static str, u32);
const PINS: &[Pin] = &[
    ("linux", "x86_64", "linux-x86_64", "634709a5df3dcea0b6922ad6d48c426cfe92987f1457c4a13e678ab4915cf1ab", 16),
    ("linux", "aarch64", "linux-arm64", "db755c912a1de54152ba1cb7bebcc0cf7266356416df4f29e650df3bae96a387", 18),
    ("macos", "aarch64", "macos-arm64", "302e8fa1c7cdf15822870f8c4577eb7fd1f4796f06beedba6f545f2ac55007ed", 17),
];
const PROGRAM: &str = "bloodroute";

fn pin(os: &str, arch: &str) -> Option<&'static Pin> {
    PINS.iter().find(|p| p.0 == os && p.1 == arch)
}
pub fn supported() -> bool { pin(std::env::consts::OS, std::env::consts::ARCH).is_some() }
/// Why the switch cannot be turned on here, in the person's words.
pub const UNSUPPORTED: &str = "Bloodroute does not run on this computer yet. It needs Linux, or a Mac with Apple silicon.";
pub const ABOUT: &str = "An experimental second router for agents, by XZCendence. Backplane's own router stays the default. Turning it on downloads the source and a compiler (about 140 MB) from GitHub and builds it on this computer.";

fn root(home: &Path) -> PathBuf { home.join("bloodroute") }
/// Where the program of this pin is once built. Another pin or compiler is another folder, so an update builds its own.
pub fn program(home: &Path) -> PathBuf { root(home).join(format!("{}-{COMPILER}", &COMMIT[..12])).join(PROGRAM) }
pub fn ready(home: &Path) -> bool { supported() && program(home).is_file() }

/// The switch as Settings shows it on every client: whether it can be used here, and its note.
pub fn view(home: &Path, on: bool, info: &Value) -> Value {
    let told: Value = serde_json::from_str(info[INFO].as_str().unwrap_or("")).unwrap_or_default();
    let (state, note) = if !supported() {
        ("unsupported", UNSUPPORTED.to_string())
    } else if !on {
        ("off", ABOUT.to_string())
    } else if ready(home) {
        ("ready", "On. Agents in new threads can route a board with it. Backplane's own router stays the default.".to_string())
    } else if told["state"] == "failed" {
        ("failed", format!("Could not be set up: {} Turn it off and on to try again.", told["note"].as_str().unwrap_or("")))
    } else {
        ("working", told["note"].as_str().filter(|n| !n.is_empty()).unwrap_or("Setting up…").to_string())
    };
    json!({"supported": supported(), "on": on && supported(), "state": state, "note": note})
}

async fn say(hub: &Arc<Hub>, state: &str, note: &str) {
    if hub.set_info(INFO, &json!({"state": state, "note": note}).to_string()).await { hub.bump_views() }
}

/// The switch was turned on, or the hub started with it on: the program is built if this pin's is not there. Once at a time.
pub fn ensure(hub: &Arc<Hub>) {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    if !supported() || crate::copy::on() || ready(&hub.cfg.home) { return }
    let hub = hub.clone();
    tokio::spawn(async move {
        let Ok(_one) = ONE.try_lock() else { return };
        if ready(&hub.cfg.home) { return }
        say(&hub, "working", "Setting up…").await;
        match install(&hub).await {
            Ok(()) => say(&hub, "ready", "").await,
            Err(why) => {
                eprintln!("bloodroute: not set up: {why}");
                say(&hub, "failed", &format!("{}.", why.trim_end_matches('.'))).await
            }
        }
    });
}
/// At the hub's start.
pub async fn start(hub: &Arc<Hub>) { if hub.setting(SETTING).await.as_deref() == Some("on") { ensure(hub) } }

/// A folder that goes when its owner does, whatever ended it.
pub struct Scratch(pub PathBuf);
impl Scratch {
    pub fn new(dir: PathBuf) -> Result<Self, String> {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        private(&dir);
        Ok(Self(dir))
    }
}
impl Drop for Scratch { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
/// The Blood compiler refuses a cache that others may write to.
fn private(dir: &Path) {
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)); }
    #[cfg(not(unix))] let _ = dir;
}

async fn done(c: &mut tokio::process::Command, secs: u64, what: &str) -> Result<String, String> {
    let out = tokio::time::timeout(Duration::from_secs(secs), crate::proc::output_in_group(c, None)).await
        .map_err(|_| format!("{what} took longer than {secs} s"))?
        .map_err(|e| format!("{what} did not start: {e}"))?;
    if out.status.success() { return Ok(String::from_utf8_lossy(&out.stdout).into_owned()) }
    let err = String::from_utf8_lossy(&out.stderr);
    let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(300).collect::<String>();
    Err(format!("{what} failed ({}){}{last}", out.status, if last.is_empty() { "" } else { ": " }))
}
/// The major version in `clang --version` ("Ubuntu clang version 21.1.8", "Apple clang version 17.0.0").
fn clang_major(said: &str) -> Option<u32> {
    said.split("clang version ").nth(1)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}
/// A command with nothing of the hub's environment but the PATH: no key, token or account setting reaches what it runs.
fn bare(program: &Path, args: &[&str], tmp: &Path) -> tokio::process::Command {
    let mut argv = vec!["/usr/bin/env".to_string(), "-i".into(), format!("PATH={}", std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()))];
    for k in ["HOME", "TMPDIR"] { argv.push(format!("{k}={}", tmp.display())) }
    argv.push(format!("BLOOD_CACHE_DIR={}", tmp.join("cache").display()));
    argv.push(program.to_string_lossy().into_owned());
    argv.extend(args.iter().map(|a| a.to_string()));
    super::checkrun::low_priority(&argv)
}

async fn install(hub: &Arc<Hub>) -> Result<(), String> {
    let (_, _, suffix, digest, clang) = *pin(std::env::consts::OS, std::env::consts::ARCH).ok_or(UNSUPPORTED)?;
    let home = &hub.cfg.home;
    // asked before anything is downloaded
    let need = if cfg!(target_os = "macos") { "It needs Xcode's command line tools (Clang 17 or newer): run xcode-select --install" }
        else { "It needs Clang to build: install your system's clang package" };
    let have = done(tokio_cmd(Kind::Local, "clang").arg("--version"), 20, "clang --version").await.ok().and_then(|s| clang_major(&s));
    match have {
        None => return Err(need.into()),
        Some(v) if v < clang => return Err(format!("It needs Clang {clang} or newer, and this computer has {v}")),
        _ => {}
    }
    let stage = Scratch::new(root(home).join("building"))?;
    let (src, tools, tmp) = (stage.0.join("src"), stage.0.join("blood"), stage.0.join("tmp"));
    for d in [&src, &tools, &tmp, &tmp.join("cache")] { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; private(d) }

    say(hub, "working", "Downloading the source…").await;
    let git = |kind: Kind, args: &[&str]| {
        let mut c = tokio_cmd(kind, crate::settings::tools_install::git_program());
        c.args(["-c", "core.hooksPath=/dev/null", "-c", "credential.helper=", "-C"]).arg(&src).args(args).env("GIT_TERMINAL_PROMPT", "0");
        c
    };
    done(&mut git(Kind::Local, &["init", "-q"]), 30, "git init").await?;
    done(&mut git(Kind::Net, &["fetch", "-q", "--depth", "1", REPO, COMMIT]), 180, "The download of the source").await?;
    done(&mut git(Kind::Local, &["checkout", "-q", "--detach", COMMIT]), 30, "git checkout").await?;
    let got = done(&mut git(Kind::Local, &["rev-parse", "HEAD"]), 30, "git rev-parse").await?;
    if got.trim() != COMMIT { return Err("The source is not the commit Backplane checked".into()) }

    say(hub, "working", "Downloading the compiler (about 140 MB)…").await;
    let archive = stage.0.join("blood.tar.gz");
    let url = format!("https://github.com/anomalyco/blood/releases/download/v{COMPILER}/blood-{COMPILER}-{suffix}.tar.gz");
    done(tokio_cmd(Kind::Net, "curl").args(["-q", "-fsSL", "--proto", "=https", "--connect-timeout", "15", "--max-time", "1200", "-o"]).arg(&archive).arg(url), 1210, "The download of the compiler").await?;
    let file = archive.clone();
    let sum = tokio::task::spawn_blocking(move || super::install::sha256_file(&file)).await.map_err(|e| e.to_string())??;
    if sum != digest { return Err("The compiler's checksum does not match the one Backplane expects".into()) }
    done(tokio_cmd(Kind::Local, "tar").arg("-xzf").arg(&archive).arg("-C").arg(&tools), 300, "Unpacking the compiler").await?;

    say(hub, "working", "Building it on this computer…").await;
    let out = stage.0.join(PROGRAM);
    let mut build = bare(&tools.join("blood"), &["build", "bloodroute.main", "-o", &out.to_string_lossy()], &tmp);
    done(build.current_dir(&src), 1200, "The build").await?;
    // it starts here, and is the program it should be
    let sample = done(&mut bare(&out, &["--sample"], &tmp), 30, "The built program").await?;
    if serde_json::from_str::<Value>(&sample).ok().filter(Value::is_object).is_none() { return Err("The built program does not answer as expected".into()) }
    let to = program(home);
    let dir = to.parent().unwrap_or(home);
    std::fs::create_dir_all(dir).and_then(|_| std::fs::rename(&out, &to)).map_err(|e| format!("cannot put the program in {}: {e}", dir.display()))?;
    // the programs of earlier pins
    for e in std::fs::read_dir(root(home)).into_iter().flatten().flatten() {
        if e.path() != dir && e.path() != stage.0 && e.path().is_dir() && e.path().join(PROGRAM).is_file() { let _ = std::fs::remove_dir_all(e.path()); }
    }
    Ok(())
}

// A run ---------------------------------------------------------------------------------------------------------------------------

/// What one run is asked: the nets to route (None: all), whether their unlocked tracks may be replaced, and how long to look.
pub struct Ask { pub nets: Option<Vec<String>>, pub ripup: bool, pub secs: u64, pub plan: Value }

/// The plan file of a run. Without `ripup` the copper on the board stays (`--keep`), and Bloodroute's own fallback to the thinnest tracks is
/// off: with it, it shuts pads in that the net class's sizes reach (measured on StickHub, docs/bloodroute.md).
/// Nets that were not asked for are skipped, and with `ripup` their copper is kept by name.
pub fn plan_of(ask: &Ask, board_nets: &[String]) -> Value {
    let mut plan = if ask.plan.is_object() { ask.plan.clone() } else { json!({}) };
    if !ask.ripup && plan["thin_if_stuck"].is_null() { plan["thin_if_stuck"] = json!(false) }
    if let Some(want) = &ask.nets {
        let others: Vec<&String> = board_nets.iter().filter(|n| !n.is_empty() && !want.contains(n)).collect();
        let mut add = |key: &str, rows: Vec<Value>| { let mut all = plan[key].as_array().cloned().unwrap_or_default(); all.extend(rows); plan[key] = json!(all) };
        add("nets", others.iter().map(|n| json!({"match": n, "skip": true})).collect());
        if ask.ripup { add("keep", others.iter().map(|n| json!({"match": n})).collect()) }
    }
    plan
}

/// Runs the program on the board `dir/board.kicad_pcb` (a copy) and leaves `dir/routed.kicad_pcb`. Its own report comes back, for what it
/// measured; whether the nets are joined is for KiCad's DRC to say. Dropping the future ends the program.
pub async fn run(program: &Path, dir: &Path, ask: &Ask, plan: &Value) -> Result<Value, String> {
    let at = |n: &str| dir.join(n).to_string_lossy().into_owned();
    std::fs::write(at("plan.json"), plan.to_string()).map_err(|e| e.to_string())?;
    let (board, out, report, plan, secs) = (at("board.kicad_pcb"), at("routed.kicad_pcb"), at("report.json"), at("plan.json"), ask.secs.to_string());
    let mut args = vec![board.as_str(), "-o", &out, "--report", &report, "-p", &plan, "--time", &secs];
    if !ask.ripup { args.push("--keep") }
    // it looks at the clock between steps: a step under way may go on for a while
    let limit = ask.secs + ask.secs / 2 + 60;
    let mut c = bare(program, &args, dir);
    let ran = tokio::time::timeout(Duration::from_secs(limit), crate::proc::output_in_group(&mut c, None)).await
        .map_err(|_| format!("Bloodroute did not finish within {limit} s and was stopped"))?
        .map_err(|e| format!("Bloodroute did not start: {e}"))?;
    let said = String::from_utf8_lossy(&ran.stderr);
    match ran.status.code() {
        // 3: links stay open
        Some(0 | 3) => {}
        Some(2) => return Err(format!("Bloodroute refused the plan: {}", said.lines().filter_map(|l| l.strip_prefix("plan: ")).take(8).collect::<Vec<_>>().join("; "))),
        _ => {
            let why = said.lines().find(|l| l.starts_with("blood trap:") || l.starts_with("bloodroute:")).unwrap_or("no reason given").chars().take(300).collect::<String>();
            return Err(format!("Bloodroute stopped with an error ({}): {why}", ran.status));
        }
    }
    if !Path::new(&out).is_file() { return Err("Bloodroute wrote no board".into()) }
    Ok(std::fs::read(&report).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null))
}

// What a run changed ----------------------------------------------------------------------------------------------------------------

/// The change from one board file to another, as `kicad_edit` ops.
#[derive(Default, Debug)]
pub struct Change { pub gone: Vec<String>, pub add: Vec<Value>, pub tracks: usize, pub vias: usize, pub length: f64 }
impl Change {
    /// One commit: what goes first, then what comes.
    pub fn ops(&self) -> Vec<Value> {
        let mut ops = vec![];
        if !self.gone.is_empty() { ops.push(json!({"delete": self.gone})) }
        if !self.add.is_empty() { ops.push(json!({"add": self.add})) }
        ops
    }
}

const COPPER: [&str; 3] = ["segment", "arc", "via"];
/// (net names by number, for a file that numbers them)
fn net_names(forms: &[&[u8]]) -> HashMap<String, String> {
    forms.iter().filter(|f| f.starts_with(b"(net ")).map(|f| { let n = sexpr::parse(f); (n.arg(0).to_string(), n.arg(1).to_string()) }).collect()
}
fn net_of(s: &sexpr::Sx, names: &HashMap<String, String>) -> String {
    let n = s.attr("net");
    names.get(n).cloned().unwrap_or_else(|| n.to_string())
}
/// Every net of the board, by name.
pub fn nets(board: &[u8]) -> Option<Vec<String>> {
    let forms = sexpr::forms(board)?;
    let names = net_names(&forms);
    let mut all: Vec<String> = names.values().cloned().collect();
    // a newer file names the net at each pad and lists none
    if all.is_empty() {
        for f in forms.iter().filter(|f| f.starts_with(b"(footprint")) { all.extend(sexpr::parse(f).all("pad").map(|p| p.attr("net").to_string())) }
    }
    all.retain(|n| !n.is_empty());
    all.sort(); all.dedup();
    Some(all)
}
/// What keeps a board from being routed with its tracks replaced: tuning patterns own their tracks, and KiCad would draw them again.
pub fn has_patterns(board: &[u8]) -> bool { sexpr::forms(board).is_some_and(|f| f.iter().any(|f| f.starts_with(b"(generated"))) }

fn squeezed(f: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(f.len());
    for &b in f { if b.is_ascii_whitespace() { if out.last() != Some(&b' ') { out.push(b' ') } } else { out.push(b) } }
    out
}
fn id_of(s: &sexpr::Sx) -> String { let u = s.attr("uuid"); if u.is_empty() { s.attr("tstamp").to_string() } else { u.to_string() } }
fn mm(s: &sexpr::Sx, name: &str, i: usize) -> Result<f64, String> {
    s.get(name).arg(i).parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("Bloodroute wrote a {} without {name}", s.name()))
}
fn at(s: &sexpr::Sx, name: &str) -> Result<[f64; 2], String> { Ok([mm(s, name, 0)?, mm(s, name, 1)?]) }

/// What `after` has changed of `before`. Everything but copper and Bloodroute's own clearings for pours has to be the same, byte for byte but
/// for spaces: a board changed any other way is refused, and nothing of it is used.
pub fn change(before: &[u8], after: &[u8]) -> Result<Change, String> {
    let (old, new) = (sexpr::forms(before).ok_or("The board file is incomplete")?, sexpr::forms(after).ok_or("Bloodroute wrote an incomplete board")?);
    let names = net_names(&old);
    let mut left: HashMap<Vec<u8>, usize> = HashMap::new();
    for f in &old { *left.entry(squeezed(f)).or_default() += 1 }
    let mut out = Change::default();
    for f in &new {
        if let Some(n) = left.get_mut(&squeezed(f)).filter(|n| **n > 0) { *n -= 1; continue }
        let s = sexpr::parse(f);
        let net = net_of(&s, &names);
        match s.name() {
            k @ ("segment" | "arc") => {
                let (from, to, width, layer) = (at(&s, "start")?, at(&s, "end")?, mm(&s, "width", 0)?, s.attr("layer"));
                out.tracks += 1;
                if k == "segment" {
                    out.length += (to[0] - from[0]).hypot(to[1] - from[1]);
                    out.add.push(json!({"track": {"from": from, "to": to, "width": width, "layer": layer, "net": net}}));
                } else {
                    let mid = at(&s, "mid")?;
                    out.length += arc_length(from, mid, to);
                    let p = |v: [f64; 2]| json!({"x_nm": super::kedit::nm(v[0]), "y_nm": super::kedit::nm(v[1])});
                    out.add.push(json!({"@type": "type.googleapis.com/kiapi.board.types.Arc", "start": p(from), "mid": p(mid), "end": p(to),
                        "width": {"value_nm": super::kedit::nm(width)}, "layer": super::kedit::layer_enum(layer), "net": {"name": net}}));
                }
            }
            "via" => {
                out.vias += 1;
                out.add.push(json!({"via": {"at": at(&s, "at")?, "size": mm(&s, "size", 0)?, "drill": mm(&s, "drill", 0)?, "net": net}}));
            }
            "zone" if s.get("keepout").attr("copperpour") == "not_allowed" && s.get("keepout").attr("tracks") == "allowed" => {
                let outline = s.get("polygon").get("pts").all("xy").map(|p| Ok([num(p.arg(0))?, num(p.arg(1))?])).collect::<Result<Vec<_>, String>>()?;
                let layers: Vec<&str> = match s.get("layers").args() { [] => vec![s.attr("layer")], l => l.iter().map(|l| l.text()).collect() };
                out.add.push(json!({"zone": {"name": s.attr("name"), "layers": layers, "outline": outline, "keepout": {"copper": true}}}));
            }
            k => return Err(format!("Bloodroute changed a {k} of the board, which it should not")),
        }
    }
    for f in old.iter() {
        let Some(n) = left.get_mut(&squeezed(f)).filter(|n| **n > 0) else { continue };
        *n -= 1;
        let s = sexpr::parse(f);
        // teardrops and its own clearings of an earlier run go with the tracks they belong to
        if !COPPER.contains(&s.name()) && s.name() != "zone" { return Err(format!("Bloodroute took a {} off the board, which it should not", s.name())) }
        if s.attr("locked") == "yes" { return Err("Bloodroute took a locked item off the board, which it should not".into()) }
        let id = id_of(&s);
        if id.is_empty() { return Err("The board has tracks without an id: open and save it in KiCad first".into()) }
        out.gone.push(id);
    }
    Ok(out)
}
fn num(s: &str) -> Result<f64, String> { s.parse().map_err(|_| format!("Bloodroute wrote `{s}` where a number belongs")) }
fn arc_length(a: [f64; 2], m: [f64; 2], b: [f64; 2]) -> f64 {
    let d = 2.0 * (a[0] * (m[1] - b[1]) + m[0] * (b[1] - a[1]) + b[0] * (a[1] - m[1]));
    if d.abs() < 1e-12 { return (b[0] - a[0]).hypot(b[1] - a[1]) }
    let q = |p: [f64; 2]| p[0] * p[0] + p[1] * p[1];
    let c = [(q(a) * (m[1] - b[1]) + q(m) * (b[1] - a[1]) + q(b) * (a[1] - m[1])) / d, (q(a) * (b[0] - m[0]) + q(m) * (a[0] - b[0]) + q(b) * (m[0] - a[0])) / d];
    let t = |p: [f64; 2]| (p[1] - c[1]).atan2(p[0] - c[0]);
    let tau = std::f64::consts::TAU;
    let (to_m, to_b) = ((t(m) - t(a)).rem_euclid(tau), (t(b) - t(a)).rem_euclid(tau));
    (a[0] - c[0]).hypot(a[1] - c[1]) * if to_m <= to_b { to_b } else { tau - to_b }
}

// KiCad's word on it -----------------------------------------------------------------------------------------------------------------

/// What KiCad's DRC says of a board: errors by type, and the nets with something unconnected.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct Drc { pub errors: std::collections::BTreeMap<String, usize>, pub open: usize, pub open_nets: Vec<String> }
impl Drc {
    pub fn of(report: &Value) -> Self {
        let mut d = Self::default();
        for v in report["violations"].as_array().into_iter().flatten().filter(|v| v["severity"] == "error") {
            *d.errors.entry(v["type"].as_str().unwrap_or("?").to_string()).or_default() += 1;
        }
        for u in report["unconnected_items"].as_array().into_iter().flatten() {
            d.open += 1;
            let said = u["items"][0]["description"].as_str().unwrap_or("");
            if let Some(n) = said.split_once('[').and_then(|(_, r)| r.split_once(']')).map(|(n, _)| n.to_string()) { if !d.open_nets.contains(&n) { d.open_nets.push(n) } }
        }
        d
    }
    /// The kinds of error there are more of here than in `before`.
    pub fn more_than(&self, before: &Self) -> Vec<String> {
        self.errors.iter().filter_map(|(k, n)| { let had = before.errors.get(k).copied().unwrap_or(0); (*n > had).then(|| format!("{} more {k}", n - had)) }).collect()
    }
}
/// KiCad's DRC of the copy `dir/name.kicad_pcb`, with its pours filled anew. None: no KiCad here, or no report in time.
pub async fn drc(hub: &Arc<Hub>, dir: &Path, name: &str) -> Option<Drc> {
    let cli = super::ipc::runtime(hub).await.cli;
    if cli.is_empty() { return None }
    let (board, out) = (dir.join(format!("{name}.kicad_pcb")), dir.join(format!("{name}.drc.json")));
    let argv: Vec<String> = [cli.as_str(), "pcb", "drc", "--format", "json", "--units", "mm", "--severity-error", "--refill-zones", "-o", &out.to_string_lossy(), &board.to_string_lossy()].iter().map(|s| s.to_string()).collect();
    let mut c = super::checkrun::low_priority(&argv);
    tokio::time::timeout(Duration::from_secs(180), crate::proc::output_in_group(&mut c, None)).await.ok()?.ok()?;
    serde_json::from_slice(&std::fs::read(&out).ok()?).ok().map(|v: Value| Drc::of(&v))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOARD: &str = r#"(kicad_pcb (version 20240108) (net 0 "") (net 1 "GND") (net 2 "/A (x)")
  (footprint "R" (layer "F.Cu") (uuid "f1") (at 1 1) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 2 "/A (x)")))
  (segment (start 0 0) (end 3 4) (width 0.2) (layer "F.Cu") (net 2) (uuid "s1"))
  (via (at 3 4) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 1) (uuid "v1")))"#;

    #[test] fn a_change_is_the_copper_that_came_and_went() {
        assert!(change(BOARD.as_bytes(), BOARD.replace('\n', "\n\n").as_bytes()).unwrap().ops().is_empty(), "spaces are no change");
        let after = BOARD.replace(r#"(segment (start 0 0) (end 3 4) (width 0.2) (layer "F.Cu") (net 2) (uuid "s1"))"#,
            r#"(segment (start 0 0) (end 6 8) (width 0.25) (layer "B.Cu") (net 2) (uuid "n1")) (via (at 6 8) (size 0.5) (drill 0.25) (layers "F.Cu" "B.Cu") (net 1) (uuid "n2"))"#);
        let c = change(BOARD.as_bytes(), after.as_bytes()).unwrap();
        assert_eq!((c.gone.clone(), c.tracks, c.vias, c.length), (vec!["s1".to_string()], 1, 1, 10.0));
        assert_eq!(c.ops(), vec![json!({"delete": ["s1"]}), json!({"add": [
            {"track": {"from": [0.0, 0.0], "to": [6.0, 8.0], "width": 0.25, "layer": "B.Cu", "net": "/A (x)"}},
            {"via": {"at": [6.0, 8.0], "size": 0.5, "drill": 0.25, "net": "GND"}}]})]);
    }
    #[test] fn a_board_changed_in_any_other_way_is_refused() {
        let b = BOARD.as_bytes();
        for (from, to) in [(r#"(at 1 1)"#, "(at 2 1)"), (r#"(net 1 "GND")"#, r#"(net 1 "VCC")"#)] { assert!(change(b, BOARD.replacen(from, to, 1).as_bytes()).is_err(), "{from}") }
        assert!(change(b, &b[..b.len() - 4]).unwrap_err().contains("incomplete"));
        let locked = BOARD.replace(r#"(uuid "s1")"#, r#"(locked yes) (uuid "s1")"#);
        let gone = locked.replace(r#"(segment (start 0 0) (end 3 4) (width 0.2) (layer "F.Cu") (net 2) (locked yes) (uuid "s1"))"#, "");
        assert!(change(locked.as_bytes(), gone.as_bytes()).unwrap_err().contains("locked"));
    }
    #[test] fn a_clearing_for_pours_and_an_arc_come_over() {
        let after = BOARD.replace(r#"(uuid "v1")))"#, r#"(uuid "v1"))
          (arc (start 1 0) (mid 0 1) (end -1 0) (width 0.2) (layer "F.Cu") (net 2) (uuid "n1"))
          (zone (net 0) (net_name "") (layers "F.Cu") (name "dry") (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour not_allowed) (footprints allowed)) (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))) (uuid "n2")))"#);
        let c = change(BOARD.as_bytes(), after.as_bytes()).unwrap();
        assert!((c.length - std::f64::consts::PI).abs() < 1e-9 && c.gone.is_empty(), "{c:?}");
        assert_eq!(c.add[0]["mid"], json!({"x_nm": "0", "y_nm": "1000000"}));
        assert_eq!(c.add[1]["zone"]["keepout"], json!({"copper": true}));
        assert!(super::super::kedit::batch::validate_ops(&c.ops(), true, "/p/a.kicad_pcb").is_ok());
    }
    #[test] fn the_plan_keeps_what_was_not_asked_for() {
        let nets = ["A", "B", "GND"].map(String::from);
        let ask = |nets: Option<&str>, ripup| Ask { nets: nets.map(|n| vec![n.to_string()]), ripup, secs: 10, plan: json!({"nets": [{"match": "A", "width_mm": 0.3}]}) };
        assert_eq!(plan_of(&ask(None, false), &nets), json!({"thin_if_stuck": false, "nets": [{"match": "A", "width_mm": 0.3}]}));
        assert_eq!(plan_of(&ask(Some("A"), true), &nets), json!({"nets": [{"match": "A", "width_mm": 0.3}, {"match": "B", "skip": true}, {"match": "GND", "skip": true}], "keep": [{"match": "B"}, {"match": "GND"}]}));
    }
    #[test] fn nets_of_an_old_and_a_new_file() {
        assert_eq!(nets(BOARD.as_bytes()).unwrap(), ["/A (x)", "GND"]);
        assert_eq!(nets(br#"(kicad_pcb (footprint "R" (pad "1" smd rect (net "B")) (pad "2" smd rect (net "A"))))"#).unwrap(), ["A", "B"]);
    }
    #[test] fn kicads_report_counts_errors_and_open_nets() {
        let r = |n: usize, open: usize| Drc::of(&json!({"violations": vec![json!({"type": "clearance", "severity": "error"}); n], "unconnected_items": vec![json!({"items": [{"description": "Track [VCC] on F.Cu, length 1 mm"}]}); open]}));
        assert_eq!((r(2, 3).open, r(2, 3).open_nets), (3, vec!["VCC".to_string()]));
        assert_eq!(r(2, 0).more_than(&r(1, 0)), ["1 more clearance"]);
        assert!(r(1, 0).more_than(&r(1, 0)).is_empty());
    }
    #[test] fn pins_are_whole_and_every_system_has_an_answer() {
        assert!(COMMIT.len() == 40 && PINS.iter().all(|p| p.3.len() == 64 && p.3.bytes().all(|b| b.is_ascii_hexdigit())));
        assert!(pin("windows", "x86_64").is_none() && pin("macos", "x86_64").is_none() && pin("linux", "x86_64").is_some());
        for (said, v) in [("Ubuntu clang version 21.1.8 (6ubuntu1)", Some(21)), ("Apple clang version 17.0.0 (clang-1700)", Some(17)), ("gcc 14", None)] { assert_eq!(clang_major(said), v) }
        let none = crate::plat::tmp::dir("bloodroute-view");
        let v = |on, told: &str| view(none.path(), on, &json!({INFO: told}));
        if supported() {
            assert_eq!((v(false, "")["state"].clone(), v(true, "")["state"].clone()), (json!("off"), json!("working")));
            let f = v(true, r#"{"state":"failed","note":"No Clang."}"#);
            assert!(f["state"] == "failed" && f["note"].as_str().unwrap().contains("No Clang."));
        } else { assert!(v(true, "")["on"] == false && v(true, "")["note"] == UNSUPPORTED) }
    }
}
