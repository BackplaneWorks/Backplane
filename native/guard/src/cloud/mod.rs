//! `backplane cloud ...`: this machine's side of Backplane's cloud service (Backplane Enterprise): sign in, reach your remote hub, and
//! link this desktop's hub to your account. Client side only: it dials out (HTTPS, WSS, mTLS) with the person's sign-in or this hub's own
//! certificate and serves nothing but loopback. The hub runs `cloud connect`, `cloud link` and `cloud unlink` itself
//! (native/host/src/net/enterprise_hub.rs, enterprise_autolink.rs); a person can run every one of them at a terminal.
//!
//! Nothing here is shared with the hub or the guard's own job (keeping a hub running): `backplane hub ...` never reaches this module, and
//! this module starts its async runtime only for a `cloud` command.
pub mod bridge;
pub mod core;
pub mod hubclient;
pub mod link;
pub mod login;
pub mod pairing;
pub mod protocol;

use anyhow::{bail, Context};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

pub const USAGE: &str = "usage: backplane cloud login [--url URL] [--org WORKSPACE] [--provider NAME] [--no-browser]
                                             sign this machine's hub in through the browser
       backplane cloud status                who is signed in, and the hubs you can reach
       backplane cloud logout                revoke the sign-in and forget it
       backplane cloud connect [--vm NAME|ID] [--pair] [--peer-listen ADDRESS]
                                             reach your remote hub from this machine while this runs (a stopped one is woken);
                                             --pair also pairs this desktop's hub with it
       backplane cloud link [--name NAME] [--relink]
                                             link this desktop's hub to your account so your other devices reach it, while this runs
       backplane cloud unlink                unlink it and delete its key
Which hub: --home DIR, else $BACKPLANE_HOME, else the one started with --default.
login:   --url is the server (default https://enterprise.backplaneworks.com); --org is your workspace's name for single sign-on;
         --provider is google, github, microsoft, oidc or saml; --device-name names this sign-in in your account.
connect: --local-hub URL (default: the hub of --home), --ca-cert FILE (one more trusted root), --pair-wait-secs N, --no-over-link,
         --no-wake (a stopped hub is left stopped), --backplane-bin PATH; with --api-url URL --token-file FILE it connects to the hub whose id --vm gives, as the hub runs it.
link:    --json prints its events one JSON object per line (what the hub reads); --api-url, --token-file, --state-dir, --local-hub,
         --peer-listen, --ca-cert, --relay-url and --hub-token-file override what --home gives. unlink takes the same four first.
More output: BACKPLANE_CLOUD_LOG=info (or debug), on stderr.
";

/// Flags that stand alone; every other `--flag` takes a value.
const SWITCHES: &[&str] = &["no-browser", "pair", "no-over-link", "no-wake", "relink", "json"];

/// The flags each command knows. An unknown one is a usage error, never ignored.
fn known(verb: &str) -> &'static [&'static str] {
    match verb {
        "login" => &["home", "url", "org", "provider", "device-name", "no-browser"],
        "status" | "logout" => &["home"],
        "connect" => &["home", "vm", "pair", "peer-listen", "local-hub", "ca-cert", "pair-wait-secs", "no-over-link", "no-wake", "backplane-bin", "api-url", "token-file"],
        "link" => &["home", "name", "relink", "json", "api-url", "token-file", "state-dir", "local-hub", "peer-listen", "ca-cert", "relay-url", "hub-token-file"],
        "unlink" => &["home", "json", "api-url", "token-file", "state-dir", "ca-cert"],
        _ => &[],
    }
}

#[derive(Debug, PartialEq)]
pub struct Parsed {
    pub verb: String,
    pub flags: HashMap<String, String>,
}

impl Parsed {
    fn get(&self, k: &str) -> Option<&str> {
        self.flags.get(k).map(String::as_str).filter(|v| !v.trim().is_empty())
    }
    fn has(&self, k: &str) -> bool {
        self.flags.contains_key(k)
    }
    fn path(&self, k: &str) -> Option<PathBuf> {
        self.get(k).map(PathBuf::from)
    }
}

/// The command line after `cloud`. Err is what to say before exit 2 (`--help`: the usage, exit 0, decided by the caller).
pub fn parse(a: &[String]) -> Result<Parsed, String> {
    let verb = match a.first().map(String::as_str) {
        Some(v @ ("login" | "status" | "logout" | "connect" | "link" | "unlink")) => v.to_string(),
        _ => return Err(USAGE.to_string()),
    };
    let allowed = known(&verb);
    let mut flags = HashMap::new();
    let mut i = 1;
    while i < a.len() {
        let Some(key) = a[i].strip_prefix("--") else { return Err(format!("unexpected argument {:?}\n{USAGE}", a[i])) };
        if !allowed.contains(&key) {
            return Err(format!("backplane cloud {verb} does not take --{key}\n{USAGE}"));
        }
        if SWITCHES.contains(&key) {
            flags.insert(key.to_string(), "true".to_string());
            i += 1;
            continue;
        }
        let Some(val) = a.get(i + 1) else { return Err(format!("--{key} needs a value\n{USAGE}")) };
        flags.insert(key.to_string(), val.clone());
        i += 2;
    }
    Ok(Parsed { verb, flags })
}

/// The hub home to act on: `--home`, else `$BACKPLANE_HOME`, else the one started with `--default` (as `backplane hub` and `backplane pair`).
fn home_of(p: &Parsed) -> anyhow::Result<PathBuf> {
    p.path("home")
        .or_else(|| std::env::var_os("BACKPLANE_HOME").filter(|v| !v.is_empty()).map(PathBuf::from))
        .or_else(|| crate::store::pointer().and_then(|f| std::fs::read_to_string(f).ok()).map(|s| PathBuf::from(s.trim())).filter(|h| !h.as_os_str().is_empty()))
        .context("which hub? --home DIR, or BACKPLANE_HOME")
}

/// Where the hub of `home` listens on this machine.
fn local_hub_of(p: &Parsed, home: Option<&Path>) -> anyhow::Result<String> {
    if let Some(u) = p.get("local-hub") {
        return Ok(u.to_string());
    }
    let home = home.context("which hub? --home DIR, or --local-hub URL")?;
    let port = crate::pair::port_of(home).with_context(|| format!("no hub seems to run for {}: start it, or give --local-hub URL", home.display()))?;
    Ok(format!("http://127.0.0.1:{port}"))
}

fn addr(p: &Parsed, k: &str) -> anyhow::Result<Option<SocketAddr>> {
    p.get(k).map(|a| a.parse::<SocketAddr>().with_context(|| format!("--{k} takes an address like 127.0.0.1:41000"))).transpose()
}

/// Where this desktop hub keeps its link (device id, key, certificate): the folder the hub itself uses.
pub fn link_state_dir(home: &Path) -> PathBuf {
    home.join("secrets").join("enterprise-autolink")
}

fn log_level() -> tracing::Level {
    match std::env::var("BACKPLANE_CLOUD_LOG").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "error" => tracing::Level::ERROR,
        "info" => tracing::Level::INFO,
        "debug" => tracing::Level::DEBUG,
        "trace" => tracing::Level::TRACE,
        _ => tracing::Level::WARN,
    }
}

/// `backplane cloud ...`: the exit code.
pub fn run(a: &[String]) -> i32 {
    if a.iter().any(|x| x == "-h" || x == "--help") {
        print!("{USAGE}");
        return 0;
    }
    let p = match parse(a) {
        Ok(p) => p,
        Err(say) => {
            eprint!("{say}");
            return 2;
        }
    };
    let _ = tracing_subscriber::fmt().with_writer(std::io::stderr).with_ansi(false).with_max_level(log_level()).try_init();
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("backplane cloud: {e}");
            return 1;
        }
    };
    match rt.block_on(dispatch(p)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("backplane cloud: {}", bridge::scrub_err(&format!("{e:#}")));
            1
        }
    }
}

async fn dispatch(p: Parsed) -> anyhow::Result<i32> {
    match p.verb.as_str() {
        "login" => {
            let msg = login::login(login::LoginOpts {
                url: p.get("url").unwrap_or(login::DEFAULT_URL).to_string(),
                home: home_of(&p)?,
                org: p.get("org").map(str::to_string),
                provider: p.get("provider").map(str::to_string),
                device_name: p.get("device-name").map(str::to_string),
                open_browser: !p.has("no-browser"),
            })
            .await?;
            println!("{msg}");
            Ok(0)
        }
        "status" => {
            println!("{}", login::status(&home_of(&p)?).await?);
            Ok(0)
        }
        "logout" => {
            println!("{}", login::logout(&home_of(&p)?).await?);
            Ok(0)
        }
        "connect" => connect(&p).await.map(|()| 0),
        "link" => {
            link::json_events(p.has("json"));
            let stop = link::run_desktop_link(link_opts(&p)?).await?;
            link::finish(stop)
        }
        "unlink" => {
            link::json_events(p.has("json"));
            link::run_desktop_unlink(unlink_opts(&p)?).await?;
            Ok(0)
        }
        _ => bail!("{USAGE}"),
    }
}

fn link_opts(p: &Parsed) -> anyhow::Result<link::LinkOpts> {
    // every path the hub passes is explicit; a person gives --home (or nothing) and the rest follows from it
    let home = home_of(p).ok();
    let need_home = || home.clone().context("which hub? --home DIR, or BACKPLANE_HOME");
    let api_url = match p.get("api-url") {
        Some(u) => u.to_string(),
        None => login::read_sign_in(&need_home()?)?.map(|(base, _)| base).context("not signed in: run `backplane cloud login` first")?,
    };
    Ok(link::LinkOpts {
        api_url,
        token_file: match p.path("token-file") {
            Some(f) => f,
            None => login::secret_file(&need_home()?),
        },
        state_dir: match p.path("state-dir") {
            Some(d) => d,
            None => link_state_dir(&need_home()?),
        },
        name: p.get("name").map(str::to_string).or_else(login::host_name).unwrap_or_else(|| "Desktop hub".to_string()),
        local_hub: local_hub_of(p, home.as_deref())?,
        peer_listen: addr(p, "peer-listen")?.unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0))),
        ca_cert: p.path("ca-cert"),
        relay_url: p.get("relay-url").map(str::to_string),
        relink: p.has("relink"),
        hub_token_file: p.path("hub-token-file").or_else(|| std::env::var_os("BP_HUB_TOKEN_FILE").filter(|v| !v.is_empty()).map(PathBuf::from)),
    })
}

fn unlink_opts(p: &Parsed) -> anyhow::Result<link::UnlinkOpts> {
    let home = home_of(p).ok();
    let need_home = || home.clone().context("which hub? --home DIR, or BACKPLANE_HOME");
    Ok(link::UnlinkOpts {
        // signed out already: the server cannot be told, and the key is deleted all the same
        api_url: match p.get("api-url") {
            Some(u) => u.to_string(),
            None => login::read_sign_in(&need_home()?).ok().flatten().map(|(base, _)| base).unwrap_or_default(),
        },
        token_file: match p.path("token-file") {
            Some(f) => f,
            None => login::secret_file(&need_home()?),
        },
        state_dir: match p.path("state-dir") {
            Some(d) => d,
            None => link_state_dir(&need_home()?),
        },
        ca_cert: p.path("ca-cert"),
    })
}

/// `backplane cloud connect`: the bridge to a remote hub, with the stored sign-in; `--pair` pairs this desktop's hub with it once it answers.
async fn connect(p: &Parsed) -> anyhow::Result<()> {
    // As the hub runs it: the server, the sign-in file and the hub's id are given, nothing is looked up.
    if p.has("api-url") || p.has("token-file") {
        let (Some(api), Some(token_file), Some(vm)) = (p.get("api-url"), p.path("token-file"), p.get("vm")) else {
            bail!("--api-url, --token-file and --vm ID go together");
        };
        if p.has("pair") {
            bail!("--pair needs the stored sign-in: leave --api-url and --token-file out");
        }
        let vm_id = Uuid::parse_str(vm).ok().context("with --api-url, --vm takes the hub's id")?;
        let peer_listen = addr(p, "peer-listen")?.unwrap_or_else(|| login::default_door(vm_id));
        let local_hub = local_hub_of(p, home_of(p).ok().as_deref())?;
        return bridge::run_desktop_bridge(api.to_string(), vm_id, token_file, p.path("ca-cert"), local_hub, peer_listen, !p.has("no-wake")).await;
    }

    let home = home_of(p)?;
    let Some((base, token)) = login::read_sign_in(&home)? else { bail!("not signed in: run `backplane cloud login` first") };
    let (_, vms) = login::list_vms(&base, &token).await?;
    drop(token);
    let vm = login::pick_vm(&vms, p.get("vm"))?;
    let local_hub = local_hub_of(p, Some(&home))?;
    let peer_listen = addr(p, "peer-listen")?.unwrap_or_else(|| login::default_door(vm.id));
    eprintln!("Connecting to remote hub {} through {base}. It is reachable on this machine at http://{peer_listen} while this runs.", vm.name);
    let bridge = bridge::run_desktop_bridge(base.clone(), vm.id, login::secret_file(&home), p.path("ca-cert"), local_hub, peer_listen, !p.has("no-wake"));
    if !p.has("pair") {
        return bridge.await;
    }
    // --pair: once the bridge reaches the remote hub, pair this desktop's hub with it (nobody has to be at the remote hub), then keep the bridge up.
    let backplane_bin = match p.path("backplane-bin") {
        Some(b) => b,
        None => std::env::current_exe().context("cannot tell where this program is; pass --backplane-bin")?,
    };
    let over_link = !p.has("no-over-link");
    let pair_wait_secs: u64 = p.get("pair-wait-secs").map(|s| s.parse::<u64>()).transpose().ok().context("--pair-wait-secs takes seconds")?.unwrap_or(300).clamp(30, 600);
    let pairing = async {
        let probe = reqwest::Client::builder().timeout(Duration::from_secs(5)).build()?;
        let mut reached = false;
        for _ in 0..pair_wait_secs {
            if matches!(probe.get(format!("http://{peer_listen}/healthz")).send().await, Ok(r) if r.status().is_success()) {
                reached = true;
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if !reached {
            bail!("the remote hub did not answer through the relay within {pair_wait_secs} seconds (it may still be starting)");
        }
        let Some((_, token)) = login::read_sign_in(&home)? else { bail!("not signed in: run `backplane cloud login` first") };
        pairing::pair_desktop(pairing::DesktopPair { base: &base, token: &token, vm_id: vm.id, home: &home, door: peer_listen, backplane_bin: &backplane_bin, over_link }).await
    };
    tokio::pin!(bridge);
    tokio::select! {
        r = &mut bridge => return r,
        paired = pairing => match paired {
            Ok(line) => eprintln!("{line} Your desktop and {} now share projects, threads and bots.", vm.name),
            Err(e) => eprintln!("Connected, but not paired: {}", bridge::scrub_err(&format!("{e:#}"))),
        },
    }
    bridge.await
}

#[cfg(test)]
mod tests;
