//! Pairing this desktop's hub with a remote hub nobody sits at.
//!
//! Backplane hubs pair with a code made on one hub and a check code a person
//! compares on both before approving. At a remote hub there is no one to read
//! the code or approve, so the control plane carries the two short values:
//! `backplane cloud connect --pair` asks to pair, takes the code the remote
//! hub made, runs `backplane pair --join <bridge address> <code>` on this
//! machine, and deposits the check code that command shows. The remote hub
//! approves only the one request showing that check code.
//!
//! The pairing code has to be passed to `backplane pair` as an argument (that
//! is its interface); it is single use, minutes lived, and worthless once the
//! pairing is approved or expires.

use super::core::Secret;
use anyhow::{bail, Context};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use uuid::Uuid;

/// The check code `backplane pair --join` shows (`Check code 616010: it must be …`).
pub fn parse_join_check(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("Check code ")?;
    let code: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (4..=10).contains(&code.len()).then_some(code)
}

pub struct DesktopPair<'a> {
    /// The control plane (`https://…`) and the person's sign-in.
    pub base: &'a str,
    pub token: &'a Secret<String>,
    pub vm_id: Uuid,
    /// This desktop's hub home.
    pub home: &'a Path,
    /// Where the relay bridge reaches the remote hub on this machine.
    pub door: std::net::SocketAddr,
    pub backplane_bin: &'a Path,
    /// Pair over the desktop's own outbound link (the remote hub needs no
    /// address for the desktop). Needs a hub that knows `--over-link`.
    pub over_link: bool,
}

async fn person(client: &reqwest::Client, method: reqwest::Method, url: &str, token: &Secret<String>, body: Option<Value>, what: &str) -> anyhow::Result<Value> {
    let mut req = client.request(method, url).bearer_auth(token.expose());
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.map_err(|e| anyhow::anyhow!("{what}: could not reach the server ({})", e.without_url()))?;
    let status = resp.status();
    if !status.is_success() {
        bail!(match status.as_u16() {
            401 => format!("{what}: the sign-in is no longer valid. Run `backplane cloud login` again"),
            404 => format!("{what}: this server cannot pair for you (not your remote hub, or the server needs an update)"),
            409 => format!("{what}: the remote hub is not running or the pairing was restarted; try again"),
            c => format!("{what}: the server answered {c}"),
        });
    }
    Ok(resp.json().await.unwrap_or(Value::Null))
}

/// Pair this desktop's hub with the remote hub behind the bridge. Returns the
/// hub tool's last line (`Paired with <name>.`).
pub async fn pair_desktop(p: DesktopPair<'_>) -> anyhow::Result<String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).redirect(reqwest::redirect::Policy::none()).build()?;
    let url = format!("{}/v1/vms/{}/pairing", p.base, p.vm_id);
    let asked = person(&client, reqwest::Method::POST, &url, p.token, None, "asking to pair").await?;
    // This ask's id: every later step names it, so nothing left over from an earlier attempt can interfere.
    let exchange = asked["id"].as_str().context("the server did not start a pairing")?.to_string();
    let status_url = format!("{url}?id={exchange}");

    // The remote hub makes a code; it is handed to us once.
    let mut code = None;
    for _ in 0..90 {
        let st = person(&client, reqwest::Method::GET, &status_url, p.token, None, "waiting for the remote hub").await?;
        match st["state"].as_str() {
            Some("code") => {
                code = st["code"].as_str().map(|c| Secret::new(c.to_string()));
                break;
            }
            Some("wanted") => tokio::time::sleep(Duration::from_secs(1)).await,
            _ => bail!("the pairing was interrupted (the remote hub restarted or was reassigned); run `backplane cloud connect --pair` again"),
        }
    }
    let code = code.context("the remote hub did not answer the pairing request within 90 seconds. Is it online (`backplane cloud status`)? Its image may predate pairing")?;

    let mut cmd = tokio::process::Command::new(p.backplane_bin);
    crate::sys::no_window_tokio(&mut cmd);
    cmd.arg("pair").arg("--join").arg(format!("http://{}", p.door)).arg(code.expose());
    if p.over_link {
        cmd.arg("--over-link");
    }
    let mut child = cmd
        .arg("--home")
        .arg(p.home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("could not run {} (Backplane's command-line tool; pass --backplane-bin)", p.backplane_bin.display()))?;
    // What the hub tool says when it cannot pair (the remote hub is still
    // starting, or is too old for --over-link) is the best explanation there is.
    let mut errors = BufReader::new(child.stderr.take().context("no error output from the hub tool")?).lines();
    let said_wrong = tokio::spawn(async move {
        let mut all = String::new();
        while let Ok(Some(l)) = errors.next_line().await {
            if all.len() < 4096 {
                all.push_str(&l);
                all.push('\n');
            }
        }
        join_failure(&all)
    });
    drop(code);
    let mut lines = BufReader::new(child.stdout.take().context("no output from the hub tool")?).lines();
    let mut last = String::new();
    let mut deposited = false;
    let done = async {
        while let Some(line) = lines.next_line().await? {
            if !deposited {
                if let Some(check) = parse_join_check(&line) {
                    // The remote hub will approve the one request showing this check code.
                    person(&client, reqwest::Method::PUT, &format!("{url}/check"), p.token, Some(json!({ "id": exchange, "check": check })), "sending the check code").await?;
                    deposited = true;
                    continue;
                }
            }
            if !line.trim().is_empty() {
                last = line.trim().to_string();
            }
        }
        anyhow::Ok(child.wait().await?)
    };
    let status = tokio::time::timeout(Duration::from_secs(150), done).await.map_err(|_| anyhow::anyhow!("the remote hub did not approve the pairing in time; run `backplane cloud connect --pair` again"))??;
    let why = said_wrong.await.unwrap_or_default();
    verify_join_outcome(status.success(), deposited, p.backplane_bin, &last, &why)
}

/// Check the outcome of `backplane pair --join`: an older or wrapper CLI that
/// ignores `--join` (for example printing a phone QR code and exiting 0) must
/// never be mistaken for a completed machine pairing.
fn verify_join_outcome(success: bool, deposited: bool, backplane_bin: &Path, last: &str, stderr_reason: &str) -> anyhow::Result<String> {
    if !success {
        let why = if stderr_reason.is_empty() { last } else { stderr_reason };
        bail!("pairing did not complete{}", if why.is_empty() { String::new() } else { format!(": {why}") });
    }
    if !deposited {
        bail!(
            "pairing did not complete: {} exited without starting a machine pairing (no check code was shown; update Backplane or pass --backplane-bin)",
            backplane_bin.display()
        );
    }
    Ok(if last.is_empty() { "Paired.".into() } else { last.to_string() })
}

/// Why `backplane pair --join` failed, from what it printed: its own reason
/// (the last line), or, when it only printed its usage, that it does not know
/// a flag we passed.
pub fn join_failure(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    match lines.first() {
        None => String::new(),
        Some(first) if first.starts_with("usage:") => "this Backplane is too old to pair over its own link. Update Backplane, or pass --no-over-link".to_string(),
        Some(_) => lines.last().map(|l| l.chars().take(300).collect()).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Output captured from a real hub (build 20261130).
    const JOIN: &str = "Check code 616010: it must be the same on the other machine's request. Waiting for it to be approved there...";

    #[test]
    fn the_check_code_is_read_as_it_is_printed() {
        assert_eq!(parse_join_check(JOIN).as_deref(), Some("616010"));
        assert_eq!(parse_join_check("Paired with vmhub."), None);
        assert_eq!(parse_join_check("Check code : x"), None);
    }

    #[test]
    fn a_failed_join_says_why() {
        assert_eq!(join_failure(""), "");
        assert_eq!(join_failure("That hub is still starting. Try again in a moment.\n"), "That hub is still starting. Try again in a moment.");
        let usage = "usage: backplane pair                          a link, a short code and a QR code for a new phone or computer\n       backplane pair --machine                make a code\n";
        assert!(join_failure(usage).contains("--no-over-link"));
    }

    #[test]
    fn exit_zero_without_check_code_is_refused() {
        let bin = Path::new("/usr/local/bin/backplane");
        let err = verify_join_outcome(true, false, bin, "QR as a picture: /home/user/pair-qr.png", "").unwrap_err().to_string();
        assert!(err.contains("no check code was shown") && err.contains("--backplane-bin"), "{err}");
        assert_eq!(verify_join_outcome(true, true, bin, "Paired with vm.", "").unwrap(), "Paired with vm.");
        let fail = verify_join_outcome(false, true, bin, "", "rejected").unwrap_err().to_string();
        assert!(fail.contains("rejected"), "{fail}");
    }
}
