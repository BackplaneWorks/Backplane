//! Where a sign-in's browser is (docs/multiple-provider-accounts.md, "Signing in from another machine"): a hub is often not the machine the person sits at
//! (a Cloud Hub VM, an always-on machine, a phone's hub). So no sign-in the hub runs may open a browser on the hub's machine or wait on a localhost
//! callback there, unless the client that asked is a window on this very machine and the machine has a screen. Everything else gets the link (and a
//! device code, or a box for the code or address the browser ends on) sent to the client that asked. Each hub signs in for itself: no credential
//! file is copied between machines.
use std::sync::Mutex;

/// What a provider CLI is given as its browser, so it prints its sign-in link and opens nothing on the hub's machine.
pub const NO_BROWSER: &str = "/bin/true";

/// The connections that are a window on this machine (wire/mod.rs `local_view_socket`: a direct loopback socket, no proxy), for the life of each.
static LOCAL: Mutex<Vec<u64>> = Mutex::new(Vec::new());
pub fn note_local(client: u64) { let mut g = LOCAL.lock().unwrap(); if !g.contains(&client) { g.push(client) } }
pub fn forget(client: u64) { LOCAL.lock().unwrap().retain(|c| *c != client) }
pub fn is_local(client: u64) -> bool { LOCAL.lock().unwrap().contains(&client) }

/// Whether a machine has no screen a browser could open on: a Linux or BSD hub with neither an X nor a Wayland display (a VM, a server, a
/// service started outside the desktop session). macOS and Windows hubs run in the person's session.
pub fn headless_of(os: &str, display: &str, wayland: &str) -> bool { !matches!(os, "macos" | "windows") && display.trim().is_empty() && wayland.trim().is_empty() }
pub fn headless() -> bool {
    let v = |k: &str| std::env::var(k).unwrap_or_default();
    headless_of(std::env::consts::OS, &v("DISPLAY"), &v("WAYLAND_DISPLAY"))
}

/// The sign-in a client gets for the one it asked: `browser` (the provider sends the browser back to a localhost port of the hub's machine) only
/// for a window on this machine with a screen; any other client, and any hub without a screen, gets `device` (a link and a code, good anywhere).
pub fn login_mode<'a>(asked: &'a str, local_client: bool, headless: bool) -> &'a str { if asked == "browser" && (!local_client || headless) { "device" } else { asked } }

/// An `accounts` request as it is carried out for the client that sent it: a `login` whose mode changes (`login_mode`), with the mode it gets. None: as sent.
pub fn turned(p: &serde_json::Value, local_client: bool, headless: bool) -> Option<serde_json::Value> {
    if p.get("op").and_then(serde_json::Value::as_str) != Some("login") { return None }
    let asked = p.get("mode").and_then(serde_json::Value::as_str).unwrap_or("");
    let mode = login_mode(asked, local_client, headless);
    (mode != asked).then(|| { let mut q = p.clone(); q["mode"] = serde_json::json!(mode); q })
}

/// A provider's own login command for a sign-in shown on another machine, with no browser to open here: `env BROWSER=/bin/true <prog> <args>`
/// on Unix (the terminal takes no environment of its own); as it is on Windows, where the hub's session is the person's.
pub fn quiet_login(prog: &str, args: &[String], unix: bool) -> (String, Vec<String>) {
    quiet_login_for("", prog, args, unix)
}
/// [`quiet_login`] with provider-specific headless flags on Unix: `agy` needs `SSH_CONNECTION` so it uses file-based token storage and prints its
/// remote OAuth URL + code-paste prompt instead of attempting a local browser callback or OS keyring on a headless Cloud VM.
pub fn quiet_login_for(provider: &str, prog: &str, args: &[String], unix: bool) -> (String, Vec<String>) {
    if !unix || prog.is_empty() { return (prog.to_string(), args.to_vec()) }
    let mut a = vec![format!("BROWSER={NO_BROWSER}")];
    if provider == "agy" {
        a.push("SSH_CONNECTION=backplane".to_string());
        a.push("AGY_CLI_DISABLE_AUTO_UPDATE=1".to_string());
    }
    a.push(prog.to_string());
    a.extend(args.iter().cloned());
    ("/usr/bin/env".to_string(), a)
}

/// The linked hub extracts the last HTTPS link on a CLI screen. Check it here too,
/// before turning it into an open/copy button, including when the peer is older.
pub fn provider_link(provider: &str, url: &str) -> bool {
    use super::accounts_io::{query_pairs, sign_in_url};
    if url.len() > 8192 || !url.starts_with("https://") || url.contains(['#', '\\'])
        || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false
    }
    let endpoint = url.split('?').next().unwrap_or_default();
    match provider {
        "codex" => return matches!(url, "https://auth.openai.com/codex/device" | "https://chatgpt.com/device"),
        "claude" => {
            if !matches!(endpoint, "https://claude.ai/oauth/authorize" | "https://claude.com/cai/oauth/authorize")
                || sign_in_url(url, provider).is_empty() { return false }
        }
        "agy" => {
            if !matches!(endpoint, "https://accounts.google.com/o/oauth2/auth" | "https://accounts.google.com/o/oauth2/v2/auth") { return false }
        }
        _ => return true,
    }
    let mut redirect = false;
    for (key, value) in query_pairs(url) {
        match key.to_ascii_lowercase().as_str() {
            "access_token" | "refresh_token" | "id_token" | "client_secret" | "code_verifier"
            | "redirect" | "redirect_url" | "continue" | "next" | "return_to" => return false,
            "code" if provider != "claude" || key != "code" || value != "true" => return false,
            "redirect_uri" => {
                if redirect || key != "redirect_uri" { return false }
                redirect = match provider {
                    "claude" => matches!(value.as_str(), "https://platform.claude.com/oauth/code/callback" | "https://console.anthropic.com/oauth/code/callback"),
                    _ => value == "https://antigravity.google/oauth-callback",
                };
                if !redirect { return false }
            }
            _ => {}
        }
    }
    // Shortened Claude links carry an opaque query in place of OAuth parameters.
    redirect || (provider == "claude" && url.split_once('?').is_some_and(|(_, q)| {
        !q.is_empty() && q.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn only_a_window_on_a_machine_with_a_screen_gets_the_localhost_callback_sign_in() {
        assert_eq!(login_mode("browser", true, false), "browser", "the desktop window on the hub's own machine");
        assert_eq!(login_mode("browser", false, false), "device", "a phone, a browser tab, a window on another machine");
        assert_eq!(login_mode("browser", true, true), "device", "a hub with no screen");
        assert_eq!(login_mode("browser", false, true), "device");
        for (l, h) in [(true, true), (true, false), (false, true), (false, false)] { assert_eq!(login_mode("device", l, h), "device"); assert_eq!(login_mode("sync", l, h), "sync"); }
    }
}
