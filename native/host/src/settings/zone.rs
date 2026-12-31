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

#[cfg(not(windows))]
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
/// The built-in rule of an IANA zone (scripts/gen-zones.py, from tzdata).
pub fn known(name: &str) -> Option<&'static str> { table::ZONES.binary_search_by(|(k, _)| k.cmp(&name)).ok().map(|i| table::ZONES[i].1) }
/// The IANA zone of a Windows time zone key name ("Pacific Standard Time"), from CLDR's windowsZones.
#[cfg(any(windows, test))]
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

#[cfg(not(windows))]
pub(crate) use crate::plat::time::local_tm;

/// Windows only knows the machine clock in local_tm. Apply the same
/// named zone as Settings before breaking the wall time into UTC fields.
#[cfg(windows)]
pub(crate) fn local_tm(zone: &str, at: u64) -> crate::plat::time::Tm {
    if !zone.is_empty() {
        let zones = parsed_zones();
        if let Ok(i) = zones.binary_search_by_key(&zone, |z| z.name) {
            return crate::plat::time::local_tm("", zones[i].rule.wall(at))
        }
    }
    crate::plat::time::local_tm(zone, at)
}

struct ParsedZone {
    name: &'static str,
    rule: crate::present::tz::Rule,
    abbr: String,
}

fn parsed_zones() -> &'static [ParsedZone] {
    static PARSED: std::sync::OnceLock<Vec<ParsedZone>> = std::sync::OnceLock::new();
    PARSED.get_or_init(|| {
        table::ZONES.iter().map(|&(name, posix)| ParsedZone {
            name,
            rule: crate::present::tz::Rule::parse(posix).unwrap_or_else(crate::present::tz::Rule::utc),
            abbr: crate::present::tz::rule_abbrs(posix),
        }).collect()
    })
}

struct ZoneOptionsCache {
    lo: u64,
    hi: u64,
    options: Arc<Vec<ZoneOption>>,
    json: Arc<Value>,
}

static ZONE_OPTIONS_CACHE: std::sync::Mutex<Option<ZoneOptionsCache>> = std::sync::Mutex::new(None);

fn cached_options_entry(now_secs: u64) -> (Arc<Vec<ZoneOption>>, Arc<Value>) {
    if let Ok(guard) = ZONE_OPTIONS_CACHE.lock() {
        if let Some(c) = guard.as_ref() {
            if now_secs >= c.lo && now_secs < c.hi {
                return (Arc::clone(&c.options), Arc::clone(&c.json));
            }
        }
    }
    let zones = parsed_zones();
    let mut lo = 0u64;
    let mut hi = u64::MAX;
    let mut out: Vec<ZoneOption> = Vec::with_capacity(zones.len());
    for z in zones {
        let (offset_secs, zlo, zhi) = z.rule.offset_window(now_secs);
        lo = lo.max(zlo);
        hi = hi.min(zhi);
        let offset = crate::present::tz::format_utc_offset(offset_secs);
        let label = format!("{} ({offset})", z.name);
        out.push(ZoneOption {
            name: z.name,
            offset_secs,
            offset,
            label,
            abbr: z.abbr.clone(),
        });
    }
    out.sort_by(|a, b| a.offset_secs.cmp(&b.offset_secs).then_with(|| a.name.cmp(b.name)));
    let json_arr = Value::Array(
        out.iter()
            .map(|o| json!({"value": o.name, "label": o.label, "offset": o.offset, "abbr": o.abbr}))
            .collect(),
    );
    let options = Arc::new(out);
    let json = Arc::new(json_arr);
    if lo <= now_secs && now_secs < hi {
        if let Ok(mut guard) = ZONE_OPTIONS_CACHE.lock() {
            *guard = Some(ZoneOptionsCache {
                lo,
                hi,
                options: Arc::clone(&options),
                json: Arc::clone(&json),
            });
        }
    }
    (options, json)
}

/// All built-in IANA zones with their UTC offset at `now_secs`, sorted by `(offset_secs, name)`.
#[allow(dead_code)]
pub fn options_at(now_secs: u64) -> Vec<ZoneOption> {
    cached_options_entry(now_secs).0.as_ref().clone()
}

/// Pre-built JSON array of Settings time-zone dropdown options at `now_secs`, cached across the exact DST validity window.
pub fn options_json_at(now_secs: u64) -> Arc<Value> {
    cached_options_entry(now_secs).1
}

/// Display label for `name` at `now_secs`, e.g. `America/New_York (UTC-05:00)`, or `name` alone if unknown.
pub fn option_label_at(name: &str, now_secs: u64) -> String {
    let zones = parsed_zones();
    let Ok(idx) = zones.binary_search_by(|z| z.name.cmp(name)) else { return name.to_string() };
    let offset = crate::present::tz::format_utc_offset(zones[idx].rule.offset_secs(now_secs));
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

/// What choosing `zone` writes ("" or "auto" follows the phone): a zone is set once its rule is known (looked up first when it is not), so a name
/// that is not a zone is refused and nothing is written.
pub async fn set_events(hub: &Arc<Hub>, zone: &str, at: u64) -> Result<Vec<Value>, String> {
    let zone = zone.trim();
    if zone.is_empty() || zone == "auto" { return Ok(vec![ev("person.tz", "", at)]) }
    if !valid(zone) { return Err("that is not a time zone name (like Europe/Helsinki)".into()) }
    let held = hub.setting(&format!("tz.rule.{zone}")).await.unwrap_or_default();
    if utc(zone) || (plausible(&held) && held != "UTC0") { return Ok(vec![ev("person.tz", zone, at)]) }
    let z = zone.to_string();
    let r = tokio::task::spawn_blocking(move || rule(&z)).await.unwrap_or_default();
    if r.is_empty() { return Err(format!("I don't know a time zone called {zone}")) }
    let mut evs = vec![]; if r != held { evs.push(ev(&format!("tz.rule.{zone}"), &r, at)) }
    evs.push(ev("person.tz", zone, at));
    Ok(evs)
}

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
            // zone.set
            let evs = match set_events(hub, &zone, at).await { Ok(e) => e, Err(e) => return vec![err(id, &e)] };
            match write(evs).await { Ok(_) if zone.is_empty() || zone == "auto" => vec![ok(id)], Ok(_) => vec![json!({"t":"reply","id":id,"ok":true,"zone":zone})], Err(e) => vec![err(id, &e)] }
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

    fn options_at_uncached(now_secs: u64) -> Vec<ZoneOption> {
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

    #[test]
    fn options_at_and_json_match_uncached_across_dst_transitions() {
        // Test winter, summer, US spring-forward/fall-back, EU spring-forward/fall-back,
        // Auckland southern-hemisphere DST, year boundary, and near-epoch timestamps.
        let timestamps: &[u64] = &[
            100,
            1_767_225_599, // 2025-12-31 23:59:59 UTC
            1_767_225_600, // 2026-01-01 00:00:00 UTC
            1_772_953_199, // 2026-03-08 06:59:59 UTC (1s before US Eastern spring forward)
            1_772_953_200, // 2026-03-08 07:00:00 UTC (exact US Eastern spring forward)
            1_772_953_201, // 1s after
            1_774_745_999, // 2026-03-29 00:59:59 UTC (1s before EU spring forward)
            1_774_746_000, // 2026-03-29 01:00:00 UTC (exact EU spring forward)
            1_775_397_599, // 2026-04-05 13:59:59 UTC (Auckland fall back window)
            1_775_397_600,
            1_782_907_200, // 2026-07-01 12:00:00 UTC
            1_790_431_199, // 2026-09-26 13:59:59 UTC (Auckland spring forward window)
            1_790_431_200,
            1_792_889_999, // 2026-10-25 00:59:59 UTC (1s before EU fall back)
            1_792_890_000, // 2026-10-25 01:00:00 UTC (exact EU fall back)
            1_793_512_799, // 2026-11-01 05:59:59 UTC (1s before US Eastern fall back)
            1_793_512_800, // 2026-11-01 06:00:00 UTC (exact US Eastern fall back)
            1_793_512_801,
        ];
        for &ts in timestamps {
            let expected = options_at_uncached(ts);
            let actual = options_at(ts);
            assert_eq!(actual, expected, "options_at mismatch at ts={ts}");
            let expected_json = Value::Array(
                expected.iter()
                    .map(|o| json!({"value": o.name, "label": o.label, "offset": o.offset, "abbr": o.abbr}))
                    .collect(),
            );
            let actual_json = options_json_at(ts);
            assert_eq!(*actual_json, expected_json, "options_json_at mismatch at ts={ts}");
            for name in ["America/New_York", "Europe/Helsinki", "Pacific/Auckland", "UTC", "Asia/Kolkata", "No/SuchZone"] {
                let exp_lbl = known(name).map_or_else(
                    || name.to_string(),
                    |p| {
                        let r = crate::present::tz::Rule::parse(p).unwrap_or_else(crate::present::tz::Rule::utc);
                        format!("{name} ({})", crate::present::tz::format_utc_offset(r.offset_secs(ts)))
                    },
                );
                assert_eq!(option_label_at(name, ts), exp_lbl, "option_label_at({name}, {ts})");
            }
        }
    }

    #[test]
    fn bench_zone_options_json_at() {
        let now = 1_782_907_200u64;
        // Warm cache
        let _ = options_json_at(now);
        let iters = 50;
        let t0 = std::time::Instant::now();
        let mut ref_len = 0usize;
        for _ in 0..iters {
            let opts: Vec<Value> = options_at_uncached(now).into_iter().map(|o| {
                json!({"value": o.name, "label": o.label, "offset": o.offset, "abbr": o.abbr})
            }).collect();
            ref_len += opts.len();
        }
        let before_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = std::time::Instant::now();
        let mut opt_len = 0usize;
        for _ in 0..iters {
            let opts = options_json_at(now);
            opt_len += opts.as_array().map_or(0, Vec::len);
        }
        let after_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        assert_eq!(ref_len, opt_len);
        eprintln!(
            "BENCH zone::options_json_at ({} zones): before={before_ms:.3} ms, after={after_ms:.4} ms ({:.1}x faster)",
            table::ZONES.len(),
            before_ms / after_ms.max(0.0001)
        );
    }

}
