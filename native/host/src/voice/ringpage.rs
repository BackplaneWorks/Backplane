//! Settings → Ring (pure; docs/ring.md): the rows every client draws, the desktop through the presenter (`ring.setup` and `ring.notes` as info) and the phones
//! through `ring.page`, from the same values. `setup`: the ring's bot and webhook as the hub has them (`bot`, `hook`, `url`, `token`, `test`), and `home` when
//! another hub owns the ring (the setting `ring.home`, `{url, machine}`, written at a cutover). `notes`: `{q, total, found, notes}`. Buttons: `ring-op`
//! (setup, hear:<id>:<engine>, send:<id>) and `ring-search` go to the hub; `copy`, `share-text`, `open-url` and `link-open` are the client's own.
use serde_json::{json, Value};

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value { json!({"label": label, "note": note, "buttons": buttons}) }

/// Where the ring's webhook lives, as the Pebble app needs it: (the URL, the machine that owns it when it is another, the token).
pub fn target(setup: &Value) -> (String, String, String) {
    let home = &setup["home"];
    if !s(home, "url").is_empty() { return (s(home, "url").to_string(), s(home, "machine").to_string(), s(setup, "token").to_string()) }
    (s(setup, "url").to_string(), String::new(), s(setup, "token").to_string())
}
/// The two things the Pebble app's webhook needs, in one text to copy or share.
pub fn both(url: &str, token: &str) -> String { if token.is_empty() { format!("URL: {url}") } else { format!("URL: {url}\nHeader: Authorization\nValue: Bearer {token}") } }

/// The page. `q`: the search field as typed; `when`: a time as the person reads it; `phone`: the phones also get Share.
pub fn rows(setup: &Value, notes: &Value, busy: &str, q: &str, when: &dyn Fn(u64) -> String, phone: bool) -> Vec<Value> {
    let mut v = vec![];
    let (url, elsewhere, tok) = target(setup);
    if !elsewhere.is_empty() || !s(&setup["home"], "url").is_empty() {
        let m = if elsewhere.is_empty() { "another hub".to_string() } else { elsewhere.clone() };
        let mut b = vec![btn("Copy URL", "copy", &url, false)];
        if !tok.is_empty() { b.push(btn("Copy both", "copy", &both(&url, &tok), true)); if phone { b.push(btn("Share", "share-text", &both(&url, &tok), false)) } }
        v.push(row("Pebble Index ring", &format!("Ring is on {m}. Its recordings, Pebble and the test status are there. In the Pebble app the webhook's URL is {url}; the Authorization header stays as it was."), b));
        return v
    }
    if s(setup, "hook").is_empty() {
        v.push(row("Pebble Index ring", "Makes the Pebble bot and its #ring-requests room.", vec![btn("Set up", "ring-op", "setup", true)]));
    } else {
        let https = if url.starts_with("https://") { "" } else { " This address is plain HTTP; the Pebble app wants HTTPS (tailscale serve)." };
        v.push(row("Pebble Index ring", &format!("In the Pebble app: Index 01 Settings › Webhook › Hold & talk. Paste both, send Both, then Send test event. The phone must be on your tailnet.{https}"),
            { let mut b = vec![btn("Copy URL", "copy", &url, false), btn("Copy header", "copy", &format!("Bearer {tok}"), false), btn("Copy both", "copy", &both(&url, &tok), true)];
              if phone { b.push(btn("Share", "share-text", &both(&url, &tok), false)) } b.push(btn("Set up again", "ring-op", "setup", false)); b }));
        let test = setup["test"].as_u64().unwrap_or(0);
        let mut t = row("Test event", &if test == 0 { "None yet.".to_string() } else { format!("Arrived {}.", when(test)) }, vec![btn("Check again", "ring-search", "keep", false)]);
        if test > 0 { t["tone"] = json!("ok") }
        v.push(t);
    }
    let mut sb = vec![btn("Search", "ring-search", "", true)]; if !s(notes, "q").is_empty() { sb.push(btn("Show all", "ring-search", "clear", false)) }
    let total = notes["total"].as_u64().unwrap_or(0);
    let count = if total == 0 { "No recordings yet.".to_string() } else if s(notes, "q").is_empty() { format!("{total} recording{}, newest 40 shown.", if total == 1 { "" } else { "s" }) } else { format!("{} of {total} have “{}”.", notes["found"].as_u64().unwrap_or(0), s(notes, "q")) };
    v.push(json!({"label": "Recordings", "note": count, "fields": [{"name": "ringq", "hint": "Search what you said", "secret": false, "value": q}], "buttons": sb}));
    for n in notes["notes"].as_array().into_iter().flatten() {
        let id = s(n, "id"); let g = s(n, "gesture"); let said = when(n["said"].as_u64().unwrap_or(0));
        let label = if g.is_empty() { said } else { format!("{said} · {g}") };
        let heard = match (s(n, "model"), n["conf"].as_i64()) { ("", _) => "Not heard".to_string(), ("ring", _) => "The Pebble app's words".to_string(), (m, Some(c)) => format!("Heard by {m}, {c}% sure"), (m, None) => format!("Heard by {m}") };
        let state = match s(n, "state") { "sent" => "given to Pebble", "new" => "waiting to be heard", "heard" => "waiting to go to Pebble", "failed" => "not given to Pebble", x => x };
        let state = if busy == id { "being heard now" } else { state };
        let mut note = format!("{}\n{heard} · {state}", if s(n, "words").is_empty() { "(no words)" } else { s(n, "words") });
        if !s(n, "unsure").is_empty() { note.push_str(&format!("\n{}", s(n, "unsure"))) }
        if !s(n, "error").is_empty() { note.push_str(&format!("\n{}", s(n, "error"))) }
        let mut b = vec![];
        if !s(n, "play").is_empty() { b.push(btn("Play", "open-url", s(n, "play"), false)); b.push(btn("Hear again (local)", "ring-op", &format!("hear:{id}:local"), false)); b.push(btn("Hear again (OpenAI)", "ring-op", &format!("hear:{id}:openai"), false)); }
        if !s(n, "thread").is_empty() { b.push(btn("What happened", "link-open", &format!("backplane://thread/{}", s(n, "thread")), false)) }
        if s(n, "state") != "sent" || n["heard"].as_u64().unwrap_or(0) > 1 { b.push(btn("Send again", "ring-op", &format!("send:{id}"), false)) }
        let mut r = row(&label, &note, b); if s(n, "state") == "failed" { r["tone"] = json!("bad") } v.push(r);
    }
    v
}
/// What a hub does for a press (`ring.page.act` and the desktop's): the request and its params, or None for one that is not the hub's.
pub fn request(action: &str, value: &str, typed_q: &str) -> Option<(&'static str, Value)> {
    match action {
        "ring-op" => { let (op, rest) = value.split_once(':').unwrap_or((value, ""));
            match op { "setup" => Some(("ring.setup", json!({}))),
                "hear" => { let (id, engine) = rest.split_once(':').unwrap_or((rest, "")); Some(("ring.hear", json!({"note": id, "engine": engine}))) }
                "send" => Some(("ring.send", json!({"note": rest}))),
                _ => None } }
        // "keep": the list again as it is (a search with no q keeps the one there is)
        "ring-search" => Some(("ring.search", match value { "keep" => json!({}), "clear" => json!({"q": ""}), _ => json!({"q": typed_q.trim()}) })),
        _ => None,
    }
}
