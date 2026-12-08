//! The person's time zone: `zone.report {zone}` (a phone says
//! where it is: kept as `person.tz.device`) and `zone.set {zone}` (Settings; "" or "auto" follows the phone). The hub keeps each zone's POSIX
//! rule as the setting `tz.rule.<name>`, read from the footer line of the system's TZif file, so routines follow daylight saving.
//! Not ported: parsing and evaluating a POSIX rule belongs with
//! the routines, which are the bots lane's; a rule here is only checked to be a plausible footer.
use crate::{api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::{path::{Component, Path, PathBuf}, sync::Arc};

/// Zone.valid: segments of letters, digits, `_` `+` `-` joined by `/`, no leading `/`, 1 to 64 characters.
pub fn valid(name: &str) -> bool {
    (1..=64).contains(&name.chars().count()) && name.split('/').all(|s| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '+' | '-')))
}
/// Zone.utc
pub fn utc(name: &str) -> bool { matches!(name, "UTC" | "Etc/UTC" | "Etc/UCT" | "UCT") }
/// Zone.fixed.rule: "+0530" (date +%z) as a POSIX rule `<+0530>-5:30`.
pub fn fixed_rule(z: &str) -> String {
    let (sign, hh, mm) = (z.chars().take(1).collect::<String>(), z.chars().skip(1).take(2).collect::<String>(), z.chars().skip(3).take(2).collect::<String>());
    let (h, m): (u32, u32) = (hh.parse().unwrap_or(0), mm.parse().unwrap_or(0));
    format!("<{z}>{}{h}{}", if sign == "-" { "" } else { "-" }, if m == 0 { String::new() } else { format!(":{mm}") })
}
/// A footer is a plausible POSIX rule: a name, then an offset.
fn plausible(rule: &str) -> bool { !rule.is_empty() && rule.len() <= 128 && rule.chars().all(|c| !c.is_control()) && rule.chars().any(|c| c.is_ascii_digit()) && !rule.starts_with(['/', '#']) }

/// Extract the POSIX TZ rule footer from a TZif v2/v3 file's bytes.
pub(crate) fn tzif_footer(bytes: &[u8]) -> Option<String> {
    if !bytes.starts_with(b"TZif") { return None }
    let trimmed = bytes.trim_ascii_end();
    let line = trimmed.rsplit(|&b| b == b'\n').next()?;
    let footer = std::str::from_utf8(line).ok()?.trim();
    (plausible(footer) && crate::present::tz::Rule::parse(footer).is_some()).then(|| footer.to_string())
}

/// Split a path containing a `zoneinfo` directory component into `(zoneinfo_root, iana_name)`.
/// Strips a leading `posix/` or `right/` subdirectory when present (e.g. `.../zoneinfo/posix/Europe/Prague`).
fn split_zoneinfo_path(path: &Path) -> Option<(PathBuf, String)> {
    let comps: Vec<_> = path.components().collect();
    let idx = comps.iter().rposition(|c| matches!(c, Component::Normal(s) if *s == "zoneinfo"))?;
    let mut root = PathBuf::new();
    for c in &comps[..=idx] { root.push(c.as_os_str()); }
    let mut rest: Vec<&str> = comps[idx + 1..].iter().map(|c| c.as_os_str().to_str()).collect::<Option<Vec<_>>>()?;
    if rest.first().is_some_and(|s| matches!(*s, "posix" | "right")) && rest.len() > 1 {
        rest.remove(0);
    }
    let name = rest.join("/");
    valid(&name).then_some((root, name))
}

/// Follow symlink hops from `localtime` (e.g. `/etc/localtime` -> `/etc/static/localtime` -> `/nix/store/.../share/zoneinfo/Europe/Prague`)
/// to recover `(zoneinfo_root, iana_name)` without over-canonicalizing zone aliases once a `zoneinfo` root is seen.
fn resolve_localtime_symlink(localtime: &Path) -> Option<(PathBuf, String)> {
    let mut cur = localtime.to_path_buf();
    for _ in 0..16 {
        let Ok(target) = std::fs::read_link(&cur) else { break };
        let next = if target.is_absolute() {
            target
        } else {
            let parent = cur.parent().unwrap_or(Path::new("/"));
            std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()).join(target)
        };
        if let Some((root, name)) = split_zoneinfo_path(&next) {
            return Some((std::fs::canonicalize(&root).unwrap_or(root), name));
        }
        cur = next;
    }
    std::fs::canonicalize(localtime).ok().and_then(|p| split_zoneinfo_path(&p))
}

/// Candidate zoneinfo roots in priority order. When `BACKPLANE_ZONEINFO` is explicitly set it is used alone (for test isolation);
/// otherwise checks `TZDIR`, the root behind `localtime`, and standard Unix locations (including NixOS's `/etc/zoneinfo`).
fn zoneinfo_dirs_from(bp_zoneinfo: Option<PathBuf>, tzdir: Option<PathBuf>, localtime: &Path) -> Vec<PathBuf> {
    if let Some(dir) = bp_zoneinfo.filter(|p| !p.as_os_str().is_empty()) {
        return vec![dir];
    }
    let mut dirs = Vec::new();
    let mut push = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    if let Some(dir) = tzdir { push(dir); }
    if let Some((root, _)) = resolve_localtime_symlink(localtime) { push(root); }
    for std_dir in ["/etc/zoneinfo", "/usr/share/zoneinfo", "/var/db/timezone/zoneinfo", "/usr/share/lib/zoneinfo"] {
        push(PathBuf::from(std_dir));
    }
    dirs
}

fn zoneinfo_dirs() -> Vec<PathBuf> {
    zoneinfo_dirs_from(
        std::env::var_os("BACKPLANE_ZONEINFO").map(PathBuf::from),
        std::env::var_os("TZDIR").map(PathBuf::from),
        Path::new("/etc/localtime"),
    )
}

/// Search `dirs` for a TZif file for `name` and return the first usable POSIX rule found.
fn rule_file_in_dirs(dirs: &[PathBuf], name: &str) -> Option<String> {
    if !valid(name) { return None }
    for dir in dirs {
        if !dir.join(name).is_file() { continue }
        let r = rule_in(dir, name);
        if !r.is_empty() { return Some(r) }
    }
    None
}

fn rule_from_dirs(dirs: &[PathBuf], name: &str) -> String {
    if !valid(name) { return String::new() }
    if let Some(r) = rule_file_in_dirs(dirs, name) { return r }
    known(name).unwrap_or_default().to_string()
}

/// ZoneJob.rule: the zone's rule, "" when the name is not valid or the system does not know it. The footer is the last line of the TZif file
/// (`tail -n 1`); a zone it cannot read that way but the system knows is taken as the offset it has now (`TZ=<name> date +%z`).
/// A system with no file for the zone (Windows, or a minimal container without tzdata) takes the rule from the table built in (`known`).
pub fn rule(name: &str) -> String { rule_from_dirs(&zoneinfo_dirs(), name) }

/// Detect the machine's `(zone_name, posix_rule)` from environment and system files, reusing the same zoneinfo discovery
/// and built-in table fallback as `rule()` so NixOS and non-`/usr/share/zoneinfo` systems never fall back to `"UTC0"`.
pub(crate) fn machine_zone() -> (String, String) {
    #[cfg(windows)] {
        let name = std::env::var("TZ").ok().filter(|z| !z.is_empty()).or_else(windows_zone).unwrap_or_else(|| "UTC".into());
        let r = rule(&name);
        return (name, if r.is_empty() { "UTC0".into() } else { r });
    }
    #[cfg(not(windows))] {
        let tz_env = std::env::var("TZ").ok();
        let dirs = zoneinfo_dirs();
        machine_zone_unix(tz_env.as_deref(), Path::new("/etc/timezone"), Path::new("/etc/localtime"), &dirs)
    }
}

#[cfg(windows)]
fn windows_zone() -> Option<String> {
    use windows_sys::Win32::System::Time::{GetDynamicTimeZoneInformation, DYNAMIC_TIME_ZONE_INFORMATION};
    let mut z: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetDynamicTimeZoneInformation(&mut z) } == u32::MAX { return None }
    let n = z.TimeZoneKeyName.iter().position(|c| *c == 0).unwrap_or(z.TimeZoneKeyName.len());
    from_windows(&String::from_utf16_lossy(&z.TimeZoneKeyName[..n])).map(str::to_string)
}

#[cfg(any(not(windows), test))]
fn machine_zone_unix(tz_env: Option<&str>, etc_timezone: &Path, etc_localtime: &Path, dirs: &[PathBuf]) -> (String, String) {
    let or_utc0 = |r: String| if r.is_empty() { "UTC0".into() } else { r };
    if let Some(raw) = tz_env.map(str::trim).filter(|s| !s.is_empty()) {
        let spec = raw.strip_prefix(':').unwrap_or(raw);
        if spec.starts_with('/') {
            let p = Path::new(spec);
            if let Some((root, name)) = split_zoneinfo_path(p).or_else(|| resolve_localtime_symlink(p)) {
                if utc(&name) { return (name, "UTC0".into()) }
                if let Some(footer) = std::fs::read(p).ok().and_then(|b| tzif_footer(&b)) { return (name, footer) }
                let mut search = vec![root];
                for d in dirs { if !search.contains(d) { search.push(d.clone()); } }
                return (name.clone(), or_utc0(rule_from_dirs(&search, &name)));
            }
        } else if valid(spec) {
            let name = spec.to_string();
            if utc(&name) { return (name, "UTC0".into()) }
            let r = rule_from_dirs(dirs, &name);
            if !r.is_empty() { return (name, r) }
            if plausible(spec) && crate::present::tz::Rule::parse(spec).is_some() { return (name.clone(), name) }
            return (name, "UTC0".into());
        } else if plausible(spec) && crate::present::tz::Rule::parse(spec).is_some() {
            return (spec.to_string(), spec.to_string());
        }
    }
    let lt_link = resolve_localtime_symlink(etc_localtime);
    let etc_tz = std::fs::read_to_string(etc_timezone)
        .ok()
        .and_then(|s| s.lines().next().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string));
    let name = etc_tz
        .or_else(|| lt_link.as_ref().map(|(_, n)| n.clone()))
        .unwrap_or_else(|| "UTC".into());
    if utc(&name) { return (name, "UTC0".into()) }
    let mut search = dirs.to_vec();
    if let Some((root, _)) = &lt_link {
        if !search.contains(root) { search.push(root.clone()); }
    }
    if let Some(r) = rule_file_in_dirs(&search, &name) {
        if !r.is_empty() { return (name, r) }
    }
    if lt_link.as_ref().map_or(true, |(_, n)| n == &name) {
        if let Some(footer) = std::fs::read(etc_localtime).ok().and_then(|b| tzif_footer(&b)) {
            return (name, footer);
        }
    }
    (name.clone(), or_utc0(known(&name).unwrap_or_default().to_string()))
}
#[path = "zones_table.rs"] mod table;
/// Every built-in IANA zone and its POSIX rule, sorted by name.
pub fn all() -> &'static [(&'static str, &'static str)] { table::ZONES }
/// The built-in rule of an IANA zone (scripts/gen-zones.py, from tzdata).
pub fn known(name: &str) -> Option<&'static str> { table::ZONES.binary_search_by(|(k, _)| k.cmp(&name)).ok().map(|i| table::ZONES[i].1) }
/// The IANA zone of a Windows time zone key name ("Pacific Standard Time"), from CLDR's windowsZones.
pub fn from_windows(key: &str) -> Option<&'static str> { table::WINDOWS.binary_search_by(|(k, _)| k.cmp(&key)).ok().map(|i| table::WINDOWS[i].1) }

/// One option for the Settings time-zone dropdown: IANA name, current UTC offset, display label and POSIX abbreviations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneOption {
    pub name: &'static str,
    pub offset_secs: i64,
    pub offset: String,
    pub label: String,
    pub abbr: String,
}

/// All built-in IANA zones with their UTC offset at `now_secs`, sorted by `(offset_secs, name)`.
pub fn options_at(now_secs: u64) -> Vec<ZoneOption> {
    let mut out: Vec<ZoneOption> = table::ZONES.iter().map(|&(name, posix)| {
        let r = crate::present::tz::Rule::parse(posix).unwrap_or_else(crate::present::tz::Rule::utc);
        let offset_secs = r.offset_secs(now_secs);
        let offset = crate::present::tz::format_utc_offset(offset_secs);
        let label = format!("{name} ({offset})");
        let abbr = crate::present::tz::rule_abbrs(posix);
        ZoneOption { name, offset_secs, offset, label, abbr }
    }).collect();
    out.sort_by(|a, b| a.offset_secs.cmp(&b.offset_secs).then_with(|| a.name.cmp(b.name)));
    out
}

/// Display label for `name` at `now_secs`, e.g. `America/New_York (UTC-05:00)`, or `name` alone if unknown.
pub fn option_label_at(name: &str, now_secs: u64) -> String {
    let Some(posix) = known(name) else { return name.to_string() };
    let r = crate::present::tz::Rule::parse(posix).unwrap_or_else(crate::present::tz::Rule::utc);
    let offset = crate::present::tz::format_utc_offset(r.offset_secs(now_secs));
    format!("{name} ({offset})")
}
/// `rule` against one zoneinfo folder (the tests pass their own: the environment variable is process-wide, and tests that set it race).
fn rule_in(dir: &std::path::Path, name: &str) -> String {
    if !valid(name) { return String::new() }
    let path = dir.join(name);
    let Ok(bytes) = std::fs::read(&path) else { return String::new() };
    if !bytes.starts_with(b"TZif") { return String::new() }
    if let Some(footer) = tzif_footer(&bytes) { return footer }
    let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Local, "date");
    cmd.arg("+%z").env("TZDIR", dir);
    if path.is_absolute() { cmd.env("TZ", format!(":{}", path.display())); } else { cmd.env("TZ", name); }
    let out = cmd.output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if out.len() == 5 && (out.starts_with('+') || out.starts_with('-')) { fixed_rule(&out) } else { String::new() }
}

fn err(id: &Value, m: &str) -> Value { json!({"t":"reply","id":id,"ok":false,"error":m}) }
fn ok(id: &Value) -> Value { json!({"t":"reply","id":id,"ok":true}) }
fn ev(k: &str, v: &str, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }

pub struct ZoneRpc;
impl RpcHandler for ZoneRpc {
    fn methods(&self) -> &'static [&'static str] { &["zone.report", "zone.set"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let zone = p.get("zone").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let at = now_ms() / 1000;
            let write = |evs: Vec<Value>| { let hub = hub.clone(); async move { hub.commit_many(&evs).await.map_err(|e| format!("{e:#}")) } };
            if method == "zone.report" {
                if !valid(&zone) { return vec![err(id, "not a time zone name")] }
                if hub.setting("person.tz.device").await.unwrap_or_default() == zone { return vec![ok(id)] }
                return match write(vec![ev("person.tz.device", &zone, at)]).await { Ok(_) => vec![ok(id)], Err(e) => vec![err(id, &e)] };
            }
            // zone.set: "" or "auto" follows the phone; a zone is set once its rule is known (looked up first when it is not)
            if zone.is_empty() || zone == "auto" { return match write(vec![ev("person.tz", "", at)]).await { Ok(_) => vec![ok(id)], Err(e) => vec![err(id, &e)] } }
            if !valid(&zone) { return vec![err(id, "that is not a time zone name (like Europe/Helsinki)")] }
            let held = hub.setting(&format!("tz.rule.{zone}")).await.unwrap_or_default();
            if utc(&zone) || (plausible(&held) && held != "UTC0") { return match write(vec![ev("person.tz", &zone, at)]).await { Ok(_) => vec![ok(id)], Err(e) => vec![err(id, &e)] } }
            let z2 = zone.clone();
            let r = tokio::task::spawn_blocking(move || rule(&z2)).await.unwrap_or_default();
            if r.is_empty() { return vec![err(id, &format!("I don't know a time zone called {zone}"))] }
            let mut evs = vec![]; if r != held { evs.push(ev(&format!("tz.rule.{zone}"), &r, at)) }
            evs.push(ev("person.tz", &zone, at));
            match write(evs).await { Ok(_) => vec![json!({"t":"reply","id":id,"ok":true,"zone":zone})], Err(e) => vec![err(id, &e)] }
        })
    }
}

#[cfg(test)]
pub(crate) struct TestZoneinfo { _lock: std::sync::MutexGuard<'static, ()>, _dir: crate::plat::tmp::TempDir }
#[cfg(test)]
impl Drop for TestZoneinfo { fn drop(&mut self) { std::env::remove_var("BACKPLANE_ZONEINFO"); } }
#[cfg(test)]
pub(crate) fn test_zoneinfo() -> TestZoneinfo {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let d = crate::plat::tmp::dir("zi");
    std::fs::create_dir_all(d.join("Europe")).unwrap();
    std::fs::write(d.join("Europe/Helsinki"), b"TZif2\0\0binary\n\nEET-2EEST,M3.5.0/3,M10.5.0/4\n").unwrap();
    std::env::set_var("BACKPLANE_ZONEINFO", &*d);
    TestZoneinfo { _lock: lock, _dir: d }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hub::Cfg, presenter::Canned};
    #[test] fn a_system_without_zone_files_knows_the_zones_from_the_table() {
        assert_eq!(known("Pacific/Auckland"), Some("NZST-12NZDT,M9.5.0,M4.1.0/3"));
        assert_eq!(known("Europe/Helsinki"), Some("EET-2EEST,M3.5.0/3,M10.5.0/4"));
        assert_eq!(known("Nowhere/Atlantis"), None);
        assert_eq!(from_windows("Pacific Standard Time"), Some("America/Los_Angeles"));
        assert_eq!(from_windows("New Zealand Standard Time"), Some("Pacific/Auckland"));
        // sorted, as the binary search needs
        assert!(table::ZONES.windows(2).all(|w| w[0].0 < w[1].0) && table::WINDOWS.windows(2).all(|w| w[0].0 < w[1].0));
    }
    #[test] fn options_at_lists_all_iana_zones_sorted_by_offset_and_name() {
        const NOV5_2026: u64 = 1_793_880_000;
        let opts = options_at(NOV5_2026);
        assert_eq!(opts.len(), all().len());
        assert!(opts.len() > 400);
        assert!(opts.windows(2).all(|w| (w[0].offset_secs, w[0].name) <= (w[1].offset_secs, w[1].name)));
        let ny = opts.iter().find(|o| o.name == "America/New_York").unwrap();
        assert_eq!(ny.offset, "UTC-05:00");
        assert_eq!(ny.label, "America/New_York (UTC-05:00)");
        assert_eq!(ny.abbr, "EST EDT");
        let kolkata = opts.iter().find(|o| o.name == "Asia/Kolkata").unwrap();
        assert_eq!(kolkata.label, "Asia/Kolkata (UTC+05:30)");
        assert_eq!(option_label_at("Europe/Helsinki", NOV5_2026), "Europe/Helsinki (UTC+02:00)");
        assert_eq!(option_label_at("Unknown/Zone", NOV5_2026), "Unknown/Zone");
    }
    #[test] fn zone_names_are_checked_before_any_lookup() {
        for ok in ["Europe/Helsinki", "UTC", "America/Argentina/Buenos_Aires", "Etc/GMT+5", "a"] { assert!(valid(ok), "{ok}") }
        for bad in ["", "/etc/passwd", "../x", "a//b", "Europe/", "has space", "semi;colon", &"a".repeat(65)] { assert!(!valid(bad), "{bad}") }
        assert!(utc("Etc/UTC") && !utc("Europe/Helsinki"));
    }
    #[test] fn a_fixed_offset_is_a_posix_rule() { assert_eq!(fixed_rule("+0530"), "<+0530>-5:30"); assert_eq!(fixed_rule("-0300"), "<-0300>3"); assert_eq!(fixed_rule("+0000"), "<+0000>-0"); }
    #[test] fn the_rule_is_the_footer_of_the_tzif_file() {
        let d = crate::plat::tmp::dir("zi-rule"); std::fs::create_dir_all(d.join("Europe")).unwrap();
        std::fs::write(d.join("Europe/Helsinki"), b"TZif2\0\0binary\n\nEET-2EEST,M3.5.0/3,M10.5.0/4\n").unwrap();
        assert_eq!(rule_in(&d, "Europe/Helsinki"), "EET-2EEST,M3.5.0/3,M10.5.0/4"); assert_eq!(rule_in(&d, "Europe/Nowhere"), ""); assert_eq!(rule_in(&d, "../../etc/passwd"), "");
    }
    #[tokio::test(flavor = "multi_thread")] async fn report_and_set_write_the_settings_the_hub_writes() {
        let _zi = test_zoneinfo();
        let home = crate::plat::tmp::dir("zh");
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let call = |p: Value, m: &'static str| { let hub = hub.clone(); async move { ZoneRpc.call(&hub, &Caller { gen: "1".into(), client: 1 }, &json!(3), m, &p).await.remove(0) } };
        assert_eq!(call(json!({"zone":"not a zone"}), "zone.report").await["error"], "not a time zone name");
        assert_eq!(call(json!({"zone":"Europe/Helsinki"}), "zone.report").await["ok"], true); assert_eq!(hub.setting("person.tz.device").await.as_deref(), Some("Europe/Helsinki"));
        let n = hub.store.len(); call(json!({"zone":"Europe/Helsinki"}), "zone.report").await; assert_eq!(hub.store.len(), n, "the same zone reported again writes nothing");
        let r = call(json!({"zone":"Europe/Helsinki"}), "zone.set").await; assert_eq!((r["ok"].clone(), r["zone"].clone()), (json!(true), json!("Europe/Helsinki")));
        assert_eq!(hub.setting("person.tz").await.as_deref(), Some("Europe/Helsinki")); assert_eq!(hub.setting("tz.rule.Europe/Helsinki").await.as_deref(), Some("EET-2EEST,M3.5.0/3,M10.5.0/4"));
        assert_eq!(call(json!({"zone":"Mars/Olympus"}), "zone.set").await["error"], "I don't know a time zone called Mars/Olympus");
        assert_eq!(call(json!({"zone":"a b"}), "zone.set").await["error"], "that is not a time zone name (like Europe/Helsinki)");
        assert_eq!(call(json!({"zone":"auto"}), "zone.set").await["ok"], true); assert_eq!(hub.setting("person.tz").await, None, "follows the phone again");
        // Stale "UTC0" rule for a non-UTC zone is refreshed instead of accepted as plausible
        hub.commit(&ev("tz.rule.Europe/Helsinki", "UTC0", 1)).await.unwrap();
        assert_eq!(hub.setting("tz.rule.Europe/Helsinki").await.as_deref(), Some("UTC0"));
        let r = call(json!({"zone":"Europe/Helsinki"}), "zone.set").await;
        assert_eq!(r["ok"], true);
        assert_eq!(hub.setting("tz.rule.Europe/Helsinki").await.as_deref(), Some("EET-2EEST,M3.5.0/3,M10.5.0/4"));
    }

    #[cfg(unix)]
    #[test] fn nixos_symlink_zoneinfo_resolves_without_usr_share_zoneinfo() {
        use std::os::unix::fs::symlink;
        let root = crate::plat::tmp::dir("zi-nixos");
        let store_zi = root.join("nix/store/abc-tzdata/share/zoneinfo");
        std::fs::create_dir_all(store_zi.join("Europe")).unwrap();
        std::fs::create_dir_all(store_zi.join("Custom")).unwrap();
        std::fs::create_dir_all(store_zi.join("posix/Europe")).unwrap();
        std::fs::write(store_zi.join("Europe/Prague"), b"TZif2\0\0binary\n\nCET-1CEST,M3.5.0,M10.5.0/3\n").unwrap();
        std::fs::write(store_zi.join("posix/Europe/Prague"), b"TZif2\0\0binary\n\nCET-1CEST,M3.5.0,M10.5.0/3\n").unwrap();
        std::fs::write(store_zi.join("Custom/NixZone"), b"TZif2\0\0binary\n\nNIX-4NID,M3.5.0,M10.5.0/3\n").unwrap();

        let etc = root.join("etc");
        std::fs::create_dir_all(etc.join("static")).unwrap();
        let lt1 = etc.join("localtime");
        symlink(store_zi.join("Europe/Prague"), &lt1).unwrap();
        let missing_tz = etc.join("timezone");

        // 1-hop NixOS symlink with no /usr/share/zoneinfo in search dirs
        assert_eq!(
            machine_zone_unix(None, &missing_tz, &lt1, &[]),
            ("Europe/Prague".into(), "CET-1CEST,M3.5.0,M10.5.0/3".into()),
        );
        // zoneinfo_dirs_from discovers the Nix store zoneinfo root from localtime and resolves zones not in the built-in table
        let discovered = zoneinfo_dirs_from(None, None, &lt1);
        assert_eq!(discovered.first(), Some(&std::fs::canonicalize(&store_zi).unwrap()));
        assert_eq!(rule_from_dirs(&discovered, "Custom/NixZone"), "NIX-4NID,M3.5.0,M10.5.0/3");

        // 2-hop NixOS symlink (/etc/localtime -> /etc/static/localtime -> /nix/store/.../share/zoneinfo/Custom/NixZone)
        let static_lt = etc.join("static/localtime");
        symlink(store_zi.join("Custom/NixZone"), &static_lt).unwrap();
        let lt2 = etc.join("localtime2");
        symlink(&static_lt, &lt2).unwrap();
        assert_eq!(
            machine_zone_unix(None, &missing_tz, &lt2, &[]),
            ("Custom/NixZone".into(), "NIX-4NID,M3.5.0,M10.5.0/3".into()),
        );

        // posix/ subdir stripped cleanly
        let lt3 = etc.join("localtime3");
        symlink(store_zi.join("posix/Europe/Prague"), &lt3).unwrap();
        assert_eq!(
            machine_zone_unix(None, &missing_tz, &lt3, &[]),
            ("Europe/Prague".into(), "CET-1CEST,M3.5.0,M10.5.0/3".into()),
        );

        // Empty /etc/timezone falls through to /etc/localtime symlink
        std::fs::write(&missing_tz, "   \n").unwrap();
        assert_eq!(
            machine_zone_unix(None, &missing_tz, &lt1, &[]),
            ("Europe/Prague".into(), "CET-1CEST,M3.5.0,M10.5.0/3".into()),
        );

        // Mismatched /etc/timezone does not borrow /etc/localtime's rule
        std::fs::write(&missing_tz, "America/New_York\n").unwrap();
        assert_eq!(
            machine_zone_unix(None, &missing_tz, &lt1, &[]),
            ("America/New_York".into(), "EST5EDT,M3.2.0,M11.1.0".into()),
        );

        // Relative symlink through a symlinked parent directory resolves against the real parent
        let real_dir = root.join("nix/store/def-etc");
        let rel_zi = root.join("nix/store/zoneinfo");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::create_dir_all(rel_zi.join("Custom")).unwrap();
        std::fs::write(rel_zi.join("Custom/RelZone"), b"TZif2\0\0binary\n\nREL-6\n").unwrap();
        symlink("../zoneinfo/Custom/RelZone", real_dir.join("localtime")).unwrap();
        let etc_link = etc.join("rel-static");
        symlink(&real_dir, &etc_link).unwrap();
        let lt_rel = etc.join("localtime-rel");
        symlink(etc_link.join("localtime"), &lt_rel).unwrap();
        let rel_dirs = zoneinfo_dirs_from(None, None, &lt_rel);
        assert_eq!(rel_dirs.first(), Some(&std::fs::canonicalize(&rel_zi).unwrap()));
        assert_eq!(
            machine_zone_unix(None, &etc.join("no-tz"), &lt_rel, &[]),
            ("Custom/RelZone".into(), "REL-6".into()),
        );

        // Parent-dir symlink without "zoneinfo" in the immediate link name falls back to canonicalize
        let alias_root = root.join("run-tz");
        symlink(&store_zi, &alias_root).unwrap();
        let lt_alias = etc.join("localtime-alias");
        symlink(alias_root.join("Custom/NixZone"), &lt_alias).unwrap();
        assert_eq!(
            machine_zone_unix(None, &etc.join("no-tz"), &lt_alias, &[]),
            ("Custom/NixZone".into(), "NIX-4NID,M3.5.0,M10.5.0/3".into()),
        );

        // Absolute TZ path into zoneinfo and TZ=:/etc/localtime
        let abs_tz = store_zi.join("Custom/NixZone").to_string_lossy().into_owned();
        assert_eq!(
            machine_zone_unix(Some(&abs_tz), &etc.join("no-tz"), &etc.join("no-lt"), &[]),
            ("Custom/NixZone".into(), "NIX-4NID,M3.5.0,M10.5.0/3".into()),
        );
        let colon_lt = format!(":{}", lt1.display());
        assert_eq!(
            machine_zone_unix(Some(&colon_lt), &etc.join("no-tz"), &etc.join("no-lt"), &[]),
            ("Europe/Prague".into(), "CET-1CEST,M3.5.0,M10.5.0/3".into()),
        );
    }

    #[test] fn tzdir_direct_localtime_and_table_fallback_work_without_usr_share_zoneinfo() {
        let root = crate::plat::tmp::dir("zi-fallback");
        let tzdir = root.join("custom-zoneinfo");
        std::fs::create_dir_all(tzdir.join("Custom")).unwrap();
        std::fs::write(tzdir.join("Custom/TzDirZone"), b"TZif2\0\0binary\n\nTZD-3\n").unwrap();

        let missing_lt = root.join("no-localtime");
        let missing_tz = root.join("no-timezone");

        // TZDIR takes priority when BACKPLANE_ZONEINFO is unset
        let dirs = zoneinfo_dirs_from(None, Some(tzdir.clone()), &missing_lt);
        assert_eq!(dirs.first(), Some(&tzdir));
        assert_eq!(rule_from_dirs(&dirs, "Custom/TzDirZone"), "TZD-3");
        assert_eq!(
            machine_zone_unix(Some("Custom/TzDirZone"), &missing_tz, &missing_lt, &[tzdir.clone()]),
            ("Custom/TzDirZone".into(), "TZD-3".into()),
        );

        // Regular (copied, non-symlink) /etc/localtime TZif file is read directly when no zoneinfo dir has it
        let copied_lt = root.join("localtime-copied");
        let etc_tz = root.join("timezone");
        std::fs::write(&copied_lt, b"TZif2\0\0binary\n\nCPY-5:30\n").unwrap();
        std::fs::write(&etc_tz, "Custom/CopiedZone\n").unwrap();
        assert_eq!(
            machine_zone_unix(None, &etc_tz, &copied_lt, &[root.join("missing-zi")]),
            ("Custom/CopiedZone".into(), "CPY-5:30".into()),
        );

        // Missing zoneinfo dir and missing /etc/localtime fall back to the built-in IANA table, not UTC0
        std::fs::write(&etc_tz, "Europe/Prague\n").unwrap();
        assert_eq!(
            machine_zone_unix(None, &etc_tz, &missing_lt, &[root.join("missing-zi")]),
            ("Europe/Prague".into(), "CET-1CEST,M3.5.0,M10.5.0/3".into()),
        );
        // POSIX filespec colon prefix and raw POSIX rule in TZ
        assert_eq!(
            machine_zone_unix(Some(":Europe/Prague"), &missing_tz, &missing_lt, &[root.join("missing-zi")]),
            ("Europe/Prague".into(), "CET-1CEST,M3.5.0,M10.5.0/3".into()),
        );
        assert_eq!(
            machine_zone_unix(Some("CET-1CEST,M3.5.0,M10.5.0/3"), &missing_tz, &missing_lt, &[]),
            ("CET-1CEST,M3.5.0,M10.5.0/3".into(), "CET-1CEST,M3.5.0,M10.5.0/3".into()),
        );
        // Explicit UTC zone stays UTC0
        assert_eq!(
            machine_zone_unix(Some("Etc/UTC"), &missing_tz, &missing_lt, &[root.join("missing-zi")]),
            ("Etc/UTC".into(), "UTC0".into()),
        );
        // tzif_footer rejects files without TZif magic or with unparseable footers
        assert_eq!(tzif_footer(b"not a tzif\nCET-1\n"), None);
        assert_eq!(tzif_footer(b"TZif2\0\0\nnot a valid posix rule 123\n"), None);
        // A zone file with an unusable footer falls back to the built-in table consistently with machine_zone
        let bad_zi = root.join("bad-zi");
        std::fs::create_dir_all(bad_zi.join("Europe")).unwrap();
        std::fs::write(bad_zi.join("Europe/Prague"), b"corrupt-not-tzif").unwrap();
        assert_eq!(rule_from_dirs(&[bad_zi], "Europe/Prague"), "CET-1CEST,M3.5.0,M10.5.0/3");
    }
}
