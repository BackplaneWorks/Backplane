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
    fn labels(r: &[Value]) -> Vec<String> { r.iter().map(|x| x["label"].as_str().unwrap().to_string()).collect() }
    fn actions(r: &Value) -> Vec<String> { r["buttons"].as_array().unwrap().iter().map(|b| b["action"].as_str().unwrap().to_string()).collect() }
    fn data() -> Value { json!({"providers":[
        {"id":"claude","title":"Claude","installed":true,"version":"2.1.322","signed":"yes","who":"a@b.c","installable":true,"session":null},
        {"id":"codex","title":"Codex","installed":true,"version":"0.167.0","signed":"no","installable":true,"hint":"Open the link","session":{"state":"running","running":true,"url":"https://auth.openai.com/codex/device","code":"ABCD-EFGH","lines":["Enter this code"]}},
        {"id":"agy","title":"Antigravity","installed":true,"signed":"unknown","installable":false,"session":{"state":"exited 1","running":false,"lines":[]}},
        {"id":"grok","title":"Grok","installed":false,"installable":true,"install":{"state":"running","note":"Downloading the installer"}},
        {"id":"muse","title":"Muse","installed":false,"installable":false}],
        "sync":[{"id":"s1","state":"connected"}]}) }

    #[test] fn google_there_shows_its_link_a_box_for_the_address_and_who_is_signed_in() {
        let g = |sess: Value, who: &str, expired: bool, ready: bool| json!({"id":"google","kind":"google","title":"Google","installed":true,"ready":ready,"line":"no client yet","signed":if who.is_empty() { "no" } else { "yes" },"who":who,"expired":expired,"session":sess});
        let row_of = |p: Value| { let mut d = data(); d["providers"].as_array_mut().unwrap().push(p); rows("p1", &info(d, json!({}), "")).into_iter().find(|r| r["label"].as_str().unwrap().starts_with("Google")).unwrap() };
        let none = row_of(g(Value::Null, "", false, true));
        assert_eq!((none["label"].as_str().unwrap(), actions(&none)), ("Google", vec!["machine-signin".to_string()])); assert_eq!(none["buttons"][0]["value"], "p1\u{1f}google"); assert_eq!(none["buttons"][0]["on"], false, "one lit button in the panel, and Claude's one sign-in above has it");
        { let mut d = data(); d["providers"] = json!([g(Value::Null, "", false, true)]); let local = json!({"sync":[{"id":"s1","label":"Claude sync 1","state":"connected"}]}); let r = rows("p1", &info(d, local, "")); assert_eq!(r.last().unwrap()["buttons"][0]["on"], true, "alone, it is the lit one"); }
        let run = row_of(g(json!({"state":"running","running":true,"url":"https://accounts.google.com/o/oauth2/v2/auth?state=s","code":"","lines":[]}), "", false, true));
        assert_eq!(run["label"], "Google: signing in on boat-hub"); assert_eq!(actions(&run), ["open-url", "copy", "secret-save", "machine-signin-stop"], "one press opens it; no terminal keys, no key mode");
        assert_eq!(run["buttons"][0]["value"], "https://accounts.google.com/o/oauth2/v2/auth?state=s"); assert_eq!(run["buttons"][2]["value"], "@signin\u{1f}p1\u{1f}google");
        assert_eq!(run["fields"][0]["name"], "sikeys"); assert_eq!(run["fields"][0]["secret"], true);
        let i = { let mut d = data(); d["providers"] = json!([g(json!({"running":true,"url":"https://x"}), "", false, true)]); info(d, json!({}), "") }; assert!(busy(&i), "read again while it waits, so Signed in shows by itself");
        let done = row_of(g(Value::Null, "a@example.org", false, true));
        assert_eq!((done["note"].as_str().unwrap(), done["tone"].as_str().unwrap(), done["buttons"][0]["label"].as_str().unwrap()), ("Signed in on boat-hub as a@example.org.", "ok", "Add a Google account"));
        let old = row_of(g(Value::Null, "a@example.org (sign-in expired)", true, true)); assert_eq!((old["tone"].as_str().unwrap(), old["buttons"][0]["label"].as_str().unwrap()), ("bad", "Sign in again"));
        let failed = row_of(g(json!({"state":"failed","running":false,"lines":["Google was not allowed access"]}), "", false, true)); assert!(failed["note"].as_str().unwrap().ends_with("The last sign-in there did not finish: Google was not allowed access."), "{}", failed["note"]);
        let unset = row_of(g(Value::Null, "", false, false)); assert!(unset["buttons"].as_array().unwrap().is_empty() && unset["note"].as_str().unwrap().starts_with("Google sign-in is not set up on boat-hub. no client yet"), "{unset}");
    }
    #[test] fn only_the_open_machines_panel_is_drawn() {
        let i = info(data(), json!({}), "");
        assert!(rows("p2", &i).is_empty()); assert!(rows("", &json!({})).is_empty());
        let r = rows("p1", &i);
        assert_eq!(labels(&r), ["Agents on boat-hub", "Claude on all your machines", "Claude", "Codex: signing in on boat-hub", "Antigravity", "Grok", "Muse"]);
        let terminal_buttons: Vec<_> = r.iter().flat_map(|x| x["buttons"].as_array().unwrap()).filter(|b| b["action"] == "machine-terminal-open").collect();
        assert_eq!(terminal_buttons.len(), 2);
        assert!(terminal_buttons.iter().all(|b| b["value"] == "p1"));
        let absent = provider_row("p1", "hub-b", &json!({"id":"muse", "installed":false}), false);
        assert_eq!(absent["buttons"][0], btn("Open a terminal there", "machine-terminal-open", "p1", false));
        assert_eq!(open_rows(&i).len(), r.len());
        assert!(r.iter().flat_map(|x| x["buttons"].as_array().unwrap()).all(|b| ACTIONS.contains(&b["action"].as_str().unwrap()) || matches!(b["action"].as_str().unwrap(), "open-url" | "copy" | "machine-terminal-open" | "machine-signin-term")), "every press is the panel's or the client's own");
    }
    #[test] fn each_provider_says_signed_in_sign_in_there_or_not_installed() {
        let r = rows("p1", &info(data(), json!({}), ""));
        assert_eq!((r[2]["note"].as_str().unwrap(), r[2]["tone"].as_str().unwrap()), ("Signed in on boat-hub as a@b.c.", "ok"));
        assert_eq!(r[2]["buttons"][0]["value"], "p1\u{1f}claude");
        assert!(r[4]["note"].as_str().unwrap().contains("Sign in to be sure.") && r[4]["note"].as_str().unwrap().contains("ended (exited 1)"), "{}", r[4]["note"]);
        assert_eq!(actions(&r[4]), ["machine-signin"]); assert_eq!(actions(&r[0]), ["machine-signin-open", "machine-terminal-open", "machine-signin-close"], "a terminal there is on the panel's head");
        assert_eq!(r[5]["note"], "Installing on boat-hub: Downloading the installer");
        assert_eq!((r[6]["note"].as_str().unwrap(), actions(&r[6])), ("Not installed on boat-hub.", vec!["machine-terminal-open".to_string()]), "the ones not installed are one row; no installer of its own: a terminal there");
        let mut d = data(); d["providers"][3]["install"] = json!(null); d["providers"][0]["signed"] = json!("no");
        let r = rows("p1", &info(d, json!({}), "")); assert_eq!(labels(&r)[2..], ["Claude", "Codex: signing in on boat-hub", "Antigravity", "Grok", "Muse"]); assert_eq!(r[5]["phase"], "absent"); assert_eq!(r[6]["provider"], "muse");
        assert_eq!((r[5]["buttons"][0]["label"].as_str(), r[5]["buttons"][0]["value"].as_str(), actions(&r[5])), (Some("Install there"), Some("p1\u{1f}grok"), vec!["machine-signin-install".to_string()]));
        let mut d = data(); d["providers"][3]["install"] = json!({"state":"failed","note":"Could not download"});
        let r = rows("p1", &info(d, json!({}), "")); assert_eq!((actions(&r[5]), r[5]["tone"].as_str().unwrap()), (vec!["machine-signin-install".to_string()], "bad"));
    }
    #[test] fn a_sign_in_running_there_is_two_steps_with_its_link_and_a_box_and_a_terminal_only_one_shows_its_screen() {
        // device-auth (url + code, e.g. Codex): no paste box and no Send button; finishes automatically in the browser
        let r = &rows("p1", &info(data(), json!({}), ""))[3];
        assert_eq!(actions(r), ["open-url", "copy", "copy", "machine-signin-stop"], "device auth has no Send button or terminal keys");
        assert_eq!(r["note"], "1. Open the link and sign in.\n2. Enter the device code shown below.\nThis updates automatically once you finish in the browser — no code to paste back.");
        assert!(r["tone"].is_null(), "a sign-in is not a warning");
        assert!(r["fields"].is_null(), "device auth has no code paste box");
        let mut d = data(); d["providers"][1]["session"] = json!(null);
        let quiet = rows("p1", &info(d, json!({}), ""));
        assert_eq!(quiet.iter().flat_map(|x| x["buttons"].as_array().unwrap()).filter(|b| b["on"] == true).map(|b| b["value"].as_str().unwrap()).collect::<Vec<_>>(), ["p1\u{1f}codex"], "Claude is signed in there: the lit button is the first agent that is not");
        let all = rows("p1", &info(data(), json!({}), ""));
        assert_eq!(all.iter().flat_map(|x| x["buttons"].as_array().unwrap()).filter(|b| b["on"] == true).count(), 1, "the link is the one lit button while a sign-in runs");
        // no code on the screen (e.g. Claude, Antigravity): the page shows one to paste back
        let mut d = data(); d["providers"][1]["session"]["code"] = json!("");
        let pending = &rows("p1", &info(d.clone(), json!({}), ""))[3];
        assert_eq!(actions(pending), ["machine-signin-stop"]);
        assert_eq!(pending["phase"], "signing-in");
        d["providers"][1]["id"] = json!("claude");
        d["providers"][1]["session"]["url"] = json!("https://claude.ai/oauth/authorize?short-link");
        d["providers"][1]["session"]["code"] = json!("ABCD-EFGH");
        let paste = &rows("p1", &info(d, json!({}), ""))[3];
        assert_eq!(paste["phase"], "oauth");
        assert!(paste["deviceCode"].is_null());
        assert_eq!(paste["note"], "1. Open the link and sign in.\n2. Paste the code the page shows into the box, then Send.");
        assert_eq!(actions(paste), ["open-url", "copy", "secret-save", "machine-signin-stop"]);
        assert_eq!(paste["fields"][0], json!({"name":"sikeys","hint":"The code the page shows","secret":true,"vault":true,"value":""}), "masked, held by the client, never a draft");
        assert!(paste["buttons"].as_array().unwrap().iter().any(|b| b["action"] == "secret-save" && b["value"] == "@signin\u{1f}p1\u{1f}claude"));
        // no link: the CLI signs in interactively in an embedded terminal attached to the remote sign-in PTY
        let mut d = data(); d["providers"][1]["session"]["url"] = json!(""); d["providers"][1]["session"]["code"] = json!("");
        for id in ["codex", "agy", "claude"] {
            d["providers"][1]["id"] = json!(id);
            let pending = &rows("p1", &info(d.clone(), json!({}), ""))[3];
            assert_eq!(actions(pending), ["machine-signin-stop"]);
            assert!(pending["signinTerm"].is_null());
        }
        d["providers"][1]["id"] = json!("pi");
        d["providers"][1]["title"] = json!("Pi");
        let i = info(d, json!({}), "");
        let t = rows("p1", &i)[3].clone();
        assert_eq!(t["note"], "Open the link");
        assert_eq!(actions(&t), ["machine-signin-term", "machine-signin-stop"]);
        assert_eq!(t["signinTerm"], json!({"link":"p1","provider":"pi","key":"p1~q:signin-pi","machineName":"boat-hub","title":"Pi"}));
        assert!(t["fields"].is_null(), "interactive terminal sign-in has no fake key box");
    }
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
    #[test] fn the_sync_token_is_made_here_and_said_to_reach_that_machine() {
        let none = sync_row("p1", "boat-hub", &json!({"sync":[]}), &json!({}));
        assert_eq!(actions(&none), ["machine-signin-sync"]);
        let making = sync_row("p1", "boat-hub", &json!({"attempt":{"busy":true,"paste":true,"url":"https://claude.com/x","text":"Open the link and sign in."}}), &json!({}));
        assert_eq!(actions(&making), ["open-url", "secret-save", "machine-signin-sync-cancel"]); assert_eq!((making["fields"][0]["name"].as_str(), making["fields"][0]["vault"].as_bool()), (Some("sicode"), Some(true)));
        let local = json!({"sync":[{"id":"s1","label":"Claude sync 1","email":"a@b.c","state":"connected"}]});
        let going = sync_row("p1", "boat-hub", &local, &json!({"sync":[]})); assert_eq!(going["note"], "Claude sync 1 (a@b.c): on its way to boat-hub");
        let there = sync_row("p1", "boat-hub", &local, &json!({"sync":[{"id":"s1","state":"connected"}]}));
        assert_eq!((there["note"].as_str().unwrap(), there["tone"].as_str().unwrap()), ("Claude sync 1 (a@b.c): in use on boat-hub", "ok"));
    }
    #[test] fn busy_only_while_the_open_panel_runs_something() {
        assert!(busy(&info(data(), json!({}), "")), "Codex signs in there");
        let mut d = data(); d["providers"][1]["session"]["running"] = json!(false); d["providers"][3]["install"] = json!(null);
        assert!(!busy(&info(d, json!({}), ""))); assert!(!busy(&json!({})));
    }
    #[test] fn a_machine_that_cannot_be_reached_says_so_and_offers_to_try_again() {
        let r = rows("p1", &info(Value::Null, json!({}), "that machine is away"));
        assert_eq!(labels(&r), ["Agents on boat-hub", "Could not reach it"]); assert_eq!(r[1]["tone"], "bad");
        let r = rows("p1", &info(Value::Null, json!({}), "")); assert_eq!(labels(&r), ["Agents on boat-hub", "Asking it"]);
    }
}
