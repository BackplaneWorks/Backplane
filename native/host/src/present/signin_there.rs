//! Sign in there: one machine's panel of sign-ins (docs/ALWAYS-ON.md, section 3), drawn from the info `signin.there` (settings/accounts_there.rs) by
//! every client: the desktop in Settings, Machines and in setup, the phones through `machines.page`. A pure function of that info; every press is a
//! `machine-signin*` action that goes to the hub as `machines.page.act {action, value, fields}` (fields `sikeys` and `sicode`).
//!
//! Entry points for other pages (setup's always-on step): `rows(link, info)` for a machine, `open_button(link)` for its button, and the
//! actions in ACTIONS. A value is `<link>\u{1f}<provider>[\u{1f}<key>]`.
use serde_json::{json, Value};

/// Every action this panel's buttons send (all through `machines.page.act`).
/// `secret-save` is a masked box's Send: its value is packed (`@signin\u{1f}<link>\u{1f}<provider>`, `@signin-key\u{1f}...`, `@signin-sync`) and the
/// typed text rides in `fields` of that one request (settings/accounts_there.rs `save`); a client never keeps it as a draft.
pub const ACTIONS: &[&str] = &["machine-signin-open", "machine-signin-close", "machine-signin", "machine-signin-shell", "machine-signin-key", "machine-signin-keymode",
    "machine-signin-stop", "machine-signin-install", "machine-signin-check", "machine-signin-sync", "machine-signin-sync-cancel", "secret-save"];
/// The fields its rows carry: both masked boxes (`secret` and `vault`), typed text the client holds until its Send.
#[allow(dead_code)] // for setup's step (lane F), which draws these rows
pub const FIELDS: &[&str] = &["sikeys", "sicode"];

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value { json!({"label": label, "note": note, "buttons": buttons}) }
fn toned(mut r: Value, tone: &str) -> Value { if !tone.is_empty() { r["tone"] = json!(tone) } r }
/// A masked box: what is typed stays in the client (never a draft, never sent back by the hub) and leaves once, with its Send.
fn masked(name: &str, hint: &str) -> Value { json!({"name": name, "hint": hint, "secret": true, "vault": true, "value": ""}) }
fn val(link: &str, prov: &str) -> String { format!("{link}\u{1f}{prov}") }

/// The panel's info as a value (it is kept as JSON text).
pub fn of(info: &Value) -> Value { info["signin.there"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null) }
/// The button that opens a machine's panel.
pub fn open_button(link: &str) -> Value { btn("Sign in agents", "machine-signin-open", link, false) }

/// What one provider's row says and offers. `p` is the machine's answer for it, `name` the machine's name.
pub fn provider_row(link: &str, name: &str, p: &Value, keymode: bool) -> Value {
    let (id, title) = (s(p, "id"), s(p, "title"));
    let v = val(link, id);
    if s(p, "kind") == "google" { return google_row(&v, name, p) }
    let sess = &p["session"]; let inst = &p["install"];
    if sess["running"] == true {
        let (url, code) = (s(sess, "url"), s(sess, "code"));
        let stop = || vec![btn("Stop", "machine-signin-stop", &v, false)];
        let waiting = || row(&format!("{title}: signing in on {name}"), "Waiting for sign-in instructions. If this takes too long, stop and sign in again.", stop());
        if sess["blocked"] == true || (!url.is_empty() && !crate::settings::signin_remote::provider_link(id, url)) {
            return toned(row(title, "Unrecognized sign-in link. Stop and sign in again.", stop()), "bad")
        }
        if url.is_empty() && matches!(id, "codex" | "claude" | "agy") { return waiting() }
        if id == "codex" && (code.is_empty() || code.len() > 20 || crate::settings::accounts_there::code_in(code) != code) {
            return waiting()
        }
        // A hyphenated word on a paste-based provider's screen is never a device code.
        let code = if matches!(id, "claude" | "agy") { "" } else { code };
        let send = btn(if keymode { "Send the key" } else { "Send" }, "secret-save", &format!("{}\u{1f}{v}", if keymode { "@signin-key" } else { "@signin" }), false);
        // a sign-in with a link is two steps in words: its screen, the terminal keys and the key mode are for the ones with none (a CLI
        // that signs in only in its own terminal)
        if !url.is_empty() {
            let mut b = vec![btn("Open the link", "open-url", url, true), btn("Copy the link", "copy", url, false)];
            if !code.is_empty() {
                b.push(btn("Copy the code", "copy", code, false));
                b.push(btn("Stop", "machine-signin-stop", &v, false));
                let mut r = row(
                    &format!("{title}: signing in on {name}"),
                    &format!("1. Open the link and sign in.\n2. Enter the device code shown below.\nThis updates automatically once you finish in the browser — no code to paste back."),
                    b,
                );
                r["deviceCode"] = json!(code);
                return r
            }
            b.push(send); b.push(btn("Stop", "machine-signin-stop", &v, false));
            let mut r = row(&format!("{title}: signing in on {name}"), "1. Open the link and sign in.\n2. Paste the code the page shows into the box, then Send.", b);
            r["fields"] = json!([masked("sikeys", "The code the page shows")]);
            return r
        }
        // No OAuth link on screen yet (Antigravity's login menu, Grok, Muse, OpenCode, Pi, Oh My Pi, etc.):
        // attach a real interactive terminal directly to the running sign-in PTY on that machine.
        let note = if !s(p, "hint").is_empty() { s(p, "hint").to_string() } else { format!("Complete sign-in in the terminal below on {name}.") };
        let mut r = row(&format!("{title}: signing in on {name}"), &note, vec![
            btn("Open terminal", "machine-signin-term", &v, true),
            btn("Stop", "machine-signin-stop", &v, false),
        ]);
        r["signinTerm"] = json!({
            "link": link,
            "provider": id,
            "key": format!("{link}~{}", crate::settings::accounts_there::key_of(id)),
            "machineName": name,
            "title": title,
        });
        return r
    }
    if s(inst, "state") == "running" { return toned(row(title, &format!("Installing on {name}: {}", s(inst, "note")), vec![]), "warn") }
    let ended = s(sess, "state");
    let after = if ended.starts_with("exited") && ended != "exited 0" { format!(" The last sign-in there ended ({ended}).") } else { String::new() };
    if p["installed"] != true {
        let failed = if s(inst, "state") == "failed" { format!(" The install failed: {}", s(inst, "note")) } else { String::new() };
        let b = if p["installable"] == true { vec![btn("Install there", "machine-signin-install", &v, true)] } else { vec![btn("Open a terminal there", "machine-terminal-open", link, false)] };
        return toned(row(title, &format!("Not installed on {name}.{failed}"), b), if failed.is_empty() { "dim" } else { "bad" })
    }
    let ver = if s(p, "version").is_empty() { String::new() } else { format!(" ({})", s(p, "version")) };
    let start = |label: &str| btn(label, "machine-signin", &v, false);
    match s(p, "signed") {
        "yes" => toned(row(title, &format!("Signed in on {name}{}.{after}", if s(p, "who").is_empty() { String::new() } else { format!(" as {}", s(p, "who")) }), vec![start("Sign in again")]), "ok"),
        "no" => row(title, &format!("Installed on {name}{ver}, not signed in.{after}"), vec![{ let mut b = start("Sign in"); b["on"] = json!(true); b }]),
        _ => row(title, &format!("Installed on {name}{ver}. Sign in to be sure.{after}"), vec![start("Sign in")]),
    }
}

/// Google's row (Gmail and Calendar for that machine's bots): the machine there signs in for itself and keeps its own refresh token. Its link opens
/// here; the browser then goes to an address on this computer, which Backplane sends on by itself when the browser runs beside this hub, and which
/// the person pastes in the box otherwise (a phone, a browser on another machine).
pub fn google_row(v: &str, name: &str, p: &Value) -> Value {
    let title = if s(p, "title").is_empty() { "Google" } else { s(p, "title") };
    let sess = &p["session"];
    if sess["running"] == true {
        let mut b = vec![];
        if !s(sess, "url").is_empty() { b.push(btn("Open the link", "open-url", s(sess, "url"), true)); b.push(btn("Copy the link", "copy", s(sess, "url"), false)) }
        b.push(btn("Send", "secret-save", &format!("@signin\u{1f}{v}"), false));
        b.push(btn("Stop", "machine-signin-stop", v, false));
        let mut r = toned(row(&format!("{title}: signing in on {name}"), "Open the link and allow access. If the page that opens after it does not load, copy its address and send it here.", b), "warn");
        r["fields"] = json!([masked("sikeys", "The address the browser ended on")]);
        return r
    }
    if p["ready"] != true { let mut r = toned(row(title, &format!("Google sign-in is not set up on {name}. {}", s(p, "line")), vec![]), "dim"); r["adv"] = json!(true); return r }
    let failed = sess["lines"].as_array().and_then(|a| a.first()).and_then(Value::as_str).filter(|_| s(sess, "state") == "failed").map(|e| format!(" The last sign-in there did not finish: {e}.")).unwrap_or_default();
    let start = |label: &str, on: bool| btn(label, "machine-signin", v, on);
    if s(p, "who").is_empty() { return row(title, &format!("No Google account on {name} yet (Gmail and Calendar for its bots).{failed}"), vec![start("Sign in", true)]) }
    let tone = if p["expired"] == true { "bad" } else { "ok" };
    toned(row(title, &format!("Signed in on {name} as {}.{failed}", s(p, "who")), vec![start(if p["expired"] == true { "Sign in again" } else { "Add a Google account" }, p["expired"] == true)]), tone)
}

/// The Claude sync token's row: made here, it reaches every linked machine by itself; or the sign-in making it, with its link and the code box.
pub fn sync_row(link: &str, name: &str, local: &Value, there: &Value) -> Value {
    let _ = link;
    let a = &local["attempt"];
    if a["busy"] == true {
        let mut b = vec![]; if !s(a, "url").is_empty() { b.push(btn("Open the link", "open-url", s(a, "url"), true)) }
        if a["paste"] == true { b.push(btn("Send the code", "secret-save", "@signin-sync", false)) }
        b.push(btn("Cancel", "machine-signin-sync-cancel", "", false));
        let note = if s(a, "error").is_empty() { s(a, "text").to_string() } else { format!("{} {}", s(a, "text"), s(a, "error")) };
        let mut r = toned(row("Claude on all your machines", &note, b), "warn");
        if a["paste"] == true { r["fields"] = json!([masked("sicode", "The code the page shows")]) }
        return r
    }
    let mine: Vec<&Value> = local["sync"].as_array().into_iter().flatten().filter(|x| s(x, "state") == "connected").collect();
    let theirs = |id: &str| there["sync"].as_array().into_iter().flatten().find(|x| s(x, "id") == id).map(|x| s(x, "state").to_string());
    if mine.is_empty() {
        let failed = if a["done"] == false && !s(a, "state").is_empty() && s(a, "state") != "cancelled" { format!(" {}", s(a, "text")) } else { String::new() };
        return row("Claude on all your machines", &format!("Recommended: approve Claude once for all linked machines. Choose Claude on {name} below for a separate account.{failed}"), vec![btn("Sign in Claude everywhere", "machine-signin-sync", "", true)])
    }
    let lines: Vec<String> = mine.iter().map(|x| {
        let who = if s(x, "email").is_empty() { s(x, "label").to_string() } else { format!("{} ({})", s(x, "label"), s(x, "email")) };
        match theirs(s(x, "id")).as_deref() { Some("connected") => format!("{who}: in use on {name}"), Some(_) => format!("{who}: on {name}, being checked"), None => format!("{who}: on its way to {name}") }
    }).collect();
    let all = mine.iter().all(|x| theirs(s(x, "id")).as_deref() == Some("connected"));
    toned(row("Claude on all your machines", &lines.join("\n"), vec![]), if all { "ok" } else { "" })
}

/// The panel for machine `link`: nothing when another machine's (or none) is open; else its heading, what went wrong, the sync token and one row a provider.
pub fn rows(link: &str, info: &Value) -> Vec<Value> {
    let p = of(info);
    if s(&p, "link") != link || link.is_empty() { return vec![] }
    let name = if s(&p, "name").is_empty() { "that machine" } else { s(&p, "name") };
    let mut r = vec![row(&format!("Agents on {name}"), &format!("Each agent signs in once on {name}. The sign-in runs there; this computer only shows it."),
        vec![btn("Check again", "machine-signin-open", link, false), btn("Close", "machine-signin-close", link, false)])];
    // a terminal there, for anything a sign-in's own steps do not cover
    if p["data"]["providers"].as_array().is_some_and(|a| a.iter().any(|x| x["installed"] == true && s(x, "kind") != "google")) { if let Some(b) = r[0]["buttons"].as_array_mut() { b.insert(1, btn("Open a terminal there", "machine-terminal-open", link, false)) } }
    if !s(&p, "error").is_empty() { r.push(toned(row("Could not reach it", s(&p, "error"), vec![btn("Try again", "machine-signin-open", link, true)]), "bad")) }
    let data = &p["data"];
    if data["providers"].as_array().is_none() { if s(&p, "error").is_empty() { r.push(toned(row("Asking it", "Checking what is installed there.", vec![]), "dim")) } return r }
    let mut sync = sync_row(link, name, &p["local"], data);
    sync["provider"] = json!("claude"); sync["scope"] = json!("synced");
    sync["phase"] = json!(if !s(&p,"syncError").is_empty() { "failed" } else if sync["tone"] == "ok" { "signed-in" } else if p["local"]["attempt"]["busy"] == true { if s(&p["local"]["attempt"],"url").is_empty() { "signing-in" } else { "oauth" } } else if sync["buttons"].as_array().is_some_and(Vec::is_empty) { "verifying" } else { "installed" });
    if sync["phase"] == "failed" { sync["note"] = p["syncError"].clone(); sync["tone"] = json!("bad"); }
    r.push(sync);
    // Claude is signed in there already: its one sign-in for every machine stays, quiet, and the first agent still to sign in is the lit one
    if data["providers"].as_array().map_or(false, |a| a.iter().any(|x| s(x, "id") == "claude" && x["installed"] == true && s(x, "signed") == "yes")) { if let Some(b) = r.last_mut().and_then(|x| x["buttons"].as_array_mut()) { for b in b { if s(b, "action") == "machine-signin-sync" { b["on"] = json!(false) } } } }
    let keymode = |id: &str| p["keymode"].as_array().map_or(false, |a| a.iter().any(|x| x.as_str() == Some(id)));
    // (Claude's own sign-in there is for a person who wants a separate account there: the sync token above is the one approval otherwise)
    // signed in first, then installed, each in the machine's order; the ones not installed there are one row at the end (one being installed, or
    // whose install failed, keeps a row of its own)
    let ps: Vec<&Value> = data["providers"].as_array().into_iter().flatten().collect();
    let absent = |p: &Value| s(p, "kind") != "google" && p["installed"] != true && p["session"]["running"] != true && !matches!(s(&p["install"], "state"), "running" | "failed");
    let rank = |p: &Value| if s(p, "signed") == "yes" && p["installed"] == true { 0 } else { 1 };
    let offered = r.last().map_or(false, |x| x["buttons"].as_array().map_or(false, |b| b.iter().any(|b| s(b, "action") == "machine-signin-sync")));
    for k in 0..2 { for pv in ps.iter().filter(|p| !absent(p) && rank(p) == k) {
        let mut x = provider_row(link, name, pv, keymode(s(pv, "id")));
        let sess = &pv["session"];
        let phase = if sess["running"] == true {
            if x["tone"] == "bad" { "failed" }
            else if !s(&x,"deviceCode").is_empty() { "device-code" }
            else if x["buttons"].as_array().is_some_and(|bs| bs.iter().any(|b| b["action"] == "open-url")) { "oauth" } else { "signing-in" }
        } else if s(&pv["install"],"state") == "running" { "installing" }
        else if s(&pv["install"],"state") == "failed" || s(sess,"state") == "failed" || (s(sess,"state").starts_with("exited ") && s(sess,"state") != "exited 0") { "failed" }
        else if s(pv,"signed") == "yes" || (s(pv,"kind") == "google" && !s(pv,"who").is_empty() && pv["expired"] != true) { "signed-in" }
        else if s(sess,"state") == "exited 0" && s(pv,"signed") != "no" { "verifying" }
        else if pv["installed"] == true || pv["ready"] == true { "installed" } else { "absent" };
        x["phase"] = json!(phase); x["provider"] = pv["id"].clone(); x["scope"] = json!("machine");
        // (the one sign-in above is the lit way to Claude; its own sign-in there is for a separate account)
        if offered && s(pv, "id") == "claude" { if let Some(b) = x["buttons"].as_array_mut() { for b in b { if s(b, "action") == "machine-signin" { b["on"] = json!(false) } } } }
        r.push(x)
    } }
    for pv in ps.iter().filter(|pv| absent(pv)) {
        let mut x = provider_row(link,name,pv,false);
        x["provider"] = pv["id"].clone(); x["scope"] = json!("machine"); x["phase"] = json!("absent");
        r.push(x);
    }
    // one lit button in the panel: the link of a sign-in that runs, else the first way to sign in that is still to do (the rest stay, quiet)
    let mut lit = r.iter().any(|x| x["buttons"].as_array().map_or(false, |b| b.iter().any(|b| s(b, "action") == "open-url" && b["on"] == true)));
    for x in &mut r { for b in x["buttons"].as_array_mut().into_iter().flatten() {
        if s(b,"action") == "machine-terminal-open" { b["machineName"] = json!(name); }
        if matches!(s(b, "action"), "machine-signin" | "machine-signin-sync" | "machine-signin-install") && b["on"] == true { if lit { b["on"] = json!(false) } lit = true }
    } }
    r
}
/// The open panel's rows, whichever machine it is for (Settings, Machines puts them under the linked machines).
pub fn open_rows(info: &Value) -> Vec<Value> { let p = of(info); rows(s(&p, "link"), info) }
/// Whether the open panel changes by itself now (a sign-in or an install runs there, the sync token's sign-in here): the phones read the page
/// again every 2 s while it does, as the desktop's presenter redraws on the info.
pub fn busy(info: &Value) -> bool { let p = of(info); !s(&p, "link").is_empty() && crate::settings::accounts_there::busy(&p) }

#[cfg(test)]
mod tests {
    use super::*;
    fn info(data: Value, local: Value, error: &str) -> Value { json!({"signin.there": json!({"link":"p1","name":"boat-hub","data":data,"local":local,"error":error}).to_string()}) }
    fn actions(r: &Value) -> Vec<String> { r["buttons"].as_array().unwrap().iter().map(|b| b["action"].as_str().unwrap().to_string()).collect() }
    fn data() -> Value { json!({"providers":[
        {"id":"claude","title":"Claude","installed":true,"version":"2.1.322","signed":"yes","who":"a@b.c","installable":true,"session":null},
        {"id":"codex","title":"Codex","installed":true,"version":"0.167.0","signed":"no","installable":true,"hint":"Open the link","session":{"state":"running","running":true,"url":"https://auth.openai.com/codex/device","code":"ABCD-EFGH","lines":["Enter this code"]}},
        {"id":"agy","title":"Antigravity","installed":true,"signed":"unknown","installable":false,"session":{"state":"exited 1","running":false,"lines":[]}},
        {"id":"grok","title":"Grok","installed":false,"installable":true,"install":{"state":"running","note":"Downloading the installer"}},
        {"id":"muse","title":"Muse","installed":false,"installable":false}],
        "sync":[{"id":"s1","state":"connected"}]}) }

    #[test] fn blocked_cli_links_offer_only_stop_and_do_not_echo_link_or_code() {
        for (id, url) in [
            ("codex", "https://auth.openai.com.evil.example/codex/device"),
            ("codex", "https://auth.openai.com@evil.example/codex/device"),
            ("codex", "https://auth.openai.com/codex/device?next=https://evil.example"),
            ("claude", "https://claude.ai/oauth/authorize?code=secret"),
            ("claude", "https://claude.ai/oauth/authorize?code=true#access_token=secret"),
            ("claude", "https://claude.ai/oauth/authorize?%72edirect_uri=https%3A%2F%2Fevil.example"),
            ("claude", "https://claude.ai/oauth/authorize?redirect_uri=https://platform.claude.com/oauth/code/callback&redirect_uri=https://evil.example"),
            ("agy", "https://accounts.google.com/o/oauth2/auth?redirect_uri=https://antigravity.google.evil.example/oauth-callback"),
            ("agy", "https://accounts.google.com/o/oauth2/auth?redirect_uri=https://antigravity.google/oauth-callback&%69d_token=secret"),
        ] {
            let mut d = data();
            d["providers"][1]["id"] = json!(id);
            d["providers"][1]["session"]["url"] = json!(url);
            let r = &rows("p1", &info(d, json!({}), ""))[3];
            assert_eq!(actions(r), ["machine-signin-stop"]);
            assert_eq!(r["phase"], "failed");
            assert!(r["fields"].is_null() && r["deviceCode"].is_null());
            assert!(!r.to_string().contains("https://") && !r.to_string().contains("ABCD-EFGH"));
        }
    }
}
