//! Signing a Backplane hub in to Backplane Enterprise, and connecting it to
//! the person's remote hub (VM), with no hand-written files:
//!
//! - `backplane cloud login`   opens the browser, and on return stores the
//!   server URL and the person's token in `<home>/secrets/enterprise.json`
//!   (0600), the file the Backplane hub already reads.
//! - `backplane cloud status`  who is signed in, and their remote hubs.
//! - `backplane cloud connect` picks the person's remote hub (waking it) and
//!   runs the relay bridge to it with that sign-in.
//! - `backplane cloud logout`  revokes the token on the server and forgets it.
//!
//! Security: the sign-in is the server's PKCE loopback flow. The listener
//! binds 127.0.0.1 on a random port, takes exactly one request, and the code
//! it receives is worthless without the verifier that never leaves this
//! process. The token is written only to the secret file (owner-only,
//! atomically) and is never printed, logged or put in a URL or argv.

use anyhow::{bail, Context};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use super::core::Secret;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;

pub const DEFAULT_URL: &str = "https://enterprise.backplaneworks.com";
const LOGIN_WAIT: Duration = Duration::from_secs(300);

/// `<home>/secrets/enterprise.json`.
pub fn secret_file(home: &Path) -> PathBuf {
    home.join("secrets").join("enterprise.json")
}

/// Where `connect` makes a remote hub reachable on this machine when no
/// `--peer-listen` is given: a port of its own per VM, the same every run.
/// The desktop's hub knows a paired hub by this address, so two VMs must not
/// share one: the second could not pair ("already linked") and the saved
/// link of the first would lead to the second.
pub fn default_door(vm: uuid::Uuid) -> std::net::SocketAddr {
    let port = 41000 + (vm.as_u128() % 9000) as u16;
    std::net::SocketAddr::from(([127, 0, 0, 1], port))
}

/// `https://…` anywhere, `http://` only on this machine (what the hub accepts too).
pub fn check_url(raw: &str) -> anyhow::Result<String> {
    let u = raw.trim().trim_end_matches('/').to_string();
    let parsed = url::Url::parse(&u).ok().filter(|p| p.host_str().is_some()).with_context(|| format!("{raw:?} is not a server address"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.query().is_some() || parsed.fragment().is_some() {
        bail!("the server address must be just https://host[:port]");
    }
    let loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]" | "::1"));
    match parsed.scheme() {
        "https" => Ok(u),
        "http" if loopback => Ok(u),
        _ => bail!("the server address must start with https://"),
    }
}

/// The stored sign-in: (server URL, token). `None` when not signed in.
pub fn read_sign_in(home: &Path) -> anyhow::Result<Option<(String, Secret<String>)>> {
    let path = secret_file(home);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let v: Value = serde_json::from_str(&text).with_context(|| format!("{} is not valid JSON", path.display()))?;
    let (Some(url), Some(token)) = (v["url"].as_str(), v["token"].as_str()) else { return Ok(None) };
    if token.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some((check_url(url)?, Secret::new(token.trim().to_string()))))
}

/// A bridge's token source: a plain token file, or the hub's
/// `enterprise.json` (its `token`). The file is re-read at every reconnect,
/// so a fresh `login` is picked up without restarting the bridge.
pub fn read_token_file(path: &Path) -> anyhow::Result<Secret<String>> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("read token file {}", path.display()))?;
    let t = raw.trim();
    let token = if t.starts_with('{') {
        serde_json::from_str::<Value>(t).ok().and_then(|v| v["token"].as_str().map(|s| s.trim().to_string())).unwrap_or_default()
    } else {
        t.to_string()
    };
    if token.is_empty() {
        bail!("no sign-in in {}: run `backplane cloud login`", path.display());
    }
    Ok(Secret::new(token))
}

/// Store (or with `None`, forget) the sign-in, keeping any other key in the
/// file. Owner-only, replaced atomically.
pub fn write_sign_in(home: &Path, sign_in: Option<(&str, &Secret<String>)>) -> anyhow::Result<()> {
    let path = secret_file(home);
    let dir = path.parent().context("no secrets folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let mut doc = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let obj = doc.as_object_mut().context("enterprise.json is not an object")?;
    match sign_in {
        Some((url, token)) => {
            obj.insert("url".into(), json!(url));
            obj.insert("token".into(), json!(token.expose()));
        }
        None => {
            obj.remove("token");
        }
    }
    let text = format!("{}\n", serde_json::to_string_pretty(&doc)?);
    let tmp = dir.join(format!(".enterprise.json.{}.tmp", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.with_context(|| format!("write {}", path.display()))
}

fn http() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(Duration::from_secs(30)).redirect(reqwest::redirect::Policy::none()).user_agent("backplane-desktop").build()?)
}

/// What a non-2xx answer means, in words. Never includes the body.
fn refusal(status: reqwest::StatusCode, what: &str) -> anyhow::Error {
    anyhow::anyhow!(match status.as_u16() {
        401 => format!("{what}: the sign-in is no longer valid. Run `backplane cloud login` again"),
        402 => format!("{what}: the workspace's subscription does not cover this"),
        403 => format!("{what}: your role does not allow this"),
        404 => format!("{what}: not found"),
        409 => format!("{what}: it is already in use (another desktop is connected)"),
        429 => format!("{what}: too many attempts; wait a minute"),
        c => format!("{what}: the server answered {c}"),
    })
}

async fn get_json(client: &reqwest::Client, url: &str, token: &Secret<String>, what: &str) -> anyhow::Result<Value> {
    let resp = client.get(url).bearer_auth(token.expose()).send().await.map_err(|e| anyhow::anyhow!("{what}: could not reach the server ({})", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(refusal(resp.status(), what));
    }
    resp.json().await.map_err(|_| anyhow::anyhow!("{what}: the server sent an answer this version does not understand"))
}

pub struct LoginOpts {
    pub url: String,
    pub home: PathBuf,
    /// Org slug for single sign-on (`acme`); without it, a social sign-in.
    pub org: Option<String>,
    /// `google` | `github` | `microsoft` | `oidc` | `saml`.
    pub provider: Option<String>,
    pub device_name: Option<String>,
    pub open_browser: bool,
}

/// The sign-in link for the browser.
fn start_url(base: &str, org: Option<&str>, provider: Option<&str>, idp: Option<Uuid>, redirect: &str, challenge: &str) -> anyhow::Result<String> {
    let mut u = url::Url::parse(base)?;
    {
        let mut q = u.query_pairs_mut();
        match org {
            Some(org) => {
                q.append_pair("org", org);
                match (idp, provider) {
                    (Some(id), _) => q.append_pair("idpId", &id.to_string()),
                    (None, Some(p)) => q.append_pair("provider", p),
                    (None, None) => bail!("which sign-in? Pass --provider"),
                };
            }
            None => {
                q.append_pair("provider", provider.unwrap_or("google"));
                q.append_pair("intent", "login");
            }
        }
        q.append_pair("desktopRedirect", redirect);
        q.append_pair("desktopChallenge", challenge);
    }
    u.set_path(if org.is_some() { "/v1/auth/oauth/start" } else { "/v1/signup/start" });
    Ok(u.to_string())
}

/// The org's sign-in, when it has exactly one; otherwise say which to choose.
async fn pick_idp(client: &reqwest::Client, base: &str, org: &str) -> anyhow::Result<Uuid> {
    let mut u = url::Url::parse(&format!("{base}/v1/auth/providers"))?;
    u.query_pairs_mut().append_pair("org", org);
    let resp = client.get(u).send().await.map_err(|e| anyhow::anyhow!("could not reach {base} ({})", e.without_url()))?;
    if !resp.status().is_success() {
        bail!("{base} answered {} when asked how {org} signs in", resp.status().as_u16());
    }
    let list: Vec<Value> = resp.json().await.map_err(|_| anyhow::anyhow!("the server's answer was not understood"))?;
    choose_idp(org, &list)
}

/// Is social sign-in with `provider` offered here?
async fn check_social(client: &reqwest::Client, base: &str, provider: &str) -> anyhow::Result<()> {
    let resp = client.get(format!("{base}/v1/signup/config")).send().await.map_err(|e| anyhow::anyhow!("could not reach {base} ({})", e.without_url()))?;
    // An older server without this route: let the browser flow decide.
    if !resp.status().is_success() {
        return Ok(());
    }
    let cfg: Value = resp.json().await.unwrap_or(Value::Null);
    social_allowed(base, provider, &cfg)
}

fn social_allowed(base: &str, provider: &str, cfg: &Value) -> anyhow::Result<()> {
    let offered: Vec<&str> = cfg["providers"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().or_else(|| p["provider"].as_str()).or_else(|| p["id"].as_str())).collect()).unwrap_or_default();
    if cfg["enabled"] == json!(false) || offered.is_empty() {
        bail!("{base} signs people in through their workspace. Pass --org <your workspace> (the name in your portal address)");
    }
    if !offered.contains(&provider) {
        bail!("{base} does not offer sign-in with {provider}. Use --provider {} or --org <your workspace>", offered.join(" or --provider "));
    }
    Ok(())
}

fn choose_idp(org: &str, list: &[Value]) -> anyhow::Result<Uuid> {
    let id = |v: &Value| v["id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
    match list {
        [] => bail!("no single sign-on is set up for a workspace named {org:?}. Check the name (it is the one in your portal address), or leave --org out to sign in with Google or GitHub"),
        [one] => id(one).context("the server's answer was not understood"),
        many => {
            let kinds: Vec<String> = many.iter().map(|v| format!("{} (--provider {})", v["displayName"].as_str().unwrap_or("?"), v["provider"].as_str().unwrap_or("?"))).collect();
            bail!("{org} has more than one sign-in. Choose one: {}", kinds.join(", "))
        }
    }
}

/// This machine's name, where it says one (`HOSTNAME`, Windows' `COMPUTERNAME`, `/etc/hostname`).
pub fn host_name() -> Option<String> {
    ["HOSTNAME", "COMPUTERNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
}

fn open_in_browser(link: &str) -> bool {
    let (cmd, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![link])
    } else if cfg!(windows) {
        ("rundll32", vec!["url.dll,FileProtocolHandler", link])
    } else {
        ("xdg-open", vec![link])
    };
    std::process::Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Backplane</title><body style=\"font:16px system-ui;margin:15vh auto;max-width:28rem;text-align:center\"><h2>You're signed in</h2><p>Go back to Backplane. You can close this tab.</p>";
const FAIL_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Backplane</title><body style=\"font:16px system-ui;margin:15vh auto;max-width:28rem;text-align:center\"><h2>Sign-in did not finish</h2><p>Go back to Backplane and try again.</p>";

/// Wait for the browser to come back to the loopback listener with `?code=`.
/// Other requests (a favicon, a port scan) are answered 404 and ignored.
async fn wait_for_code(listener: TcpListener) -> anyhow::Result<Secret<String>> {
    loop {
        let (mut sock, peer) = listener.accept().await?;
        if !peer.ip().is_loopback() {
            continue;
        }
        let mut buf = vec![0u8; 8192];
        let mut n = 0;
        while n < buf.len() {
            match tokio::time::timeout(Duration::from_secs(5), sock.read(&mut buf[n..])).await {
                Ok(Ok(0)) | Err(_) | Ok(Err(_)) => break,
                Ok(Ok(k)) => {
                    n += k;
                    if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
            }
        }
        let head = String::from_utf8_lossy(&buf[..n]);
        let target = head.lines().next().and_then(|l| l.strip_prefix("GET ")).and_then(|l| l.split(' ').next()).unwrap_or("");
        let parsed = url::Url::parse(&format!("http://127.0.0.1{target}")).ok();
        let on_path = parsed.as_ref().is_some_and(|u| u.path() == "/callback");
        let code = parsed.as_ref().filter(|_| on_path).and_then(|u| u.query_pairs().find(|(k, _)| k == "code").map(|(_, v)| v.into_owned())).filter(|c| !c.is_empty() && c.len() <= 512);
        let (status, page) = match (&code, on_path) {
            (Some(_), _) => ("200 OK", DONE_PAGE),
            (None, true) => ("400 Bad Request", FAIL_PAGE),
            _ => ("404 Not Found", ""),
        };
        let reply = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}", page.len());
        let _ = sock.write_all(reply.as_bytes()).await;
        let _ = sock.shutdown().await;
        if let Some(c) = code {
            return Ok(Secret::new(c));
        }
        if on_path {
            bail!("the sign-in was cancelled or refused in the browser");
        }
    }
}

/// Sign in through the browser and store the result. Returns a line for the person.
pub async fn login(opts: LoginOpts) -> anyhow::Result<String> {
    let base = check_url(&opts.url)?;
    let client = http()?;
    let mut raw = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut raw);
    let verifier = Secret::new(URL_SAFE_NO_PAD.encode(raw));
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.expose().as_bytes()));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.context("cannot open a local port for the sign-in")?;
    let redirect = format!("http://127.0.0.1:{}/callback", listener.local_addr()?.port());
    // Org single sign-on must name which of the org's sign-ins to use: ask
    // the server what the org offers, so the person does not have to know.
    let idp = match (&opts.org, &opts.provider) {
        (Some(org), None) => Some(pick_idp(&client, &base, org).await?),
        _ => None,
    };
    // Without a workspace the only way in is social sign-in: say so now if
    // this server does not offer it, not after the browser shows an error.
    if opts.org.is_none() {
        check_social(&client, &base, opts.provider.as_deref().unwrap_or("google")).await?;
    }
    let link = start_url(&base, opts.org.as_deref(), opts.provider.as_deref(), idp, &redirect, &challenge)?;

    if opts.open_browser && open_in_browser(&link) {
        eprintln!("Your browser is opening to sign in to {base}.\nIf it does not, open this link:\n\n  {link}\n");
    } else {
        eprintln!("Open this link in your browser to sign in to {base}:\n\n  {link}\n");
    }
    let code = tokio::time::timeout(LOGIN_WAIT, wait_for_code(listener)).await.map_err(|_| anyhow::anyhow!("no sign-in arrived within 5 minutes; run `backplane cloud login` again"))??;

    let device = opts.device_name.clone().unwrap_or_else(|| host_name().map_or("Backplane desktop".to_string(), |h| format!("Backplane on {h}")));
    let resp = client
        .post(format!("{base}/v1/auth/desktop/token"))
        .json(&json!({ "code": code.expose(), "codeVerifier": verifier.expose(), "deviceName": device }))
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("could not reach the server to finish the sign-in ({})", e.without_url()))?;
    if !resp.status().is_success() {
        bail!(match resp.status().as_u16() {
            401 => "the server refused the sign-in (the code expired, or the account is suspended). Run `backplane cloud login` again".to_string(),
            c => format!("the server answered {c} when finishing the sign-in"),
        });
    }
    #[derive(serde::Deserialize)]
    struct Tok {
        token: Secret<String>,
    }
    let tok: Tok = resp.json().await.map_err(|_| anyhow::anyhow!("the server's sign-in answer was not understood"))?;
    let me = get_json(&client, &format!("{base}/v1/me"), &tok.token, "checking the new sign-in").await?;
    write_sign_in(&opts.home, Some((&base, &tok.token)))?;
    Ok(format!(
        "Signed in to {} as {}. Backplane on this machine now uses this account (stored in {}).",
        me["tenantName"].as_str().unwrap_or("your workspace"),
        me["email"].as_str().unwrap_or("you"),
        secret_file(&opts.home).display()
    ))
}

/// Revoke the token on the server (best effort) and forget it here.
pub async fn logout(home: &Path) -> anyhow::Result<String> {
    let Some((base, token)) = read_sign_in(home)? else { return Ok("Not signed in.".into()) };
    let revoked = match http()?.post(format!("{base}/v1/auth/logout")).bearer_auth(token.expose()).send().await {
        Ok(r) => r.status().is_success(),
        Err(_) => false,
    };
    write_sign_in(home, None)?;
    Ok(if revoked {
        "Signed out: the token is revoked and forgotten.".into()
    } else {
        format!("Signed out here, but {base} could not be reached to revoke the token: revoke it under Account → Tokens.")
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmInfo {
    pub id: Uuid,
    pub name: String,
    pub state: String,
    pub tunnel: String,
    pub mine: bool,
    pub kind: String,
    pub managed: bool,
}

impl VmInfo {
    pub fn is_desktop(&self) -> bool {
        self.kind == "desktop"
    }
}

/// The remote hubs this sign-in can see, the person's own first.
pub async fn list_vms(base: &str, token: &Secret<String>) -> anyhow::Result<(Value, Vec<VmInfo>)> {
    let client = http()?;
    let me = get_json(&client, &format!("{base}/v1/me"), token, "checking the sign-in").await?;
    let vms = get_json(&client, &format!("{base}/v1/vms"), token, "listing remote hubs").await?;
    let my_id = me["userId"].as_str().unwrap_or("").to_string();
    let mut out: Vec<VmInfo> = vms
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|v| {
            let kind = v["kind"].as_str().unwrap_or("cloud").to_string();
            let managed = v["managed"].as_bool().unwrap_or(kind != "desktop");
            Some(VmInfo {
                id: Uuid::parse_str(v["id"].as_str()?).ok()?,
                name: v["name"].as_str().unwrap_or("").to_string(),
                state: v["state"].as_str().unwrap_or("").to_string(),
                tunnel: v["tunnelState"].as_str().unwrap_or("").to_string(),
                mine: v["assignedUserId"].as_str() == Some(my_id.as_str()),
                kind,
                managed,
            })
        })
        .filter(|v| v.state != "terminated")
        .collect();
    out.sort_by_key(|v| (v.is_desktop(), !v.mine, v.name.clone()));
    Ok((me, out))
}

/// Which remote hub to connect to: the one named (by name or id), else the
/// person's only Cloud Hub (ignoring linked desktop hubs unless named explicitly).
/// Says what to do when that is not unambiguous.
pub fn pick_vm(vms: &[VmInfo], want: Option<&str>) -> anyhow::Result<VmInfo> {
    if let Some(w) = want {
        let hits: Vec<&VmInfo> = vms.iter().filter(|v| v.id.to_string() == w || v.name == w).collect();
        return match hits.as_slice() {
            [one] => Ok((*one).clone()),
            [] => bail!("no remote hub named {w:?}. Yours: {}", names(vms)),
            _ => bail!("more than one remote hub is named {w:?}: pass its id instead ({})", names(vms)),
        };
    }
    let cloud: Vec<&VmInfo> = vms.iter().filter(|v| !v.is_desktop()).collect();
    let mine: Vec<&VmInfo> = cloud.iter().copied().filter(|v| v.mine).collect();
    match (mine.as_slice(), cloud.as_slice()) {
        ([one], _) => Ok((*one).clone()),
        ([], [one]) => Ok((*one).clone()),
        ([], []) => bail!("you have no remote hub yet. Ask a workspace admin to create one for you (Workspace → Machines), then run this again"),
        _ => bail!("which remote hub? Pass --vm <name or id>: {}", names_ref(&cloud)),
    }
}

fn names(vms: &[VmInfo]) -> String {
    if vms.is_empty() {
        return "none".into();
    }
    vms.iter().map(|v| format!("{} ({})", v.name, v.id)).collect::<Vec<_>>().join(", ")
}

fn names_ref(vms: &[&VmInfo]) -> String {
    if vms.is_empty() {
        return "none".into();
    }
    vms.iter().map(|v| format!("{} ({})", v.name, v.id)).collect::<Vec<_>>().join(", ")
}

fn format_vm_status_line(v: &VmInfo) -> String {
    if v.is_desktop() {
        let link = if v.tunnel == "connected_mtls" { "online" } else { "offline" };
        return format!("Desktop hub {}: {link}", v.name);
    }
    let link = match (v.state.as_str(), v.tunnel.as_str()) {
        ("running", "connected_mtls") => "running, online",
        ("running", _) => "running, not connected yet",
        ("provisioning", _) => "being set up",
        _ if v.managed => "stopped (connecting wakes it)",
        _ => "stopped",
    };
    format!("Remote hub {}{}: {link}", v.name, if v.mine { "" } else { " (unassigned)" })
}

/// Who is signed in and what they can connect to.
pub async fn status(home: &Path) -> anyhow::Result<String> {
    let Some((base, token)) = read_sign_in(home)? else { return Ok("Not signed in. Run `backplane cloud login`.".into()) };
    let (me, vms) = list_vms(&base, &token).await?;
    let mut out = format!("Signed in to {} ({base}) as {}.\n", me["tenantName"].as_str().unwrap_or("your workspace"), me["email"].as_str().unwrap_or("you"));
    if vms.is_empty() {
        out.push_str("No remote hub yet.");
    }
    for v in &vms {
        out.push_str(&format_vm_status_line(v));
        out.push('\n');
    }
    Ok(out.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_vm_gets_its_own_local_address_and_keeps_it() {
        let a = uuid::Uuid::from_u128(0x1111_0000_0000_0000_0000_0000_0000_0001);
        let b = uuid::Uuid::from_u128(0x1111_0000_0000_0000_0000_0000_0000_0002);
        assert_eq!(default_door(a), default_door(a));
        assert_ne!(default_door(a), default_door(b));
        for vm in [a, b, uuid::Uuid::from_u128(u128::MAX), uuid::Uuid::nil()] {
            let d = default_door(vm);
            assert!(d.ip().is_loopback() && (41000..=49999).contains(&d.port()), "{d}");
        }
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("bpe-login-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_sign_in_file_is_private_and_keeps_other_keys() {
        let home = tmp();
        assert!(read_sign_in(&home).unwrap().is_none());
        std::fs::create_dir_all(home.join("secrets")).unwrap();
        std::fs::write(secret_file(&home), r#"{"url":"https://old.example","token":"old","other":{"k":1}}"#).unwrap();
        write_sign_in(&home, Some(("https://ent.example", &Secret::new("bpe_u_new".into())))).unwrap();
        let (url, tok) = read_sign_in(&home).unwrap().unwrap();
        assert_eq!((url.as_str(), tok.expose().as_str()), ("https://ent.example", "bpe_u_new"));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(secret_file(&home)).unwrap()).unwrap();
        assert_eq!(v["other"]["k"], 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(secret_file(&home)).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(home.join("secrets")).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert_eq!(read_token_file(&secret_file(&home)).unwrap().expose(), "bpe_u_new", "the bridge reads the same file");
        write_sign_in(&home, None).unwrap();
        assert!(read_sign_in(&home).unwrap().is_none());
        assert!(read_token_file(&secret_file(&home)).is_err());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(secret_file(&home)).unwrap()).unwrap();
        assert_eq!(v["url"], "https://ent.example", "the server stays for the next sign-in");
        let plain = home.join("user.token");
        std::fs::write(&plain, "bpe_u_plain\n").unwrap();
        assert_eq!(read_token_file(&plain).unwrap().expose(), "bpe_u_plain");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn server_addresses() {
        assert_eq!(check_url("https://ent.example/").unwrap(), "https://ent.example");
        assert!(check_url("http://127.0.0.1:8080").is_ok());
        for bad in ["http://ent.example", "ftp://x", "https://u:p@ent.example", "https://ent.example?x=1", "nonsense", ""] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_sign_in_link() {
        let sso = start_url("https://ent.example", Some("acme"), Some("oidc"), None, "http://127.0.0.1:5/callback", "CH").unwrap();
        assert_eq!(sso, "https://ent.example/v1/auth/oauth/start?org=acme&provider=oidc&desktopRedirect=http%3A%2F%2F127.0.0.1%3A5%2Fcallback&desktopChallenge=CH");
        let id = Uuid::new_v4();
        let by_id = start_url("https://ent.example", Some("acme"), Some("oidc"), Some(id), "http://127.0.0.1:5/callback", "CH").unwrap();
        assert!(by_id.contains(&format!("org=acme&idpId={id}&")) && !by_id.contains("provider="));
        assert!(start_url("https://ent.example", Some("acme"), None, None, "http://127.0.0.1:5/callback", "CH").is_err(), "the server refuses a link naming no sign-in");
        assert_eq!(choose_idp("acme", &[json!({ "id": id.to_string(), "provider": "oidc", "displayName": "Google" })]).unwrap(), id);
        assert!(choose_idp("acme", &[]).unwrap_err().to_string().contains("no single sign-on"));
        let two = [json!({ "id": id.to_string(), "provider": "oidc", "displayName": "Google" }), json!({ "id": Uuid::new_v4().to_string(), "provider": "saml", "displayName": "Okta" })];
        assert!(choose_idp("acme", &two).unwrap_err().to_string().contains("Okta (--provider saml)"));
        let social = start_url("https://ent.example", None, Some("github"), None, "http://127.0.0.1:5/callback", "CH").unwrap();
        assert!(social.starts_with("https://ent.example/v1/signup/start?provider=github&intent=login&"));
    }

    #[test]
    fn social_sign_in_is_refused_early_where_it_is_not_offered() {
        let off = social_allowed("https://ent.example", "google", &json!({ "enabled": false, "providers": [] })).unwrap_err().to_string();
        assert!(off.contains("--org <your workspace>"), "{off}");
        assert!(social_allowed("https://ent.example", "google", &json!({ "enabled": true, "providers": ["google", "github"] })).is_ok());
        assert!(social_allowed("https://ent.example", "github", &json!({ "enabled": true, "providers": [{ "provider": "github" }] })).is_ok());
        let other = social_allowed("https://ent.example", "github", &json!({ "enabled": true, "providers": ["google"] })).unwrap_err().to_string();
        assert!(other.contains("--provider google"), "{other}");
    }

    #[test]
    fn picking_a_remote_hub() {
        let vm = |name: &str, mine: bool| VmInfo {
            id: Uuid::new_v4(),
            name: name.into(),
            state: "stopped".into(),
            tunnel: String::new(),
            mine,
            kind: "cloud".into(),
            managed: true,
        };
        let desk = VmInfo {
            id: Uuid::new_v4(),
            name: "my-laptop".into(),
            state: "running".into(),
            tunnel: "stopped".into(),
            mine: true,
            kind: "desktop".into(),
            managed: false,
        };
        let (a, b, c) = (vm("ann", true), vm("pool", false), vm("pool2", false));
        assert_eq!(pick_vm(&[a.clone(), b.clone()], None).unwrap(), a, "my own");
        assert_eq!(pick_vm(&[a.clone(), desk.clone()], None).unwrap(), a, "linked desktop never shadows my Cloud Hub");
        assert_eq!(pick_vm(std::slice::from_ref(&b), None).unwrap(), b, "the only one");
        assert!(pick_vm(std::slice::from_ref(&desk), None).unwrap_err().to_string().contains("no remote hub yet"), "desktop alone is not auto-picked");
        assert_eq!(pick_vm(&[a.clone(), desk.clone()], Some("my-laptop")).unwrap(), desk, "explicit --vm can still pick a desktop hub");
        assert!(pick_vm(&[], None).unwrap_err().to_string().contains("no remote hub yet"));
        assert!(pick_vm(&[b.clone(), c.clone()], None).unwrap_err().to_string().contains("--vm"));
        assert_eq!(pick_vm(&[a.clone(), b.clone()], Some("pool")).unwrap(), b);
        assert_eq!(pick_vm(&[a.clone(), b.clone()], Some(&a.id.to_string())).unwrap(), a);
        assert!(pick_vm(&[a, b], Some("nope")).is_err());
        assert_eq!(format_vm_status_line(&desk), "Desktop hub my-laptop: offline");
        let desk_up = VmInfo { tunnel: "connected_mtls".into(), ..desk };
        assert_eq!(format_vm_status_line(&desk_up), "Desktop hub my-laptop: online");
    }

    #[tokio::test]
    async fn the_loopback_listener_takes_only_the_callback() {
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        let wait = tokio::spawn(wait_for_code(l));
        let get = |path: &'static str| async move {
            let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes()).await.unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out).await;
            out
        };
        assert!(get("/favicon.ico").await.starts_with("HTTP/1.1 404"));
        assert!(get("/other?code=abc").await.starts_with("HTTP/1.1 404"));
        let ok = get("/callback?code=tenant.c0de").await;
        assert!(ok.starts_with("HTTP/1.1 200") && ok.contains("signed in") && !ok.contains("c0de"));
        assert_eq!(wait.await.unwrap().unwrap().expose(), "tenant.c0de");
    }
}
