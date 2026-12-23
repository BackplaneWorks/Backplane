//! core/tailnet and server's `Machines.*`: the owner's machines on the tailnet (`tailscale status --json`),
//! hubs named in BACKPLANE_PEERS, which of them run Backplane (GET /hello), and who owns a node
//! (`tailscale whois --json`). Parsing is pure; the probes and the finder loop are the only IO. Laws `tailnet_*`.
use serde_json::{json, Value};

/// A machine a client can switch to.
#[derive(Debug, PartialEq, Clone)]
pub struct Machine { pub name: String, pub ip: String, pub online: bool, pub same_user: bool }

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
/// The login that owns a node, from `tailscale whois --json <ip>`.
pub fn login(whois: &str) -> String {
    serde_json::from_str::<Value>(whois).ok().map(|j| s(&j["UserProfile"], "LoginName").to_string()).unwrap_or_default()
}
/// A peer is let in when it has an owner and that owner is ours (tagged devices have no person behind them).
pub fn trusts(owner: &str, login: &str) -> bool { !owner.is_empty() && owner == login && login != "tagged-devices" }

fn host(p: &Value) -> String {
    let h = s(p, "HostName");
    if !h.is_empty() { h.to_string() } else { s(p, "DNSName").split('.').next().unwrap_or("").to_string() }
}
fn machine(p: &Value, same_user: bool) -> Machine {
    Machine { name: host(p), ip: p["TailscaleIPs"].as_array().and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("").to_string(), online: p["Online"].as_bool().unwrap_or(false), same_user }
}
fn raw(v: &Value) -> String { match v { Value::Null => String::new(), Value::String(x) => x.clone(), o => o.to_string() } }
/// The machines this node can reach on its tailnet, from `tailscale status --json`: every peer, whoever owns it (`same_user`
/// says whether it is this node's account). Sharing an account is not trust: this only lists where a hub may be, to suggest
/// pairing (with a code, approved on the other machine).
pub fn peers(status: &str) -> Vec<Machine> {
    let Ok(j) = serde_json::from_str::<Value>(status) else { return vec![] };
    let uid = raw(&j["Self"]["UserID"]);
    j["Peer"].as_object().into_iter().flatten().map(|(_, p)| machine(p, !uid.is_empty() && raw(&p["UserID"]) == uid)).collect()
}
/// Only machines that are up (and have an address) are worth asking.
pub fn online(ms: Vec<Machine>) -> Vec<Machine> { ms.into_iter().filter(|m| m.online && !m.ip.is_empty()).collect() }
/// This node itself (its name and first address).
pub fn this(status: &str) -> Machine {
    let j: Value = serde_json::from_str(status).unwrap_or(Value::Null);
    let mut m = machine(&j["Self"], true); m.online = true; m
}
/// The tailnet's MagicDNS domain ("box.tail1.ts.net." → "tail1.ts.net").
pub fn domain(status: &str) -> String {
    let j: Value = serde_json::from_str(status).unwrap_or(Value::Null);
    let dns = s(&j["Self"], "DNSName"); let dns = dns.strip_suffix('.').unwrap_or(dns);
    dns.split('.').skip(1).collect::<Vec<_>>().join(".")
}
/// Self.DNSName without the trailing dot.
pub fn dns_name(status: &str) -> String {
    let j: Value = serde_json::from_str(status).unwrap_or(Value::Null);
    s(&j["Self"], "DNSName").trim_end_matches('.').to_string()
}
/// The address a hub names itself by when it asks another of the owner's machines to pair: the one its machines
/// list found only while it is on the tailnet (a --no-tailscale hub uses its listen address).
pub fn announce(on: bool, url: &str) -> String { if on { url.to_string() } else { String::new() } }
/// The pairing link a phone or browser pastes: the hub's address with the token after "#", so it never reaches
/// a server's logs.
pub fn link(base: &str, token: &str) -> String { format!("{base}/#token={token}") }
/// What the hub knows of its tailnet side: the state ("" not yet known, "unavailable", "reachable"), a newline, then
/// the pairing link ("" while there is none). A hub started with --host 0.0.0.0 is reachable and has no pairing link.
pub fn report(state: &str, link: &str) -> String { format!("{state}\n{link}") }
/// The main listener already covers the tailnet address (--host 0.0.0.0, or the address itself).
pub fn covered(host: &str, ip: &str) -> bool { host == "0.0.0.0" || host == ip }

/// The hub's HTTPS address from `tailscale serve status --json`: the "Web" entry whose "/" handler proxies to
/// this port ("https://host", with ":port" unless it is 443); "" when no entry does.
pub fn serve(status: &str, port: &str) -> String {
    let j: Value = serde_json::from_str(status).unwrap_or(Value::Null);
    for (hp, w) in j["Web"].as_object().into_iter().flatten() {
        let proxy = s(&w["Handlers"]["/"], "Proxy");
        if proxy.ends_with(&format!(":{port}")) || proxy.ends_with(&format!(":{port}/")) {
            return match hp.strip_suffix(":443") { Some(h) => format!("https://{h}"), None => format!("https://{hp}") };
        }
    }
    String::new()
}

/// A filesystem path or `unix:` socket handler found in `tailscale serve status --json`.
/// Starting in Tailscale 1.106+, the presence of any such handler causes `tailscaled` to reject
/// every non-root `tailscale serve` modification (even when `OperatorUser` is set) with
/// `401 Unauthorized: must be root to serve a path or Unix socket`.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub struct ServeRestrictedHandler {
    pub service: Option<String>,
    pub port: u16,
    pub target: String,
}

impl ServeRestrictedHandler {
    /// Whether this handler is a `unix:` socket proxy.
    pub fn is_unix(&self) -> bool {
        self.target.len() >= 5 && self.target[..5].eq_ignore_ascii_case("unix:")
    }

    /// Whether this handler is Backplane's own legacy `unix:.../browser.sock` proxy.
    /// Safe to clear automatically on user consent without touching third-party path/unix handlers.
    pub fn is_backplane_legacy(&self) -> bool {
        self.is_unix() && (self.target.ends_with("/browser.sock") || self.target.ends_with("\\browser.sock"))
    }

    /// Validated `tailscale` arguments to clear this single handler (`serve [--service=...] --https=<port> off`).
    /// Returns `None` if the service name contains unexpected characters or port is 0.
    pub fn off_args(&self) -> Option<Vec<String>> {
        if self.port == 0 {
            return None;
        }
        let mut args = vec!["serve".to_string()];
        if let Some(svc) = &self.service {
            if svc.is_empty()
                || svc.len() > 80
                || !svc
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b':'))
            {
                return None;
            }
            args.push(format!("--service={svc}"));
        }
        args.push(format!("--https={}", self.port));
        args.push("off".to_string());
        Some(args)
    }

    /// Human-readable `sudo tailscale serve ... off` command for this handler.
    pub fn sudo_off_cmd(&self) -> Option<String> {
        Some(format!("sudo tailscale {}", self.off_args()?.join(" ")))
    }

    pub fn label(&self) -> String {
        match &self.service {
            Some(svc) => format!("{svc}:{} -> {}", self.port, self.target),
            None => format!(":{} -> {}", self.port, self.target),
        }
    }
}

fn quote_posix_single(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Build an OS-elevated command (`pkexec` on Linux, `osascript ... with administrator privileges` on macOS)
/// to clear the selected path/unix `tailscale serve` handlers. Pure function so it can be unit-tested
/// without ever running `pkexec` or `osascript`.
pub fn elevated_serve_off_command(
    os: &str,
    cli: &str,
    handlers: &[ServeRestrictedHandler],
    has_pkexec: bool,
    has_display: bool,
) -> Result<(String, Vec<String>), String> {
    if cli.is_empty() || cli.chars().any(char::is_control) {
        return Err("Tailscale CLI path is unavailable.".into());
    }
    let mut arg_sets: Vec<Vec<String>> = Vec::new();
    let mut sudo_cmds: Vec<String> = Vec::new();
    for h in handlers {
        if let Some(args) = h.off_args() {
            if !arg_sets.contains(&args) {
                if let Some(cmd) = h.sudo_off_cmd() {
                    sudo_cmds.push(cmd);
                }
                arg_sets.push(args);
            }
        }
    }
    if arg_sets.is_empty() {
        return Err("No offending path or Unix socket handlers found in tailscale serve status.".into());
    }
    let fallback = sudo_cmds.join(" && ");
    match os {
        "linux" => {
            if !has_pkexec || !has_display {
                return Err(format!(
                    "No desktop elevation prompt available (pkexec/DISPLAY). Run in a terminal: {fallback}"
                ));
            }
            if arg_sets.len() == 1 {
                let mut argv = Vec::with_capacity(1 + arg_sets[0].len());
                argv.push(cli.to_string());
                argv.extend(arg_sets.into_iter().next().unwrap());
                Ok(("pkexec".into(), argv))
            } else {
                let qcli = quote_posix_single(cli);
                let script = arg_sets
                    .iter()
                    .map(|a| format!("{qcli} {}", a.join(" ")))
                    .collect::<Vec<_>>()
                    .join(" && ");
                Ok(("pkexec".into(), vec!["/bin/sh".into(), "-c".into(), script]))
            }
        }
        "macos" => {
            let qcli = quote_posix_single(cli);
            let script = arg_sets
                .iter()
                .map(|a| format!("{qcli} {}", a.join(" ")))
                .collect::<Vec<_>>()
                .join(" && ");
            let escaped = script.replace('\\', "\\\\").replace('"', "\\\"");
            Ok((
                "osascript".into(),
                vec![
                    "-e".into(),
                    format!("do shell script \"{escaped}\" with administrator privileges"),
                ],
            ))
        }
        "windows" => Err(format!(
            "Run in an Administrator terminal: {}",
            arg_sets
                .iter()
                .map(|a| format!("\"{cli}\" {}", a.join(" ")))
                .collect::<Vec<_>>()
                .join(" && ")
        )),
        _ => Err(format!("Run with administrator privileges: {fallback}")),
    }
}

/// Structured JSON payload for `hub.set_info("tailscale.serve401", ...)`, distinguishing
/// Backplane's own legacy `unix:.../browser.sock` handlers from third-party path/unix handlers.
pub fn serve_root_required_payload(
    status_json: &str,
    blocked_https_port: Option<u16>,
    last_error: Option<&str>,
) -> Value {
    let handlers = serve_path_or_unix_handlers(status_json);
    let mut legacy = Vec::new();
    let mut third_party = Vec::new();
    let mut legacy_cmds = Vec::new();
    let mut all_cmds = Vec::new();
    for h in &handlers {
        let item = json!({
            "service": h.service,
            "port": h.port,
            "target": h.target,
            "label": h.label(),
        });
        if let Some(cmd) = h.sudo_off_cmd() {
            if !all_cmds.contains(&cmd) {
                all_cmds.push(cmd.clone());
            }
            if h.is_backplane_legacy() && !legacy_cmds.contains(&cmd) {
                legacy_cmds.push(cmd);
            }
        }
        if h.is_backplane_legacy() {
            legacy.push(item);
        } else {
            third_party.push(item);
        }
    }
    let cleanup = if !all_cmds.is_empty() {
        all_cmds.join(" && ")
    } else {
        "sudo tailscale serve --https=<port> off".to_string()
    };
    let legacy_cleanup = legacy_cmds.join(" && ");
    let mut obj = json!({
        "blocked": true,
        "backplaneLegacy": legacy,
        "thirdParty": third_party,
        "cleanupCommand": cleanup,
        "legacyCleanupCommand": legacy_cleanup,
        "summary": format_serve_root_required_diagnostic(status_json),
    });
    if let Some(p) = blocked_https_port {
        obj["httpsPort"] = json!(p);
    }
    if let Some(err) = last_error.filter(|e| !e.trim().is_empty()) {
        obj["lastError"] = json!(err.trim());
    }
    obj
}

/// Whether `tailscale serve` failed because Tailscale 1.106+ requires root while any filesystem
/// path or `unix:` socket handler is present in the node's serve config.
pub fn is_serve_root_required_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("must be root to serve a path or unix socket")
        || ((lower.contains("401") || lower.contains("must be root"))
            && lower.contains("path or unix socket"))
}

/// All filesystem path or `unix:` socket handlers in `tailscale serve status --json`
/// across top-level `Web`, `Services`, and `Foreground` scopes.
pub fn serve_path_or_unix_handlers(status_json: &str) -> Vec<ServeRestrictedHandler> {
    fn scan(scope: &Value, service: Option<&str>, out: &mut Vec<ServeRestrictedHandler>) {
        let Some(obj) = scope.as_object() else { return };
        if let Some(web) = obj.get("Web").and_then(Value::as_object) {
            for (hp, entry) in web {
                let Some(port) = hp.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) else { continue };
                let Some(handlers) = entry.get("Handlers").and_then(Value::as_object) else { continue };
                for h in handlers.values() {
                    if let Some(path) = h.get("Path").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                        out.push(ServeRestrictedHandler { service: service.map(str::to_owned), port, target: path.to_owned() });
                    }
                    if let Some(proxy) = h.get("Proxy").and_then(Value::as_str) {
                        if proxy.len() >= 5 && proxy[..5].eq_ignore_ascii_case("unix:") {
                            out.push(ServeRestrictedHandler { service: service.map(str::to_owned), port, target: proxy.to_owned() });
                        }
                    }
                }
            }
        }
        if let Some(services) = obj.get("Services").and_then(Value::as_object) {
            for (name, child) in services {
                scan(child, Some(name.as_str()), out);
            }
        }
        if let Some(fg) = obj.get("Foreground").and_then(Value::as_object) {
            for child in fg.values() {
                scan(child, service, out);
            }
        }
    }
    let Ok(j) = serde_json::from_str::<Value>(status_json) else { return vec![] };
    let mut found = vec![];
    scan(&j, None, &mut found);
    found.sort();
    found.dedup();
    found
}

/// Actionable diagnostic when Tailscale 1.106+ returns `401 Unauthorized: must be root to serve a path or Unix socket`.
pub fn format_serve_root_required_diagnostic(status_json: &str) -> String {
    let handlers = serve_path_or_unix_handlers(status_json);
    if handlers.is_empty() {
        return "tailscale serve rejected non-root update (401 Unauthorized: must be root to serve a path or Unix socket): Tailscale 1.106+ blocks all non-root serve edits while any filesystem path or unix: handler exists. Check `tailscale serve status` and remove offending entries with `sudo tailscale serve --https=<port> off`.".into();
    }
    let items: Vec<String> = handlers
        .iter()
        .map(|h| match &h.service {
            Some(svc) => format!("{svc}:{} -> {}", h.port, h.target),
            None => format!(":{} -> {}", h.port, h.target),
        })
        .collect();
    let mut cmds: Vec<String> = Vec::new();
    for h in &handlers {
        let cmd = match &h.service {
            Some(svc) => format!("sudo tailscale serve --service={svc} --https={} off", h.port),
            None => format!("sudo tailscale serve --https={} off", h.port),
        };
        if !cmds.contains(&cmd) {
            cmds.push(cmd);
        }
    }
    format!(
        "tailscale serve rejected non-root update (401 Unauthorized: must be root to serve a path or Unix socket): offending path/unix handler(s) in tailscale serve config: {}. Remove them with: {}",
        items.join(", "),
        cmds.join(" && ")
    )
}

/// A hub that may be there: a name and its base URL.
#[derive(Debug, PartialEq, Clone)]
pub struct Cand { pub name: String, pub url: String, pub named: bool, pub same_user: bool }
pub fn cands(ms: &[Machine], port: u16) -> Vec<Cand> { ms.iter().map(|m| Cand { name: m.name.clone(), url: format!("http://{}:{port}", m.ip), named: false, same_user: m.same_user }).collect() }
/// Hubs named in BACKPLANE_PEERS ("http://host:port,..."), for machines that are not on the tailnet.
pub fn named(extra: &str) -> Vec<Cand> {
    extra.split(',').map(str::trim).filter(|u| !u.is_empty()).map(|u| Cand {
        name: u.strip_prefix("http://").unwrap_or(u).split(':').next().unwrap_or(u).to_string(), url: u.to_string(), named: true, same_user: true }).collect()
}
/// `{"self": {name, url, domain}, "peers": [{name, url, version, named}]}` (self's url is its loopback address
/// when it has no tailnet one, so two hubs named in each other's BACKPLANE_PEERS still agree which asks to pair).
pub fn machines_json(status: &str, port: u16, found: &[(Cand, String)]) -> Value {
    let me = this(status);
    json!({"self": {"name": me.name, "url": format!("http://{}:{port}", if me.ip.is_empty() { "127.0.0.1" } else { &me.ip }), "domain": domain(status)},
        "peers": found.iter().filter(|(_, v)| !v.is_empty()).map(|(c, v)| json!({"name": c.name, "url": c.url, "version": v, "named": c.named, "same_user": c.same_user})).collect::<Vec<_>>()})
}

/// GET /hello on a hub: the version it names (CBOR; JSON from a hub not updated yet); "" for no answer. http only.
pub async fn hello(url: &str) -> String { hello_with(crate::copy::on(), url).await }
///
pub async fn hello_with(copy: bool, url: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    if copy { return String::new() }
    let Some(rest) = url.strip_prefix("http://") else { return String::new() };
    let hp = rest.split('/').next().unwrap_or("");
    let go = async {
        let mut st = tokio::net::TcpStream::connect(hp).await.ok()?;
        st.write_all(format!("GET /hello HTTP/1.1\r\nHost: {hp}\r\nConnection: close\r\n\r\n").as_bytes()).await.ok()?;
        let mut buf = vec![]; st.take(65536).read_to_end(&mut buf).await.ok()?;
        let at = buf.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
        let body = &buf[at..];
        let j = crate::cbor::decode(body).ok().or_else(|| serde_json::from_slice(body).ok())?;
        Some(j["backplane"].as_str().unwrap_or("").to_string())
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), go).await.ok().flatten().unwrap_or_default()
}
/// Every Machines.every(): the owner's online tailnet peers and BACKPLANE_PEERS, each asked GET /hello at once.
pub async fn find(status: &str, port: u16, extra: &str) -> Value {
    find_cached(status,port,extra,&Default::default()).await
}
pub(super) async fn find_cached(status:&str,port:u16,extra:&str,cache:&std::collections::HashMap<String,String>)->Value{
    let mut all = cands(&online(peers(status)), port); all.extend(named(extra));
    let probes = all.iter().map(|c| async move {match cache.get(c.url.trim_end_matches('/')){ Some(v)=>v.clone(),None=>hello(&c.url).await }});
    let versions = futures_util::future::join_all(probes).await;
    let found: Vec<(Cand, String)> = all.into_iter().zip(versions).collect();
    machines_json(status, port, &found)
}
pub async fn status_json() -> String {
    if crate::copy::on() { return String::new() }
    match tokio::time::timeout(std::time::Duration::from_secs(10), crate::proc::tokio_cmd(crate::proc::Kind::Net, tailscale_program()).args(["status", "--json"]).stderr(std::process::Stdio::null()).kill_on_drop(true).output()).await {
        Ok(Ok(o)) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(), _ => String::new() }
}

fn join_windows_path(dir: &str, suffix: &str) -> std::path::PathBuf {
    let trimmed = dir.trim_end_matches(['\\', '/']);
    std::path::PathBuf::from(format!(r"{trimmed}\{suffix}"))
}

/// Locate the Tailscale CLI on Linux, macOS (App Store / standalone app and Homebrew/CLI), or Windows.
pub fn resolve_tailscale_in(
    os: &str,
    path_env: Option<&str>,
    program_files: Option<&str>,
    program_files_x86: Option<&str>,
    home_dir: Option<&str>,
    has_macos_brew_socket: bool,
    is_executable: impl Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    match os {
        "linux" => {
            candidates.push("/usr/bin/tailscale".into());
            candidates.push("/usr/local/bin/tailscale".into());
            if let Some(path) = path_env {
                for dir in path.split(':').filter(|d| !d.is_empty()) {
                    candidates.push(std::path::Path::new(dir).join("tailscale"));
                }
            }
        }
        "macos" => {
            let mut app_candidates = vec![std::path::PathBuf::from(
                "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
            )];
            if let Some(home) = home_dir.map(str::trim).filter(|h| !h.is_empty()) {
                app_candidates.push(
                    std::path::Path::new(home.trim_end_matches('/'))
                        .join("Applications/Tailscale.app/Contents/MacOS/Tailscale"),
                );
            }
            let mut cli_candidates = Vec::new();
            if let Some(path) = path_env {
                for dir in path.split(':').filter(|d| !d.is_empty()) {
                    cli_candidates.push(std::path::Path::new(dir).join("tailscale"));
                }
            }
            cli_candidates.push("/opt/homebrew/bin/tailscale".into());
            cli_candidates.push("/usr/local/bin/tailscale".into());
            if has_macos_brew_socket {
                candidates.extend(cli_candidates);
                candidates.extend(app_candidates);
            } else {
                candidates.extend(app_candidates);
                candidates.extend(cli_candidates);
            }
        }
        "windows" => {
            if let Some(pf) = program_files.map(str::trim).filter(|s| !s.is_empty()) {
                candidates.push(join_windows_path(pf, r"Tailscale\tailscale.exe"));
            }
            candidates.push(std::path::PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"));
            if let Some(pf86) = program_files_x86.map(str::trim).filter(|s| !s.is_empty()) {
                candidates.push(join_windows_path(pf86, r"Tailscale\tailscale.exe"));
            }
            if let Some(path) = path_env {
                for dir in path
                    .split(';')
                    .map(|d| d.trim().trim_matches('"'))
                    .filter(|d| !d.is_empty())
                {
                    candidates.push(join_windows_path(dir, "tailscale.exe"));
                }
            }
        }
        _ => {
            if let Some(path) = path_env {
                for dir in std::env::split_paths(path) {
                    candidates.push(dir.join("tailscale"));
                }
            }
        }
    }
    candidates.into_iter().find(|p| is_executable(p))
}

/// Locate the system curl executable for HTTPS probe verification using fixed OS locations only.
pub fn resolve_curl_in(
    os: &str,
    _path_env: Option<&str>,
    system_root: Option<&str>,
    is_executable: impl Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    match os {
        "linux" => {
            candidates.push("/usr/bin/curl".into());
            candidates.push("/bin/curl".into());
        }
        "macos" => {
            candidates.push("/usr/bin/curl".into());
        }
        "windows" => {
            let root = system_root
                .map(|s| s.trim().trim_matches('"'))
                .filter(|s| !s.is_empty())
                .unwrap_or(r"C:\Windows");
            candidates.push(join_windows_path(root, r"System32\curl.exe"));
        }
        _ => {}
    }
    candidates.into_iter().find(|p| is_executable(p))
}

pub fn macos_has_brew_socket() -> bool {
    #[cfg(unix)]
    {
        use crate::plat::fs::FileTypeExt;
        std::fs::metadata("/var/run/tailscaled.socket").is_ok_and(|m| m.file_type().is_socket())
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn is_runnable(path: &std::path::Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| crate::plat::fs::runnable(&m))
}

pub fn tailscale_cli() -> Option<std::path::PathBuf> {
    let path_env = std::env::var("PATH").ok();
    let pf = std::env::var("ProgramFiles").ok();
    let pf86 = std::env::var("ProgramFiles(x86)").ok();
    let home = std::env::var("HOME").ok();
    resolve_tailscale_in(
        std::env::consts::OS,
        path_env.as_deref(),
        pf.as_deref(),
        pf86.as_deref(),
        home.as_deref(),
        macos_has_brew_socket(),
        is_runnable,
    )
}

pub fn tailscale_program() -> std::ffi::OsString {
    tailscale_cli()
        .map(|p| p.into_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("tailscale"))
}

pub fn curl_cli() -> Option<std::path::PathBuf> {
    let path_env = std::env::var("PATH").ok();
    let system_root = std::env::var("SystemRoot").ok();
    resolve_curl_in(
        std::env::consts::OS,
        path_env.as_deref(),
        system_root.as_deref(),
        is_runnable,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn tailnet_no_owner_no_trust() {
        assert!(!trusts("", "") && !trusts("", "a@b") && !trusts("a@b", ""));
        assert!(trusts("a@b", "a@b") && !trusts("a@b", "c@d"));
    }
    #[test] fn tailnet_login_from_whois() {
        assert_eq!(login(r#"{"UserProfile":{"LoginName":"me@x.com"},"Node":{}}"#), "me@x.com");
        assert_eq!((login("not json"), login("{}")), (String::new(), String::new()));
    }

    // A simulated Unix PATH still goes through the host's Path::join.
    fn has<'a>(targets: &'a [&str]) -> impl Fn(&std::path::Path) -> bool + 'a {
        move |p| targets.iter().any(|t| std::path::Path::new(t) == p)
    }
    #[test] fn tailscale_finds_a_path_only_install_in_the_second_folder() {
        for (os, path, exe) in [
            ("linux", "/missing:/tools/bin", "/tools/bin/tailscale"),
            ("macos", "/missing:/tools/bin", "/tools/bin/tailscale"),
            ("windows", r#"C:\Missing;"D:\My Tools""#, r"D:\My Tools\tailscale.exe"),
        ] {
            let found = resolve_tailscale_in(os, Some(path), None, None, None, false, has(&[exe]));
            assert_eq!(found.as_deref(), Some(std::path::Path::new(exe)), "{os}");
        }
    }

}
