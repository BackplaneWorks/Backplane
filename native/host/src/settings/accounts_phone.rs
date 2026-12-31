//! The phones' account screens (data/1 `accounts.page`, `account.view`, `account.act`; docs/PHONE-DATA.md): the hub's accounts snapshot (accounts_io.rs) turned into the rows
//! and words a phone draws. The phone holds no rule: which state reads how, which buttons an account offers, what a sign-in step asks of the person, all come from here.
//! Every account the hub keeps is a named login of Claude or Codex; the other providers sign in on the hub's machine and have no accounts here.
use serde_json::{json, Value};

pub const PROVIDERS: &[&str] = &["claude", "codex"];
/// The groups of the page: Claude's CLI logins, Claude's sync tokens (accounts_sync.rs), Codex's. `claude-sync` is what a phone adds a sync account with.
pub const GROUPS: &[&str] = &["claude", "claude-sync", "codex"];
fn group_of(p: &Value) -> &'static str { if s(p, "kind") == super::accounts_io::SYNC { "claude-sync" } else if s(p, "provider") == "codex" { "codex" } else { "claude" } }
fn group_title(g: &str) -> &'static str { match g { "claude-sync" => "Claude (sync)", "codex" => "Codex", _ => "Claude" } }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
pub fn title(provider: &str) -> &'static str { super::accounts_hub::provider_title(provider) }

/// State.line: the word for a profile's state, and its tone (ok, warn, bad, dim).
pub fn state_line(state: &str) -> (&'static str, &'static str) {
    match state {
        "connected" => ("connected", "ok"),
        "expired" => ("sign-in expired", "bad"),
        "connecting" => ("signing in", "warn"),
        "unchecked" => ("not checked yet", "dim"),
        _ => ("not signed in", "dim"),
    }
}
/// Window.name: "5h", "7d", "7d opus", or the provider's own name.
pub fn window_name(w: &Value) -> String {
    // the provider's own name for a window ("Fable weekly"), as the desktop shows it (screens/accounts.rs `window_name`)
    let l = s(w, "label"); if !l.is_empty() { return l.to_string() }
    match s(w, "scope") {
        x if x.starts_with("seven_day_") => format!("7d {}", x["seven_day_".len()..].replace('_', " ")),
        x if x.starts_with("five_hour_") => format!("5h {}", x["five_hour_".len()..].replace('_', " ")),
        "five_hour" => "5h".into(), "seven_day" => "7d".into(), "seven_day_opus" => "7d opus".into(), "seven_day_sonnet" => "7d sonnet".into(),
        _ => match w["window_minutes"].as_f64().map(|m| m as u64) { Some(300) => "5h".into(), Some(10080) => "7d".into(), Some(m) if m > 0 && m % 1440 == 0 => format!("{}d", m / 1440), Some(m) if m > 0 && m % 60 == 0 => format!("{}h", m / 60), _ => s(w, "name").to_string() },
    }
}
/// Allowance.lines: one line a window ("5h  42% used, resets 15:40"), or why there are none.
pub fn limit_lines(p: &Value, zone: &str, now: u64) -> Vec<String> {
    let a = &p["allowance"];
    if a.is_null() { return vec![] }
    let ws = a["windows"].as_array().cloned().unwrap_or_default();
    // a reading's refusal says something only of a working login: an expired or signing-in one has its state line
    if ws.is_empty() { let r = s(a, "reason"); return if r.is_empty() || s(p, "state") != "connected" { vec![] } else { vec![r.to_string()] } }
    let old = if s(a, "state") == "stale" { " (last reading)" } else { "" };
    ws.iter().filter_map(|w| {
        if expired_window(w, now) { return None }
        let used = w["used_percent"].as_f64()?;
        let reset = w["resets_at"].as_f64().map(|r| r as u64).filter(|r| *r > now).map(|r| format!(", resets {}", crate::agents::rules::when(zone, r, now))).unwrap_or_default();
        Some(format!("{}  {}% used{reset}{old}", window_name(w), used.round() as u64))
    }).collect()
}
// An unknown reset is different from a window whose reset has passed.
fn expired_window(w: &Value, now: u64) -> bool {
    w["resets_at"].as_f64().is_some_and(|t| t > 0. && t <= now as f64)
}
/// A window's share used, 0..=100: `used_percent`, else `used_permille` (as the desktop reads it, screens/accounts.rs `window_line`).
fn used_of(w: &Value) -> Option<f64> { w["used_percent"].as_f64().or_else(|| w["used_permille"].as_f64().map(|p| p / 10.0)).filter(|u| (0.0..=100.0).contains(u)) }
/// Allowance.bars: one bar a window, for a phone to draw: `name` ("5h"), `used` 0..=100, `text` ("42% used · resets 15:40"), `tone` (bad when held or 90% and up,
/// warn from 75%, dim for a last reading, else ok), and `window`, its name in the usage history (usage_history.rs). A held account's bars are all bad: it is out whatever a window says.
pub fn bars(allowance: &Value, held: bool, zone: &str, now: u64) -> Vec<Value> {
    let stale = s(allowance, "state") == "stale";
    allowance["windows"].as_array().into_iter().flatten().filter_map(|w| {
        if expired_window(w, now) { return None }
        let used = used_of(w)?;
        let reset = w["resets_at"].as_f64().map(|r| r as u64).filter(|r| *r > now).map(|r| format!(" · resets {}", crate::agents::rules::when(zone, r, now))).unwrap_or_default();
        let tone = if held || used >= 90.0 { "bad" } else if stale { "dim" } else if used >= 75.0 { "warn" } else { "ok" };
        Some(json!({"name":window_name(w),"window":super::usage_history::window_key(w),"used":(used * 10.0).round() / 10.0,"resets_at":w["resets_at"].as_f64().map(|r| r as u64).filter(|r| *r > now),"text":format!("{}% used{reset}{}", used.round() as u64, if stale { " (last reading)" } else { "" }),"tone":tone}))
    }).collect()
}
/// The hub's own sign-ins (each provider's CLI login, holds key "" for Claude's), each when its CLI login was detected (or has a reading) and no added account is
/// that same login: its status and usage as a row of its own, which opens nothing (it has no account page). Claude's reading is `default_allowance`, Codex's `default_allowance_codex`.
pub fn own(snap: &Value, zone: &str, now: u64) -> Vec<Value> {
    PROVIDERS.iter().filter_map(|pv| {
        let d = &snap["default_login"][*pv];
        let al = if *pv == "claude" { &snap["default_allowance"] } else { &snap["default_allowance_codex"] };
        let twin = snap["profiles"].as_array().map_or(false, |a| a.iter().any(|p| s(p, "provider") == *pv && p["sameAsDefault"] == true));
        let has_windows = !al["windows"].as_array().map_or(true, |w| w.is_empty());
        if twin || (s(d, "state").is_empty() && !has_windows) { return None }
        // the holds of the CLI's own login are Claude's (key ""); Codex's own login is not held by the hub
        let hold = if *pv == "claude" { s(&snap["holds"][""], "text") } else { "" };
        let held = !hold.is_empty();
        let (state, line, tone) = match s(d, "state") {
            "known" => ("connected", "connected", "ok"),
            "" if has_windows => ("connected", "connected", "ok"),
            "signed-out" => ("disconnected", "signed out", "dim"),
            _ => { let r = s(d, "reason"); ("unchecked", if r.is_empty() { "not checked yet" } else { r }, "dim") }
        };
        let p = json!({"allowance":al,"state":state});
        let mut limits = limit_lines(&p, zone, now);
        if limits.is_empty() && tone == "ok" { limits.push("no usage reading yet".into()) }
        Some(json!({"id":"","provider":pv,"label":if *pv == "claude" { "This hub's Claude sign-in" } else { "This hub's Codex sign-in" },"email":s(d, "email"),
            "state":state,"line":line,"tone":tone,"limits":limits.join(" · "),"hold":hold,"bars":bars(al, held, zone, now),"hist":super::usage_history::hist_key(pv, &if s(d, "email").is_empty() { format!("cli:{pv}") } else { s(d, "email").to_lowercase() }, s(d, "org")),"out":held,"open":false}))
    }).collect()
}
/// One account in the list.
pub fn row(p: &Value, holds: &Value, zone: &str, now: u64) -> Value {
    let id = s(p, "id"); let (line, tone) = state_line(s(p, "state"));
    let line = if s(p, "kind") == super::accounts_io::SYNC && s(p, "state") == "connected" { "connected, sync token" } else { line };
    let line = if s(p, "kind") == super::accounts_io::GATEWAY && s(p, "state") == "connected" { "connected, API gateway" } else { line };
    // the hub's own CLI login under another name: one account, said so (its usage and holds count once)
    let line = if p["sameAsDefault"] == true && s(p, "state") == "connected" { "connected, the same account as the hub's own sign-in" } else { line };
    json!({"id":id,"provider":s(p, "provider"),"label":s(p, "label"),"email":s(&p["identity"], "email"),"state":s(p, "state"),"line":line,"tone":tone,
        "limits":limit_lines(p, zone, now).join(" · "),"hold":s(&holds[id], "text"),"bars":bars(&p["allowance"], holds[id]["text"].is_string(), zone, now),"hist":super::accounts_people::hist_of(p),"out":holds[id]["text"].is_string(),"open":true})
}
/// Page: every provider with accounts here, in order, with its accounts as they were saved.
pub fn page(snap: &Value, zone: &str, now: u64) -> Value {
    let profiles = snap["profiles"].as_array().cloned().unwrap_or_default();
    let providers: Vec<Value> = GROUPS.iter().map(|g| json!({"provider":g,"title":group_title(g),"add":if *g == "claude-sync" { "Add a Claude sync token".to_string() } else { format!("Add a {} account", group_title(g)) },
        "accounts":profiles.iter().filter(|p| group_of(p) == *g).map(|p| row(p, &snap["holds"], zone, now)).collect::<Vec<_>>()})).collect();
    json!({"providers":providers,"own":own(snap, zone, now),"people":super::accounts_people::people(snap, zone, now),"error":s(snap, "error"),"note":"Accounts sign in on the hub. Other agents use the hub machine's own sign-in."})
}
/// The newest sign-in attempt of a profile.
fn attempt<'a>(snap: &'a Value, id: &str) -> Option<&'a Value> { snap["attempts"].as_array()?.iter().filter(|a| s(a, "profile") == id).last() }
/// While the login is checked (the attempt's `checking`): nothing is asked of the person. The desktop's page says the same (gpui screens/accounts.rs).
const CHECKING: &str = "The sign-in went through. The account is being checked now; on a slow computer this can take a minute.";
/// Attempt.step: what a sign-in in progress (or just over) shows and asks. `paste`: Claude's sign-in page shows a code the person pastes back here; Codex's device sign-in
/// takes the code shown here on its own page and the hub hears when it is done. `busy`: the phone asks again until it is not.
pub fn signin(a: &Value, provider: &str) -> Value {
    let st = s(a, "state"); let claude = provider != "codex"; let checking = a["checking"] == true;
    let text = match st {
        "starting" | "waiting" if checking => CHECKING.to_string(),
        "starting" => "Starting the sign-in on the hub.".to_string(),
        "waiting" if claude => "Open the link and sign in. The page then shows a code: copy it and paste it here.".to_string(),
        "waiting" => "Open the link, sign in, and enter this code there.".to_string(),
        "done" => "Signed in.".to_string(),
        "expired" => "The sign-in took too long. Start it again.".to_string(),
        "cancelled" => "Sign-in cancelled.".to_string(),
        _ => { let m = s(a, "message"); if m.is_empty() { "The sign-in did not finish. Start it again.".to_string() } else { m.to_string() } }
    };
    let waiting = st == "waiting" && !checking;
    json!({"attempt":s(a, "id"),"state":st,"url":if waiting { s(a, "url") } else { "" },"code":if waiting && !claude { s(a, "userCode") } else { "" },"paste":waiting && claude,
        "text":text,"error":if waiting { s(a, "message") } else { "" },"busy":matches!(st, "starting" | "waiting"),"done":st == "done"})
}
/// View: one account, its sign-in if one was started, and the buttons it offers now.
pub fn view(snap: &Value, id: &str, zone: &str, now: u64) -> Option<Value> {
    let p = snap["profiles"].as_array()?.iter().find(|p| s(p, "id") == id)?;
    let (state, provider) = (s(p, "state"), s(p, "provider"));
    let (line, tone) = state_line(state);
    let sg = attempt(snap, id).map(|a| signin(a, provider));
    let busy = sg.as_ref().map_or(false, |x| x["busy"] == true);
    let outdated = super::accounts_people::outdated(snap, p);
    let act = |label: &str, action: &str, danger: bool| json!({"label":label,"action":action,"danger":danger});
    let actions: Vec<Value> = if busy { vec![act("Cancel sign-in", "cancel", false)] } else {
        let sync = s(p, "kind") == super::accounts_io::SYNC;
        // a gateway has no sign-in on the phone (its key is given on the desktop): it is checked or removed
        if s(p, "kind") == super::accounts_io::GATEWAY { return Some(gateway_view(snap, p, id, zone, now)) }
        let mut v = vec![if sync { act(if state == "disconnected" { "Make the sync token" } else { "Renew the sync token" }, "signin", false) } else { match state { "connected" => act("Sign in again", "signin", false), "expired" => act("Sign in again", "signin", false), _ => act("Sign in", "signin", false) } }];
        if outdated { v.insert(0, act("Use for new threads", "default", false)) }
        if matches!(state, "connected" | "expired" | "unchecked") { v.push(act("Check now", "check", false)) }
        v.push(act("Remove", "remove", true)); v
    };
    let msg = s(p, "message");
    let ends = p["tokenExpiresAt"].as_u64().unwrap_or(0);
    let mut limits = limit_lines(p, zone, now);
    if s(p, "kind") == super::accounts_io::SYNC && ends > 0 { limits.insert(0, if ends > now { format!("Sync token ends {}", crate::agents::rules::when(zone, ends, now)) } else { "Sync token ended".to_string() }) }
    Some(json!({"id":id,"provider":provider,"title":if s(p, "kind") == super::accounts_io::SYNC { "Claude (sync)" } else { title(provider) },"label":s(p, "label"),"email":s(&p["identity"], "email"),"plan":s(&p["identity"], "plan"),"state":state,"line":line,"tone":tone,
        "message":if msg == super::accounts_io::EXPIRED_SHORT { "" } else if msg.is_empty() && outdated { super::accounts_people::OUTDATED } else { msg },"limits":limits,"hold":s(&snap["holds"][id], "text"),"bars":bars(&p["allowance"], snap["holds"][id]["text"].is_string(), zone, now),"signin":sg,"actions":actions,
        "remove":format!("Remove {}? Threads on it stop and must choose another account.", s(p, "label"))}))
}
/// View of a gateway account: what it is and where it sends requests, no usage bars (the gateway bills per request), and Check now and Remove.
fn gateway_view(snap: &Value, p: &Value, id: &str, _zone: &str, _now: u64) -> Value {
    let state = s(p, "state"); let (line, tone) = state_line(state);
    let line = if state == "connected" { "connected, API gateway" } else { line };
    let provider = match s(p, "provider") { "" => "claude", pv => pv };
    let title = if provider == "codex" { "Codex (gateway)" } else { "Claude (gateway)" };
    let act = |label: &str, action: &str, danger: bool| json!({"label":label,"action":action,"danger":danger});
    json!({"id":id,"provider":provider,"title":title,"label":s(p, "label"),"email":"","plan":"","state":state,"line":line,"tone":tone,"message":if state == "connected" { "" } else { s(p, "message") },
        "limits":[super::accounts_people::gateway_note(&json!({"state":"connected","baseUrl":p["baseUrl"],"catalog":p["catalog"]}))],"hold":s(&snap["holds"][id], "text"),"bars":[],"signin":Value::Null,
        "actions":[act("Check now", "check", false), act("Remove", "remove", true)],"remove":format!("Remove {}? Threads on it stop and must choose another account.", s(p, "label"))})
}
/// The label a new sync account gets when the person gives none: "Claude sync 1" for the first.
pub fn new_sync_label(snap: &Value, given: &str) -> String {
    let g = super::accounts_io::label(given); if !g.is_empty() { return g }
    let n = snap["profiles"].as_array().map_or(0, |a| a.iter().filter(|p| s(p, "kind") == super::accounts_io::SYNC).count());
    format!("Claude sync {}", n + 1)
}
/// The label a new account gets when the person gives none: "Claude 2" for the second.
pub fn new_label(snap: &Value, provider: &str, given: &str) -> String {
    let g = super::accounts_io::label(given); if !g.is_empty() { return g }
    let n = snap["profiles"].as_array().map_or(0, |a| a.iter().filter(|p| s(p, "provider") == provider).count());
    format!("{} {}", title(provider), n + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn codex_cli_without_quota_keeps_its_own_status_on_remote_clients() {
        let reason = "Codex uses a custom provider that does not require OpenAI sign-in";
        let snap = json!({
            "profiles":[{"id":"b","provider":"codex","label":"Work","state":"connected","epoch":1,"identity":{"email":"work@example.com"}}],
            "default_login":{"codex":{"state":"unknown","reason":reason}},
            "holds":{}, "error":""
        });
        let p = page(&snap, "", 0);
        let row = &p["own"][0];
        assert_eq!((row["provider"].as_str(), row["state"].as_str(), row["line"].as_str(), row["tone"].as_str()), (Some("codex"), Some("unchecked"), Some(reason), Some("dim")));
        assert_eq!((row["email"].as_str(), row["limits"].as_str(), row["open"].as_bool()), (Some(""), Some(""), Some(false)));
        assert_eq!(row["bars"], json!([]));
        assert!(p["people"].as_array().unwrap().iter().any(|e| e["key"] == "cli:codex"));
        // empty reason falls back cleanly; empty/null default_login without windows stays absent; unrecognized states stay unchecked
        let empty = own(&json!({"profiles":[],"default_login":{"codex":{"state":"unknown"},"claude":{}}}), "", 0);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0]["line"], "not checked yet");
        let unexpected = own(&json!({"profiles":[],"default_login":{"codex":{"state":"unexpected","reason":"weird"}}}), "", 0);
        assert_eq!((unexpected[0]["state"].as_str(), unexpected[0]["line"].as_str(), unexpected[0]["tone"].as_str()), (Some("unchecked"), Some("weird"), Some("dim")));
        let windows_only = own(&json!({"profiles":[],"default_login":{},"default_allowance_codex":{"state":"ok","windows":[{"scope":"five_hour","used_percent":20.0}]}}), "", 0);
        assert_eq!((windows_only.len(), windows_only[0]["state"].as_str(), windows_only[0]["tone"].as_str()), (1, Some("connected"), Some("ok")));
        assert!(own(&json!({"profiles":[],"default_login":{}}), "", 0).is_empty());
        // an added account matching the CLI login deduplicates own
        let same = json!({
            "profiles":[{"id":"b","provider":"codex","label":"Work","state":"connected","sameAsDefault":true,"identity":{"email":"work@example.com"}}],
            "default_login":{"codex":{"state":"known","email":"work@example.com"}}
        });
        assert!(own(&same, "", 0).is_empty());
    }
}

