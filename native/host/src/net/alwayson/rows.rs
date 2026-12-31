//! The always-on rows, a pure function of the info `alwayson` (mod.rs `Shared::view`): setup's step 4 (present/onboard_alwayson.rs) and Settings,
//! Machines draw the same ones. Row shape: `{label, note, buttons:[{label, action, value, on}], fields?, tone?}`. Presses are `alwayson-*` (to the
//! hub as `alwayson.act`), `secret-save` (the client puts the key straight into the vault, as on the API keys page), `machine-*` (Settings,
//! Machines' own: sign in there is lane G's `machine-signin-open`, the move is `alwayson-move` (the uberbot made first when there is none, then `home.move`)), and the clients' own `open-url` and `copy`.
use serde_json::{json, Value};

fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value { json!({"label": label, "note": note, "buttons": buttons}) }
fn tone(mut r: Value, t: &str) -> Value { r["tone"] = json!(t); r }
fn field(name: &str, hint: &str, value: &str) -> Value { json!({"name": name, "hint": hint, "secret": false, "value": value}) }
/// The masked box: the client sends it with `secret.set` (name, purpose) and the value never reaches a draft or a log.
fn vault_box(name: &str, purpose: &str, hint: &str) -> (Value, Value) {
    (json!({"name": "sval", "hint": hint, "secret": true, "vault": true, "value": ""}), btn("Save", "secret-save", &format!("{name}\u{1f}{purpose}\u{1f}"), true))
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn hours(h: f64) -> String { let n = h.round() as i64; if n >= 1000 { format!("{},{:03}", n / 1000, n % 1000) } else if h < 10.0 { format!("{h:.1}") } else { n.to_string() } }
fn day(iso: &str) -> &str { iso.get(..10).unwrap_or(iso) }

/// The view from the info line ("" or broken: nothing known yet).
pub fn view_of(info: &Value) -> Value { info["alwayson"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null) }

/// Sub-step 1, the account: the account's line, or the ways to connect it.
pub fn account_rows(v: &Value) -> Vec<Value> {
    let a = &v["account"];
    let mut r = vec![];
    if !s(v, "unused_key").is_empty() { r.push(tone(row("Unused hosting key", s(v, "unused_key"), vec![]), "warn")) }
    if a.is_object() && !s(a, "email").is_empty() {
        let plan = if s(a, "plan").is_empty() { String::new() } else { format!("{} plan. ", s(a, "plan")) };
        let left = if a["hours"].as_f64().unwrap_or(0.0) > 0.0 { format!("{} of {} plan hours left until {}.", hours(a["hours_left"].as_f64().unwrap_or(0.0)), hours(a["hours"].as_f64().unwrap_or(0.0)), day(s(a, "period_end"))) } else { String::new() };
        r.push(row(&format!("Hosting account: {}", s(a, "email")), &format!("{plan}{left} The hosting provider bills this account; Backplane does not.\nForget removes only the key from this computer: a Cloud VM keeps running and costing."), vec![btn("Forget", "alwayson-forget", "", false)]));
        if a["can_start"] == false { r.push(tone(row("The hosting provider will not start a Cloud VM now", s(a, "blocked"), vec![btn("Open the provider's dashboard", "open-url", "https://boat.dev/dashboard?tab=billing", false)]), "warn")) }
        let lacks: Vec<&str> = a["missing"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !lacks.is_empty() {
            let what = if lacks.contains(&"sandbox.create") { "This key cannot make a Cloud VM" } else { "This key cannot run an always-on Cloud VM" };
            r.push(tone(row(what, &format!("It lacks {}. Make a key with the command below, or on the provider's dashboard, API Keys, with these actions: {}. Then Forget this one and paste the new key.", lacks.join(", "), super::boat::ACTIONS.join(", ")),
                vec![btn("Copy the command", "copy", &super::boat::key_command(), true), btn("Forget this key", "alwayson-forget", "", false)]), "bad"));
        } else if a["actions"].as_array().map_or(false, |x| x.iter().any(|v| v == "*")) && v["login_err"].as_str().map_or(true, str::is_empty) && a["session"] != true {
            r.push(tone(row("This key can do everything on your account", "The always-on Cloud VM needs less. A key with only what it needs is safer: make one with the command below, then Forget this one and paste the new key.",
                vec![btn("Copy the command", "copy", &super::boat::key_command(), false)]), "warn"));
        }
        return r
    }
    if v["key"] == true && v["account_err"].as_str().map_or(true, str::is_empty) { r.push(row("Hosting account", "Reading your account.", vec![])); return r }
    if let Some(e) = v["account_err"].as_str().filter(|e| !e.is_empty()) { r.push(tone(row("Hosting account", e, vec![btn("Try again", "alwayson-account", "", false), btn("Forget the key", "alwayson-forget", "", false)]), "bad")) }
    let l = &v["login"];
    if l.is_object() && !s(l, "url").is_empty() {
        r.push(row("Finish signing in to the hosting provider", &format!("Open the page and sign in{}. This page carries on by itself.", if s(l, "code").is_empty() { String::new() } else { format!("; the page shows the code {}", s(l, "code")) }),
            vec![btn("Open the sign-in page", "open-url", s(l, "url"), true), btn("Cancel", "alwayson-login-cancel", "", false)]));
    } else {
        r.push(row("Connect a hosting account", "Sign in to your hosting provider or paste an API key below.",
            vec![btn("Sign in with GitHub", "alwayson-login", "github", true), btn("Sign in with Google", "alwayson-login", "google", false)]));
    }
    if let Some(e) = v["login_err"].as_str().filter(|e| !e.is_empty()) { r.push(tone(row("Hosting sign-in", e, vec![]), "warn")) }
    let (f, b) = vault_box(super::boat::KEY, "Hosting account for the always-on Cloud VM", "Hosting API key");
    let mut k = row("Or paste an API key", "For a key you made yourself: it needs only the actions the copied command names. It is kept in this computer's vault.",
        vec![b, btn("Copy the command that makes one", "copy", &super::boat::key_command(), false), btn("Open the provider's dashboard", "open-url", "https://boat.dev/dashboard?tab=api-keys", false)]);
    k["adv"] = json!(true);
    k["fields"] = json!([f]);
    r.push(k);
    r
}

/// Sub-step 2, before it is made: sizes with their cost, the memory it needs, dictation there, how it is reached, Make it.
pub fn make_rows(v: &Value) -> Vec<Value> {
    let mut r = vec![];
    for z in v["sizes"].as_array().into_iter().flatten() {
        let on = z["picked"] == true;
        let mut x = row(s(z, "line").split(':').next().unwrap_or(""), s(z, "line").split_once(": ").map_or("", |p| p.1), vec![btn(if on { "Chosen" } else { "Choose" }, "alwayson-size", s(z, "id"), on)]);
        if z["fits"] == false { x["note"] = json!(format!("{} Too small for what it would run.", s(&x, "note"))); x["tone"] = json!("warn") }
        r.push(x);
    }
    r.push(row("Memory", s(v, "need"), vec![]));
    let d = v["dictation"] != false;
    r.push(row("Hear dictation there", "Installs local dictation on the Cloud VM, so phones and the ring are heard there. About 0.5 GB to download, and 0.7 to 1.2 GB of memory while it listens.",
        vec![btn("On", "alwayson-dictation", "on", d), btn("Off", "alwayson-dictation", "off", !d)]));
    if v["network"] == "tailnet" {
        r.push(row("Reached over your tailnet", "This computer is on Tailscale: the Cloud VM joins your tailnet, so only your devices reach it.", vec![btn("Use a public address instead", "alwayson-network", "public", false)]));
        if v["ts_key"] != true {
            let (f, b) = vault_box(super::TS_KEY, "Tailscale auth key for the always-on Cloud VM", "Tailscale auth key, tskey-auth-...");
            let mut k = row("Tailscale auth key", "Make one in Tailscale's admin console, Settings, Keys: not reusable, pre-approved. It is sent to the Cloud VM once and deleted there.", vec![b, btn("Open Tailscale", "open-url", "https://login.tailscale.com/admin/settings/keys", false)]);
            k["fields"] = json!([f]);
            r.push(k);
        }
    } else {
        r.push(row("Reached at a public address", "A fixed https address from the hosting provider. Anyone can reach it, so everything but pairing and hooks needs this computer's or a paired device's credential.",
            vec![if v["tailnet"] == true { btn("Use my tailnet", "alwayson-network", "tailnet", false) } else { Value::Null }].into_iter().filter(|b| !b.is_null()).collect()));
    }
    let lacks = v["account"]["missing"].as_array().map_or(false, |m| !m.is_empty());
    let ready = v["account"]["email"].as_str().map_or(false, |e| !e.is_empty()) && (v["network"] != "tailnet" || v["ts_key"] == true) && !lacks;
    let why = if lacks { "This key cannot make and run the Cloud VM: see above." } else if v["network"] == "tailnet" && v["ts_key"] != true { "Paste the Tailscale auth key first." } else { "Connect a hosting account first." };
    r.push(row("Make it", if ready { "Takes about five minutes. You can leave this page; it carries on." } else { why }, if ready { vec![btn("Make it", "alwayson-make", "", true)] } else { vec![] }));
    r
}

/// The run: one row with its steps, and where it failed with Try again and Delete it.
pub fn progress_rows(v: &Value) -> Vec<Value> {
    let steps = v["steps"].as_array().cloned().unwrap_or_default();
    if steps.is_empty() { return vec![] }
    let mark = |st: &str| match st { "done" => "✓", "run" => "…", "fail" => "✗", "skip" => "-", _ => "·" };
    let line = steps.iter().map(|x| format!("{} {}", mark(s(x, "state")), s(x, "label"))).collect::<Vec<_>>().join("   ");
    let failed = steps.iter().find(|x| x["state"] == "fail");
    let running = v["running"] == true;
    let title = if running { "Making your always-on Cloud VM" } else if failed.is_some() { "Your always-on Cloud VM is not finished" } else { "Your always-on Cloud VM is ready" };
    let mut r = vec![row(title, &line, vec![])];
    if let Some(f) = failed {
        let mut b = vec![btn("Try again", "alwayson-retry", "", true)];
        if !s(&v["boat"], "id").is_empty() { b.push(btn(if v["busy"] == "delete" { "Delete it: press again" } else { "Delete it" }, "alwayson-delete", "", false)) }
        r.push(tone(row(&format!("Failed at {}", s(f, "label")), s(f, "note"), b), "bad"));
        if v["busy"] == "delete" { r.push(row("Delete it", &delete_note(v), vec![btn("Cancel", "alwayson-cancel", "", false)])) }
    } else if let Some(x) = steps.iter().find(|x| x["state"] == "run") { if !s(x, "note").is_empty() { r[0]["note"] = json!(format!("{line}\n{}", s(x, "note"))) } }
    r
}
fn delete_note(v: &Value) -> String {
    format!("Deletes the Cloud VM {} and everything on it: its hub's home, and the bots and threads there. Its link to this computer goes too, and the hosting provider stops billing for it.", s(&v["boat"], "id"))
}

/// Sub-steps 3 and 4 once a machine is linked: sign it in to the agents (present/signin_there.rs: its button opens that machine's panel),
/// move the uberbot there (`home.move`, net/homemove.rs).
/// The move's state comes from the view (`move`: the home move's info, `move_err`: why a press was refused) on its row.
pub fn after_rows_with(link: &str, name: &str, v: &Value) -> Vec<Value> {
    if link.is_empty() { return vec![] }
    let mv = &v["move"];
    let mut m = row(&format!("Move Uberbot to {name}"), &format!("Moves to {name}: your always-on assistant, bots, routines, reminders and phone alerts. With no Uberbot yet, it is made first.\nStays on this computer: your projects, KiCad, repos and hardware.\nYou can move it back at any time."),
        vec![btn(&format!("Move Uberbot to {name}"), "alwayson-move", link, false)]);
    m["step"] = json!("todo");
    match (s(mv, "state"), s(v, "move_err")) {
        (_, e) if !e.is_empty() => { m["note"] = json!(format!("The move did not start: {e}")); m["tone"] = json!("bad"); }
        ("failed", _) => {
            m["note"] = json!(format!("The move failed{}: {}", if s(mv, "step").is_empty() { String::new() } else { format!(" at {}", s(mv, "step")) }, if s(mv, "note").is_empty() { "no reason was given" } else { s(mv, "note") }));
            m["tone"] = json!("bad");
            if mv["replace_needed"] == true && (s(mv, "link").is_empty() || s(mv, "link") == link) {
                m["buttons"] = json!([btn(&format!("Replace and move to {name}"), "alwayson-move-replace", link, true)]);
            }
        }
        ("moving", _) => { m["note"] = json!(format!("Moving to {name}: {}", if s(mv, "step").is_empty() { "starting" } else { s(mv, "step") })); m["buttons"] = json!([]); }
        ("done", _) => { m["note"] = json!(format!("Uberbot runs on {name} now.")); m["buttons"] = json!([]); m["step"] = json!("done"); m["tone"] = json!("ok"); }
        _ => {}
    }
    // the check's warnings (net/homemove.rs): providers of other bots not signed in there yet; the move does not wait for them
    if let Some(w) = crate::net::homemove::warn_note(mv) { let n = s(&m, "note").to_string(); m["note"] = json!(if n.is_empty() { w } else { format!("{n} {w}") }); if s(&m, "tone").is_empty() { m["tone"] = json!("warn"); } }
    let mut a = row(&format!("Sign in your agents on {name}"), &format!("{name} signs in to Claude, Codex and the others on its own. Account files never travel."), vec![crate::present::signin_there::open_button(link)]);
    a["step"] = json!("todo");
    vec![a, m]
}

/// Step 4's "An always-on Boat": the account, then making it (or its progress), then the two sub-steps after it.
pub fn boat_rows(v: &Value) -> Vec<Value> {
    let mut r = account_rows(v);
    let b = &v["boat"];
    let made = b["made"] == true;
    let prog = progress_rows(v);
    if !prog.is_empty() { r.extend(prog) } else if !made && v["account"]["email"].as_str().map_or(false, |e| !e.is_empty()) { r.extend(make_rows(v)) }
    if made { r.extend(status_rows(v, crate::hub::now_ms() / 1000)) }
    r.extend(after_rows_with(s(b, "link"), s(b, "name"), v));
    r
}

/// Settings, Machines: the always-on Boat's status, build, cost this month and plan hours, Resize, Restart, Delete (two presses).
pub fn status_rows(v: &Value, now_s: u64) -> Vec<Value> {
    let b = &v["boat"]; if s(b, "id").is_empty() { return vec![] }
    let st = &v["status"]; let c = &v["cost"]; let a = &v["account"];
    let state = match (s(st, "hub"), s(st, "state")) { ("up", _) => "Running".to_string(), ("down", "archived") => "Stopped".into(), ("down", "") => "Not answering".into(), ("down", x) => format!("Not answering, the provider says {x}"), _ => "Checking".into() };
    let size = if s(st, "size").is_empty() { s(b, "size") } else { s(st, "size") };
    let mut note = format!("{state} · {} · {}", size, if s(b, "network") == "tailnet" { "on your tailnet" } else { "public address" });
    if !s(b, "build").is_empty() { note.push_str(&format!(" · build {}", s(b, "build"))) }
    if let Some(d) = c["dollars"].as_f64() { note.push_str(&format!(" · ${d:.2} this month, {} h", hours(c["hours"].as_f64().unwrap_or(0.0)))) }
    if a["hours"].as_f64().unwrap_or(0.0) > 0.0 { note.push_str(&format!(" · {} plan hours left", hours(a["hours_left"].as_f64().unwrap_or(0.0)))) }
    if !s(b, "url").is_empty() { note.push_str(&format!(" · {}", s(b, "url"))) }
    let armed = v["busy"] == "delete";
    let mut r = vec![row(&format!("Always-on: {}", if s(b, "name").is_empty() { s(b, "id") } else { s(b, "name") }), &note,
        vec![btn("Restart", "alwayson-restart", "", false), btn(if armed { "Delete it: press again" } else { "Delete" }, "alwayson-delete", "", armed)])];
    // bp-hub, made by hand before this existed: shown, never driven from here (scripts/boat-hub.sh)
    if b["adopted"] == true { r[0]["buttons"] = json!([]); r[0]["note"] = json!(format!("{} · made by hand: scripts/boat-hub.sh runs it", s(&r[0], "note"))); return r }
    let down = v["down_since"].as_u64().unwrap_or(0);
    if down > 0 && now_s >= down + 900 { r[0]["tone"] = json!("bad"); r[0]["note"] = json!(format!("{note} · down for {} min", (now_s - down) / 60)) }
    if armed { r.push(row("Delete it", &delete_note(v), vec![btn("Cancel", "alwayson-cancel", "", false)])) }
    let busy = s(v, "busy");
    if let Some(to) = busy.strip_prefix("resize:") { r.push(row("Resizing", &format!("Stopping it and starting it again as {to}. The hub there is away for a minute or two."), vec![])) }
    else {
        let cur = size;
        let chips: Vec<Value> = super::sizes::SIZES.iter().map(|z| btn(z.label, "alwayson-resize", z.id, z.id == cur)).collect();
        r.push(row("Resize", "Stops the Cloud VM and starts it again on the new size; its disk stays.", chips));
    }
    if !s(v, "note").is_empty() { r.push(row("", s(v, "note"), vec![])) }
    r
}

/// Step 4's "Another machine of yours": install there, pair by address and code (or pick a linked machine), and what it is.
/// `fname`: the field name a logical field is drawn with (setup keeps `obaon*` drafts, Settings `aon*`); `draft` what was typed.
pub fn other_rows(picked: &Value, linked: &Value, fname: &dyn Fn(&str) -> String, draft: &dyn Fn(&str) -> String) -> Vec<Value> {
    let mut r = vec![row("Install Backplane there", &format!("On that machine: {}. Then open Settings, Machines, Make a code.", super::other::INSTALL), vec![btn("Copy", "copy", super::other::INSTALL, false)])];
    let mut p = row("Pair with it", "Its address and the code it shows. You approve the request on that machine.", vec![btn("Pair", "alwayson-other-pair", "", true)]);
    p["fields"] = json!([field(&fname("addr"), "https://host:3787", &draft("addr")), field(&fname("code"), "Code", &draft("code"))]);
    r.push(p);
    let chosen = s(picked, "link");
    for l in linked.as_array().into_iter().flatten().filter(|l| s(l, "state") == "paired") {
        let on = s(l, "id") == chosen;
        let note = if !on { format!("{} · linked", s(l, "url")) } else if picked["server"] == true { "Always-on: it runs as a server.".into() } else if picked["asked"] == false { "It did not answer: it runs while that machine is on.".into() } else { "It runs while that machine is on.".into() };
        let note = if on { format!("{note}\n{STAYS}") } else { note };
        r.push(row(s(l, "name"), &note, vec![btn(if on { "Chosen" } else { "Use this one" }, "alwayson-other-pick", s(l, "id"), on)]));
    }
    if !chosen.is_empty() { r.extend(after_rows_with(chosen, s(picked, "name"), &Value::Null)) }
    r
}

/// The choice and the switch are only words about a machine: neither moves the assistant.
const STAYS: &str = "Uberbot stays where it runs until you move it.";
/// This machine's own switch: it stays on (other machines then call it always-on).
pub fn stays_on_row(on: bool, systemd: bool) -> Value {
    if systemd { return row("This machine stays on", "Hub runs as a system service; other machines can use it as always-on.", vec![]) }
    row("This machine stays on", &format!("Mark this computer as always-on so other machines can use it.\n{STAYS}"), vec![btn("On", "alwayson-other-stayson", "on", on), btn("Off", "alwayson-other-stayson", "off", !on)])
}

/// Settings, Machines, "Your machines": the always-on Cloud VM this computer made (or is making): its progress, then how it is and what it
/// costs, with Restart, Resize and Delete. Its sign-in and the uberbot's move are the machine's own set-up list (net/machinespage.rs).
pub fn cloud_rows(v: &Value) -> Vec<Value> {
    if !v.is_object() { return vec![] }
    let mut r = progress_rows(v);
    if v["boat"]["made"] == true { r.extend(status_rows(v, crate::hub::now_ms() / 1000)) }
    r
}
/// Settings, Machines, "Add a machine": a new always-on Cloud VM: what it is for, the hosting account, then its size and Make it.
pub fn new_cloud_rows(v: &Value) -> Vec<Value> {
    if !v.is_object() { return vec![] }
    let mut r = vec![row("New always-on Cloud VM", "Always-on cloud machine managed by Backplane on your hosting account.", vec![])];
    r.extend(account_rows(v));
    if v["account"]["email"].as_str().map_or(false, |e| !e.is_empty()) { r.extend(make_rows(v)) }
    r
}

