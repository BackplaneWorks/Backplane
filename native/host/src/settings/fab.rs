//! The project card:
//! `fab.look {thread}` answers `{thread, intent, goal, parts, boards, label, estimate_problems, error, estimates, board_files, board_default, order, lead_days, estimate_warnings}`
//! for the thread's folder, and `fab.intent {thread, text}` writes `.backplane/intent.md` and answers the same card. The clients draw the goal,
//! and the header's Buy it from it (the session's `fab.*` info keys are kept from this reply by the policy).
//!
//! No ordering, upload or payment happens here (those are settings/order.rs). The only network call is the optional "from $X" estimate (and a health check for a card with a KiCad
//! project's board and no fab file yet) to the order server, `curl` in a 0600 config as the JS hub does; it is skipped when Ordering or `order.estimates` is off, on a
//! copy of a log, and on a test hub (stand-in agents, no BACKPLANE_ORDER_SERVER), where the address is a dead local one.
use crate::{api::{Caller, Fut, RpcHandler}, files::kicad, hub::Hub};
use serde_json::{json, Map, Value};
use std::{io::Write, path::{Path, PathBuf}, sync::Arc}; use crate::plat::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

pub const DEFAULT_SERVER: &str = "https://2.29.106.88";
/// What the person is told when the server cannot be reached at all (curl's 000), not curl's own words.
pub const UNREACHABLE: &str = "the order server is not reachable: check this machine's internet connection, then Retry";

/// Intent.text: a line that is not blank and not a heading.
fn text_line(l: &str) -> bool { !l.trim().is_empty() && !l.trim().starts_with('#') }
/// Intent.goal: the first text line under "# Goal", else the first text line at all.
pub fn goal(text: &str) -> String {
    let mut after = false;
    for l in text.split('\n') {
        if after && text_line(l) { return l.trim().to_string() }
        after = after || l.trim().to_lowercase().starts_with("# goal");
    }
    text.split('\n').find(|l| text_line(l)).map(|l| l.trim().to_string()).unwrap_or_default()
}

/// Od.find: `*.fab.json` up to five folders down, not under extra/ or mfg/, no hidden folder, no node_modules or target, sorted bytewise, 40 at most.
pub fn find_fab(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
            let Ok(ft) = e.file_type() else { continue };
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if name.starts_with('.') { continue } // -not -path '*/.*': a hidden file or folder anywhere in the path
            if ft.is_dir() { if depth < 5 && name != "node_modules" && name != "target" && p != "extra" && p != "mfg" && !crate::plat::tcc_protected_dir(&e.path()) { walk(&e.path(), &p, depth + 1, out) } }
            else if name.ends_with(".fab.json") && !p.starts_with("extra/") && !p.starts_with("mfg/") { out.push(p) }
        }
    }
    let mut v = vec![]; walk(root, "", 1, &mut v); v.sort(); v.truncate(40); v
}

/// Order.part.validation
fn validation(path: &str, o: &Value) -> String {
    if o.get("kind").and_then(Value::as_str).unwrap_or("").trim().is_empty() { format!("{path}: missing kind") }
    else if o.get("features").map_or(true, Value::is_null) { format!("{path}: missing measured features") } else { String::new() }
}
/// A part made for SendCutSend (its `sendcutsend` block, written by the bundled sendcutsend skill): what Backplane's catalog has no equivalent for,
/// and a part or flat pattern changed since the skill measured it (its features, and so the estimate, are of the older file). `root`: the project, to hash the files.
fn scs_validation(path: &str, o: &Value, root: Option<&Path>) -> String {
    let Some(s) = o.get("sendcutsend") else { return String::new() };
    if s["sku"].as_str().map_or(true, |x| x.trim().is_empty()) { return format!("{path}: its sendcutsend block names no material (sku)") }
    let mut v: Vec<String> = vec![];
    let un: Vec<&str> = s["unmapped"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if !un.is_empty() { v.push(format!("{path}: Backplane's catalog has no equivalent for SendCutSend's {}", un.join(", "))) }
    if let Some(root) = root {
        let dir = Path::new(path).parent().unwrap_or(Path::new(""));
        for (key, file) in [("source_sha256", &o["source"]), ("flat_sha256", &s["flat"])] {
            let (Some(want), Some(f)) = (s["dfm"][key].as_str(), file.as_str()) else { continue };
            let rel = dir.join(f);
            if rel.is_absolute() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) { v.push(format!("{path}: {f} is outside the project")); continue }
            match crate::plat::read_file(root.join(&rel)) {
                Ok(b) => { use sha2::Digest; if hex::encode(sha2::Sha256::digest(&b)) != want { v.push(format!("{path}: {f} changed since its SendCutSend check: run the sendcutsend skill's fab again")) } }
                Err(_) => v.push(format!("{path}: {f} is missing")),
            }
        }
    }
    v.join("; ")
}
fn bad_part(path: &str, why: &str) -> Value { json!({"name":path,"kind":"","path":path,"validation":format!("{path}: {why}")}) }
/// Order.parts: a fab file's part, none for one marked "order": false; a file that is not an object is a part with its problem.
#[cfg(test)]
pub fn parts(files: &[(String, String)]) -> Vec<Value> { parts_in(files, None) }
/// The same, with the project folder to check a SendCutSend part's files against its fab file.
pub fn parts_in(files: &[(String, String)], root: Option<&Path>) -> Vec<Value> {
    let mut out = vec![];
    for (path, text) in files {
        match serde_json::from_str::<Value>(text) {
            Err(_) => out.push(bad_part(path, "could not read fab JSON")),
            Ok(o) if !o.is_object() => out.push(bad_part(path, "invalid fab JSON: expected an object")),
            Ok(o) => {
                if o.get("order").and_then(Value::as_bool) == Some(false) { continue }
                out.push(json!({"name": o.get("name").and_then(Value::as_str).unwrap_or(path), "kind": o.get("kind").and_then(Value::as_str).unwrap_or(""), "qty": o.get("qty").cloned().unwrap_or(json!(1)),
                    "options": o.get("options").cloned().unwrap_or(Value::Null), "features": o.get("features").cloned().unwrap_or(Value::Null), "path": path, "validation": join(&validation(path, &o), &scs_validation(path, &o, root))}));
            }
        }
    }
    out
}

/// The finish KiCad says for a fab file's board: its `source` board's stackup (from the fab file's folder), else the project's board's.
pub fn board_finish(cwd: &Path, part: &Value, project_pcb: &str) -> Option<&'static str> {
    let path = part["path"].as_str().unwrap_or("");
    let fab: Value = crate::plat::read_text(cwd.join(path)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let src = fab["source"].as_str().filter(|s| s.ends_with(".kicad_pcb") && crate::settings::order::safe(s));
    let dir = Path::new(path).parent().map(Path::to_path_buf).unwrap_or_default();
    src.and_then(|s| crate::fab::finish::of_pcb(&cwd.join(&dir).join(s))).or_else(|| (!project_pcb.is_empty()).then(|| crate::fab::finish::of_pcb(Path::new(project_pcb))).flatten())
}
fn join(a: &str, b: &str) -> String { if a.is_empty() { b.into() } else if b.is_empty() { a.into() } else { format!("{a}; {b}") } }
fn problem(p: &Value, why: &str) -> String {
    format!("No estimate for {} ({}){}", p["name"].as_str().filter(|s| !s.is_empty()).or(p["path"].as_str()).unwrap_or("part"), p["path"].as_str().unwrap_or("fab file"), if why.is_empty() { String::new() } else { format!(": {why}") })
}
fn row(p: &Value, r: &Value) -> String {
    let name: String = p["name"].as_str().unwrap_or("").chars().take(64).collect();
    let probs: Vec<String> = r["problems"].as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    if name == r["name"].as_str().unwrap_or("") && p["kind"] == r["kind"] && r["from"].is_number() && probs.is_empty() { String::new() } else { problem(p, &probs.join("; ")) }
}
/// Estimate.problems: every part must come back priced, or the sum is not the project's price.
fn problems(ps: &[Value], rs: &[Value]) -> String {
    let mut s = String::new();
    for (i, p) in ps.iter().enumerate() { s = join(&s, &match rs.get(i) { Some(r) => row(p, r), None => problem(p, "not returned by the estimate service") }); }
    if rs.len() > ps.len() { s = join(&s, "Unexpected estimate parts") }
    s
}
/// Estimate.note
pub fn note(ps: &[Value], est: &Value, on: bool) -> String {
    let v = ps.iter().fold(String::new(), |a, p| join(&a, p["validation"].as_str().unwrap_or("")));
    let rs = est["parts"].as_array().cloned().unwrap_or_default();
    join(&v, &if on && est["error"].as_str().unwrap_or("").is_empty() { problems(ps, &rs) } else { String::new() })
}
/// Estimate.label then Estimate.snapshot: a cached number is shown as the last estimate.
pub fn label(est_label: &str, note: &str) -> String { let l = if note.is_empty() { est_label.to_string() } else { "estimate incomplete".into() }; if l.starts_with("from ") { format!("last estimate: {l}") } else { l } }

/// The card (Od.card).
pub fn card(thread: &str, intent: &str, ps: &[Value], boards: usize, est: &Value, on: bool, board_files: &[String], board_default: &str, order: &str) -> Value {
    let n = note(ps, est, on);
    let rows: Vec<Value> = ps.iter().map(|p| json!({"name":p["name"].as_str().unwrap_or(""),"kind":p["kind"].as_str().unwrap_or(""),"path":p["path"].as_str().unwrap_or("")})).collect();
    let (lead, warns) = if on && est["error"].as_str().unwrap_or("").is_empty() { estimate_extras(&est["parts"]) } else { (0, String::new()) };
    json!({"thread":thread,"intent":intent,"goal":goal(intent),"parts":rows,"boards":boards,"label":label(est["label"].as_str().unwrap_or(""), &n),"estimate_problems":n,
        "error":est["error"].as_str().unwrap_or(""),"estimates":on,"board_files":board_files,"board_default":board_default,"order":order,"lead_days":lead,"estimate_warnings":warns})
}
/// What `/v1/estimate` says per part beyond its price: the longest `lead_days` (0 when none) and the parts' `warnings`, each once, joined with "; ".
fn estimate_extras(parts: &Value) -> (u64, String) {
    let mut warns: Vec<String> = vec![]; let mut lead = 0;
    for p in parts.as_array().into_iter().flatten() {
        lead = lead.max(p["lead_days"].as_u64().unwrap_or(0));
        for w in p["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|w| !w.is_empty()) { if !warns.iter().any(|x| x == w) { warns.push(w.to_string()) } }
    }
    (lead, warns.join("; "))
}
/// `/v1/health`'s answer as the card's: a server whose price models are not loaded (`pricing: false`) cannot estimate, whatever else it says.
fn health_got(code: &str, body: &str) -> Value {
    let h = est_got(code, body);
    if h["pricing"] == json!(false) { json!({"error":"pricing is not available right now", "http":"503"}) } else { h }
}

/// Od.ids: only a thread id's characters (letters, digits, dashes).
fn ids_ok(x: &str) -> bool { !x.is_empty() && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') }
/// Od.order: the newest order file (`<home>/orders/q_*.json`, newest first) that names one of the buy threads and is paid, placed, shipped or delivered: its status.
pub fn order_status(orders: &Path, ids: &[String]) -> String {
    let ids: Vec<&String> = ids.iter().filter(|i| ids_ok(i)).collect();
    if ids.is_empty() { return String::new() }
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(orders).map(|r| r.flatten().filter(|e| { let n = e.file_name().to_string_lossy().to_string(); n.starts_with("q_") && n.ends_with(".json") })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect()).unwrap_or_default();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, f) in files {
        let Ok(t) = std::fs::read_to_string(&f) else { continue };
        if !ids.iter().any(|i| t.contains(&format!("\"thread\":\"{i}\""))) { continue }
        let paid = ["paid", "placed", "shipped", "delivered"].iter().any(|s| t.contains(&format!("\"status\":\"{s}\"")));
        if paid { return serde_json::from_str::<Value>(&t).ok().and_then(|v| v["status"].as_str().map(str::to_string)).unwrap_or_default() }
    }
    String::new()
}

// ---- the order server (estimates only) ----

/// The host (with its port) of an order-server URL that may be used: https anywhere, http only on loopback; no userinfo, query, fragment, spaces or quotes. None otherwise.
pub(crate) fn server_host(url: &str) -> Option<String> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") { (true, r) } else { (false, url.strip_prefix("http://")?) };
    if url.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\\' | '\'' | '`' | ';')) { return None }
    let (auth, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    if auth.is_empty() || auth.contains('@') || path.contains(['?', '#']) || auth.contains(['?', '#']) { return None }
    let (host, port) = if let Some(b) = auth.strip_prefix('[') { let (h, p) = b.split_once(']')?; (format!("[{h}]"), p) } else { match auth.find(':') { Some(i) => (auth[..i].to_string(), &auth[i..]), None => (auth.to_string(), "") } };
    if host.is_empty() || host == "[]" || !(port.is_empty() || (port.len() > 1 && port.starts_with(':') && port[1..].bytes().all(|b| b.is_ascii_digit()))) { return None }
    if host.starts_with('[') { if !host[1..host.len() - 1].bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.') { return None } }
    else if !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') { return None }
    if !https && !matches!(host.to_ascii_lowercase().as_str(), "127.0.0.1" | "[::1]" | "localhost") { return None }
    Some(format!("{host}{port}"))
}
/// The order server to use: the setting (or the default), or "" when the setting is not a usable address (nothing is then sent anywhere).
pub(crate) fn server_of(setting: &str) -> String {
    let s = setting.trim(); let s = if s.is_empty() { DEFAULT_SERVER } else { s };
    let env = std::env::var("BACKPLANE_ORDER_SERVER").unwrap_or_default();
    let chosen = if s == DEFAULT_SERVER && !env.is_empty() { env }
    // a test hub (stand-in agents) with no address of its own never reaches the real server
    else if s == DEFAULT_SERVER && std::env::var_os("BACKPLANE_AGENTS").is_some() { "http://127.0.0.1:9".into() } else { s.to_string() };
    let chosen = chosen.trim_end_matches('/').to_string();
    if server_host(&chosen).is_some() { chosen } else { String::new() }
}
/// curl's scheme limits for a request to `server`: https only, except http to loopback; redirects only to https, and none followed at all.
pub(crate) fn order_proto(server: &str) -> [&'static str; 6] {
    ["--proto", if server.starts_with("http://") { "=http,https" } else { "=https" }, "--proto-redir", "=https", "--max-redirs", "0"]
}
/// What the person reads of where files go: the host, and a flag when it is not the built-in one.
pub(crate) fn server_label(server: &str) -> String {
    match server_host(server) {
        None => "NO VALID ADDRESS: nothing can be sent".into(),
        Some(h) if server_host(DEFAULT_SERVER).as_deref() == Some(h.as_str()) => h,
        Some(h) => format!("{h}, NOT Backplane's built-in server: send only if you set this address yourself"),
    }
}
pub(crate) fn version_header() -> String { format!("X-Backplane-Version: {}", crate::build_version::VERSION) }
pub(crate) fn install_id(home: &Path) -> String {
    let dir = home.join("secrets"); let f = dir.join("install-id");
    if let Ok(t) = std::fs::read_to_string(&f) { if t.trim().len() >= 16 { return t.trim().to_string() } }
    let mut b = [0u8; 12]; let _ = crate::plat::fs::random(&mut b);
    let id = hex::encode(b);
    let _ = std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&dir);
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&f).and_then(|mut h| h.write_all(id.as_bytes())); id
}
/// Od.est.got: the server's answer as the card's fields, or why there is none.
pub(crate) fn est_got(code: &str, body: &str) -> Value {
    if code.starts_with('2') { return serde_json::from_str(body).unwrap_or(Value::Null) }
    let said = serde_json::from_str::<Value>(body).ok().and_then(|v| v["error"].as_str().map(str::to_string));
    json!({"error": if code == "000" { UNREACHABLE.to_string() } else { said.unwrap_or_else(|| format!("the order server said {code}")) }, "http": code})
}
/// An answer that says only that the server is busy or away (unreachable, 429, 5xx behind nginx during a restart): the thing asked about is not lost, so ask again.
pub(crate) fn transient(a: &Value) -> bool {
    let c = a["http"].as_str().unwrap_or("");
    c == "000" || c == "429" || c.starts_with('5')
}
/// One request through a curl config in the secrets folder (the URL, headers and body never on a command line). (status code, body)
pub(crate) fn curl(home: &Path, url: &str, headers: &[String], body: Option<&str>) -> (String, String) {
    let dir = home.join("secrets");
    if std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&dir).is_err() { return ("000".into(), String::new()) }
    // unique per call: two requests in one home (a watch and a status ask) must never share a config/out file, whatever the clock says
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nonce = format!("{:x}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let (cfg, out, data) = (dir.join(format!("o-{nonce}.curl")), dir.join(format!("o-{nonce}.out")), dir.join(format!("o-{nonce}.json")));
    let w = |p: &Path, t: &str| std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p).and_then(|mut f| f.write_all(t.as_bytes()));
    let mut c = super::webhook::curl_config(url, headers, &data.to_string_lossy(), &out.to_string_lossy());
    if body.is_none() { c = c.lines().filter(|l| !l.starts_with("data-binary")).collect::<Vec<_>>().join("\n") + "\n" }
    let r = (|| -> Option<(String, String)> {
        w(&data, body.unwrap_or("")).ok()?; w(&cfg, &c).ok()?;
        let o = crate::proc::std_cmd(crate::proc::Kind::Net, "curl").args(["-sS", "--max-time", "20"]).args(order_proto(url)).args(["-K"]).arg(&cfg).output().ok()?;
        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
        let code: String = s.chars().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect();
        Some((if code.len() == 3 { code } else { "000".into() }, std::fs::read_to_string(&out).unwrap_or_default()))
    })();
    for p in [&cfg, &out, &data] { let _ = std::fs::remove_file(p); }
    r.unwrap_or(("000".into(), String::new()))
}

/// Everything a card needs of the hub (Buy.look's options).
pub struct Opts { pub estimates: bool, pub server: String, pub buy_threads: Vec<String> }
pub async fn opts(hub: &Arc<Hub>, thread: &str) -> Opts {
    const EXACT: [&str; 6] = [
        "order.enabled",
        "telemetry.share",
        "telemetry.usage.asked",
        "onboard.usage",
        "order.estimates",
        "order.server",
    ];
    let (project, snap) = {
        let m = hub.model().await;
        let project = m.threads.get(thread).map(|t| t.project.clone()).unwrap_or_default();
        let snap = m.settings_snapshot(&["buy."], &EXACT);
        (project, snap)
    };
    let resolved = snap.resolve_seqs();
    let mut exact_pairs: Vec<(String, u32)> = Vec::with_capacity(EXACT.len());
    for &k in &EXACT {
        if let Some(&s) = resolved.get(k).filter(|&&s| s > 0) {
            exact_pairs.push((k.to_string(), s));
        }
    }
    let exact_vals: std::collections::HashMap<String, String> = if exact_pairs.is_empty() {
        std::collections::HashMap::new()
    } else {
        let vals = hub.settings_by_key_seqs(&exact_pairs);
        exact_pairs.into_iter().map(|(k, _)| k).zip(vals).collect()
    };
    let g = |k: &str| exact_vals.get(k).map(String::as_str).unwrap_or("");
    let on = g("order.enabled") != "off";
    let tel_off = crate::settings::telemetry::off(g("telemetry.share"), g("telemetry.usage.asked"), g("onboard.usage"));
    // telemetry off: nothing goes to the order server unasked (no estimate, no health check)
    let est_raw = g("order.estimates");
    let est = on && !tel_off && (if est_raw.is_empty() { "on" } else { est_raw }) != "off";
    let server = server_of(g("order.server"));
    // the project's buy threads (their ids), so the card can say what of it was ordered
    let buy_ids: Vec<String> = resolved.into_keys().filter_map(|k| k.strip_prefix("buy.").map(str::to_string)).collect();
    let ids: Vec<String> = if buy_ids.is_empty() {
        Vec::new()
    } else {
        let m = hub.model().await;
        let mut v: Vec<String> = buy_ids.into_iter().filter(|id| m.threads.get(id).map_or(false, |t| t.project == project)).collect();
        v.sort();
        v
    };
    Opts { estimates: est, server, buy_threads: ids }
}

/// The project home's card (`fab.look {project}`): the same card for the project's own folder (its goal, the parts its fab files name, its boards), marked with
/// its `project`. The home shows no price and no Buy it, so the order server is never asked. A removed or unknown project answers the empty card.
pub async fn look_project(hub: &Arc<Hub>, project: &str) -> Value {
    let root = { let m = hub.model().await; m.projects.get(project).filter(|p| !p.removed).map(|p| std::path::PathBuf::from(&p.root)) };
    let home = hub.cfg.home.clone();
    let r2 = root.clone();
    let mut c = tokio::task::spawn_blocking(prof_carry!(move || look_kept(&home, r2.as_deref(), "", false, "", &[]))).await.unwrap_or_else(|_| card("", "", &[], 0, &Value::Null, false, &[], "", ""));
    c["project"] = json!(project);
    // commits the remote lacks, with the page's Push (#1171: the hub pushes on its own only when `git.auto_push` is on)
    if let Some(r) = root.as_deref().and_then(|r| r.to_str()) {
        let up = {
            prof!("fab.unpushed");
            crate::files::kicad::canonical::unpushed(r).await
        };
        if let Some((n, up)) = up { if n > 0 { c["unpushed"] = json!({"count": n, "upstream": up}); } }
    }
    // Buy it on the project's page: what the header of the thread it buys from offers (present/ready.rs `page_button`), from that thread's own card
    let src = crate::statehost::policies().and_then(|q| q.with_state(|st| crate::present::ready::page_source(st, project))).flatten();
    if let Some(th) = src {
        let tc = look(hub, &th).await;
        // what the last estimate said beyond a price (the thread's card asked for it; this one never asks the order server)
        if tc["lead_days"].as_u64().unwrap_or(0) > 0 { c["lead_days"] = tc["lead_days"].clone(); }
        if !tc["estimate_warnings"].as_str().unwrap_or("").is_empty() { c["estimate_warnings"] = tc["estimate_warnings"].clone(); }
        if let Some(b) = crate::statehost::policies().and_then(|q| q.with_state(|st| crate::present::ready::page_button(st, &th, &tc))).flatten() { c["buy"] = b; }
    }
    c
}

/// Od.look: the card for a thread's folder (no folder: the empty card).
pub async fn look(hub: &Arc<Hub>, thread: &str) -> Value {
    let o = opts(hub, thread).await;
    let cwd = crate::files::root_of(hub, thread).await;
    let home = hub.cfg.home.clone();
    let (th, buy, est_on, server) = (thread.to_string(), o.buy_threads.clone(), o.estimates, o.server.clone());
    tokio::task::spawn_blocking(prof_carry!(move || look_kept(&home, cwd.as_deref(), &th, est_on, &server, &buy))).await.unwrap_or_else(|_| card(thread, "", &[], 0, &Value::Null, true, &[], "", ""))
}
pub fn look_in(home: &Path, cwd: Option<&Path>, thread: &str, est_on: bool, server: &str, buy: &[String]) -> Value {
    prof!("fab.look_in");
    let Some(cwd) = cwd else { return card(thread, "", &[], 0, &Value::Null, est_on, &[], "", "") };
    let intent = crate::plat::read_text(cwd.join(".backplane/intent.md")).unwrap_or_default();
    let files: Vec<(String, String)> = find_fab(cwd).into_iter().map(|p| { let t = crate::plat::read_text(cwd.join(&p)).unwrap_or_default(); (p, t) }).collect();
    let ps = parts_in(&files, Some(cwd));
    // the boards are read where `boards.list` reads them (files/misc.rs): a hardware project's main checkout, never the thread's code worktree,
    // which holds none. Both answers set the same `fab.boards` info, so a card read in the worktree emptied the viewer's Boards menu each time
    // the thread moved (a turn's end asks the card again), and the picker was gone until the viewer was opened again (it asks `boards.list`)
    let droot = kicad::canonical::design_root(&cwd.to_string_lossy());
    let all = kicad::boards::find(Path::new(&droot));
    let kf = kicad::project::read(&droot);
    let bd = kicad::boards::default_board(&droot, &kf.pcb);
    let boards = kicad::boards::pick(&all, &bd);
    let order = order_status(&home.join("orders"), buy);
    let net = est_on && !crate::copy::on();
    let own = kicad::boards::own(&all); // only these are something to order; `boards` is what the viewer's picker offers
    let est = if ps.is_empty() {
        if net && !own.is_empty() { cached_estimate(home, server, "health", None) } else { Value::Null }
    } else if net {
        // a board's finish is priced as it will be ordered: the fab file's, else its KiCad stackup's, else lead-free HASL (never the server's own default)
        let body = json!({"parts": ps.iter().map(|p| { let mut m = Map::new(); for k in ["name", "kind", "qty", "options", "features"] { m.insert(k.into(), p[k].clone()); }
            let kind = p["kind"].as_str().unwrap_or("");
            if crate::fab::finish::takes(kind) { if let Some(o) = crate::fab::finish::fill(kind, &p["options"], board_finish(cwd, p, &kf.pcb)) { m.insert("options".into(), o); } } Value::Object(m) }).collect::<Vec<_>>()}).to_string();
        cached_estimate(home, server, "estimate", Some(&body))
    } else { Value::Null };
    card(thread, intent.trim(), &ps, if ps.is_empty() { own.len() } else { 0 }, &est, est_on, &boards, &bd, &order)
}

// ---- the card, kept (`thread.buy` and the header ask `fab.look` on every thread open and switch) ----
//
// Reading a card walks the project three times (fab files, boards, KiCad projects) and may ask the order server for an estimate; the same folder answers the same card
// until something it read changes. So the card is kept with what it read: the modification time of every folder those walks could enter (an entry added, removed or
// renamed changes its folder's time) and the time and size of every file it read. A kept card is answered while all of them are as they were; an estimate (which the
// order server could price anew) for ESTIMATE_KEEP at most, and a card with an error (the server away, say) is never kept, so Retry asks again.
// A time within RACY of the read is not trusted (a coarse clock could hide a change made in the same tick), as git does with its index.

const ESTIMATE_KEEP: std::time::Duration = std::time::Duration::from_secs(600);
const ESTIMATE_STALE_MAX: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
const ESTIMATE_CACHE_MAX: usize = 64;
const RACY: std::time::Duration = std::time::Duration::from_secs(2);
const KEPT_MAX: usize = 64;
type Stamp = Option<(std::time::SystemTime, u64)>;
struct Kept { card: Value, seen: Vec<(PathBuf, Stamp)>, at: std::time::Instant, estimated: bool }
static KEPT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Kept>>> = std::sync::LazyLock::new(Default::default);
struct EstimateEntry {
    value: Value,
    at: std::time::Instant,
    base_age: std::time::Duration,
    saved_at_s: u64,
    refreshing: bool,
}
impl EstimateEntry {
    #[inline]
    fn age(&self) -> std::time::Duration {
        self.base_age.saturating_add(self.at.elapsed())
    }
}
static ESTIMATE_CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, EstimateEntry>>> = std::sync::LazyLock::new(Default::default);
static ESTIMATE_LOADED_HOMES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> = std::sync::LazyLock::new(Default::default);
static ESTIMATE_SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn now_unix_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn estimate_cache_path(home: &Path) -> PathBuf {
    home.join("cache").join("fab-estimates.json")
}

/// Load persisted estimates for `home` once per process so hub restarts serve warm SWR entries
/// instead of blocking `rpc.fab.look` on a ~500 ms synchronous `fab.curl`.
fn ensure_estimates_loaded(home: &Path) {
    {
        let mut loaded = ESTIMATE_LOADED_HOMES.lock().unwrap_or_else(|e| e.into_inner());
        if !loaded.insert(home.to_path_buf()) {
            return;
        }
    }
    let path = estimate_cache_path(home);
    let Ok(raw) = std::fs::read_to_string(&path) else { return };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else { return };
    let Some(entries) = parsed.get("entries").and_then(Value::as_object) else { return };
    let now_s = now_unix_s();
    let max_age_s = ESTIMATE_STALE_MAX.as_secs();
    let now_inst = std::time::Instant::now();
    let mut cache = ESTIMATE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    for (k, v) in entries {
        let Some(val) = v.get("value") else { continue };
        let Some(saved_at_s) = v.get("saved_at_s").and_then(Value::as_u64) else { continue };
        if !is_cacheable_estimate(val) { continue; }
        let age_s = now_s.saturating_sub(saved_at_s);
        if age_s >= max_age_s { continue; }
        if cache.contains_key(k) { continue; }
        if cache.len() >= ESTIMATE_CACHE_MAX {
            if let Some(old) = cache.iter().max_by_key(|(_, e)| e.age()).map(|(ok, _)| ok.clone()) {
                if cache.get(&old).is_some_and(|e| e.age().as_secs() > age_s) {
                    cache.remove(&old);
                } else {
                    continue;
                }
            }
        }
        cache.insert(k.clone(), EstimateEntry {
            value: val.clone(),
            at: now_inst,
            base_age: std::time::Duration::from_secs(age_s),
            saved_at_s,
            refreshing: false,
        });
    }
}

fn write_estimates_file(home: &Path, snapshot: &[(String, Value, u64)]) {
    let path = estimate_cache_path(home);
    if let Some(dir) = path.parent() {
        if std::fs::create_dir_all(dir).is_err() { return; }
    }
    let mut map = serde_json::Map::with_capacity(snapshot.len());
    for (k, v, saved_at_s) in snapshot {
        map.insert(k.clone(), json!({ "value": v, "saved_at_s": saved_at_s }));
    }
    let Ok(bytes) = serde_json::to_vec(&json!({ "entries": map })) else { return };
    let seq = ESTIMATE_SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), seq));
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = crate::plat::fs::rename(&tmp, &path);
    }
    let _ = std::fs::remove_file(&tmp);
}

fn snapshot_estimates_for_disk(cache: &std::collections::HashMap<String, EstimateEntry>) -> Vec<(String, Value, u64)> {
    let mut items: Vec<(String, Value, u64)> = cache.iter()
        .filter(|(_, e)| is_cacheable_estimate(&e.value))
        .map(|(k, e)| (k.clone(), e.value.clone(), e.saved_at_s))
        .collect();
    items.sort_by(|a, b| b.2.cmp(&a.2));
    items.truncate(ESTIMATE_CACHE_MAX);
    items
}

fn persist_estimates_async(home: &Path, snapshot: Vec<(String, Value, u64)>) {
    let home_bg = home.to_path_buf();
    let work = move || write_estimates_file(&home_bg, &snapshot);
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn_blocking(work);
    } else {
        let _ = std::thread::Builder::new().name("fab-est-save".into()).spawn(work);
    }
}

fn fetch_estimate(home: &Path, server: &str, kind: &'static str, body: Option<&str>) -> Value {
    match kind {
        "health" => {
            let (c, b) = {
                prof!("fab.curl");
                curl(home, &format!("{server}/v1/health"), &["Accept: application/json".into(), version_header()], None)
            };
            health_got(&c, &b)
        }
        _ => {
            let (c, b) = {
                prof!("fab.curl");
                curl(home, &format!("{server}/v1/estimate"), &["Content-Type: application/json".into(), format!("X-Backplane-Install: {}", install_id(home)), version_header()], body)
            };
            est_got(&c, &b)
        }
    }
}

fn is_cacheable_estimate(val: &Value) -> bool {
    !val.is_null() && val["error"].as_str().map_or(true, str::is_empty)
}

fn store_estimate(cache: &mut std::collections::HashMap<String, EstimateEntry>, key: String, val: Value) {
    if cache.len() >= ESTIMATE_CACHE_MAX && !cache.contains_key(&key) {
        if let Some(old) = cache.iter().max_by_key(|(_, v)| v.age()).map(|(k, _)| k.clone()) {
            cache.remove(&old);
        }
    }
    cache.insert(key, EstimateEntry {
        value: val,
        at: std::time::Instant::now(),
        base_age: std::time::Duration::ZERO,
        saved_at_s: now_unix_s(),
        refreshing: false,
    });
}

/// Content-addressed cache for `/v1/health` and `/v1/estimate` responses, keyed by `(server, endpoint_kind, request_body)`.
/// Never racy (keyed on serialized request content, not folder mtimes); only non-error responses are cached so Retry still retries failures.
/// Persisted to `<home>/cache/fab-estimates.json` across restarts; entries past `ESTIMATE_KEEP` (600s) but within `ESTIMATE_STALE_MAX` (24h)
/// are served stale-while-revalidate with a single-flight background refresh.
fn cached_estimate(home: &Path, server: &str, kind: &'static str, body: Option<&str>) -> Value {
    cached_estimate_with_ttl(home, server, kind, body, ESTIMATE_KEEP, ESTIMATE_STALE_MAX)
}

fn cached_estimate_with_ttl(
    home: &Path,
    server: &str,
    kind: &'static str,
    body: Option<&str>,
    keep: std::time::Duration,
    stale_max: std::time::Duration,
) -> Value {
    ensure_estimates_loaded(home);
    let key = format!("{server}\x00{kind}\x00{}", body.unwrap_or(""));
    let stale_hit = {
        let mut cache = ESTIMATE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = cache.get_mut(&key) {
            let age = e.age();
            if age < keep {
                return e.value.clone();
            }
            if age < stale_max {
                let val = e.value.clone();
                let spawn = !e.refreshing;
                if spawn { e.refreshing = true; }
                Some((val, spawn))
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some((val, spawn)) = stale_hit {
        if spawn {
            let (home_bg, server_bg, body_bg, key_bg) = (
                home.to_path_buf(),
                server.to_string(),
                body.map(str::to_string),
                key.clone(),
            );
            if std::thread::Builder::new().name("fab-est-swr".into()).spawn(move || {
                let fresh = fetch_estimate(&home_bg, &server_bg, kind, body_bg.as_deref());
                let disk_snap = {
                    let mut cache = ESTIMATE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    if is_cacheable_estimate(&fresh) {
                        store_estimate(&mut cache, key_bg, fresh);
                        Some(snapshot_estimates_for_disk(&cache))
                    } else {
                        if let Some(e) = cache.get_mut(&key_bg) {
                            e.refreshing = false;
                        }
                        None
                    }
                };
                if let Some(snap) = disk_snap {
                    write_estimates_file(&home_bg, &snap);
                }
            }).is_err() {
                if let Some(e) = ESTIMATE_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&key) {
                    e.refreshing = false;
                }
            }
        }
        return val;
    }
    let val = fetch_estimate(home, server, kind, body);
    if is_cacheable_estimate(&val) {
        let snap = {
            let mut cache = ESTIMATE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            store_estimate(&mut cache, key, val.clone());
            snapshot_estimates_for_disk(&cache)
        };
        persist_estimates_async(home, snap);
    }
    val
}

fn stamp(p: &Path) -> Stamp { std::fs::metadata(p).ok().map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), if m.is_dir() { 0 } else { m.len() })) }
/// Every folder a card's walks may enter below `root`: the walks' common limits (five deep, no hidden folder, no node_modules or target), so a folder any of them reads is here.
fn folders(root: &Path, out: &mut Vec<PathBuf>) {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        out.push(dir.to_path_buf());
        if depth >= 5 { return }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
            if name.starts_with('.') || name == "node_modules" || name == "target" || !e.file_type().map_or(false, |t| t.is_dir()) || crate::plat::tcc_protected_dir(&e.path()) { continue }
            walk(&e.path(), depth + 1, out)
        }
    }
    walk(root, 1, out)
}
/// What a card of `cwd` read: its folders, and its files (the intent, the fab files and what a SendCutSend part names, the project's settings, the orders).
fn read_set(home: &Path, cwd: &Path) -> Vec<PathBuf> {
    let droot = PathBuf::from(kicad::canonical::design_root(&cwd.to_string_lossy()));
    let mut v = vec![]; folders(cwd, &mut v); if droot != cwd { folders(&droot, &mut v) }
    v.push(cwd.join(".backplane/intent.md")); v.push(droot.join(".backplane.json"));
    for f in find_fab(cwd) {
        let p = cwd.join(&f);
        if let Some(s) = crate::plat::read_text(&p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|o| o.get("sendcutsend").map(|s| (o["source"].clone(), s["flat"].clone()))) {
            let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
            for x in [s.0, s.1].iter().filter_map(Value::as_str) { v.push(dir.join(x)) }
        }
        v.push(p);
    }
    let kf = kicad::project::read(&droot.to_string_lossy());
    if !kf.pro.is_empty() { v.push(PathBuf::from(kf.pro)) }
    let orders = home.join("orders"); v.push(orders.clone());
    if let Ok(rd) = std::fs::read_dir(&orders) { v.extend(rd.flatten().map(|e| e.path())) }
    v
}
fn kept_key(home: &Path, cwd: &Path, thread: &str, est_on: bool, server: &str, buy: &[String]) -> String {
    // the design root too: a worktree's card reads the main checkout once that is a hardware project
    serde_json::to_string(&json!([home, cwd, kicad::canonical::design_root(&cwd.to_string_lossy()), thread, est_on, server, buy])).unwrap_or_default()
}
/// `look_in`, answered from the kept card while nothing it read has changed.
pub fn look_kept(home: &Path, cwd: Option<&Path>, thread: &str, est_on: bool, server: &str, buy: &[String]) -> Value { look_kept_racy(home, cwd, thread, est_on, server, buy, RACY).0 }
/// (card, whether it was the kept one)
fn look_kept_racy(home: &Path, cwd: Option<&Path>, thread: &str, est_on: bool, server: &str, buy: &[String], racy: std::time::Duration) -> (Value, bool) {
    let Some(dir) = cwd else { return (look_in(home, cwd, thread, est_on, server, buy), false) };
    let key = kept_key(home, dir, thread, est_on, server, buy);
    let seen_now = |paths: &[PathBuf]| paths.iter().map(|p| (p.clone(), stamp(p))).collect::<Vec<_>>();
    {
        let k = KEPT.lock().unwrap();
        if let Some(e) = k.get(&key) {
            let fresh = !e.estimated || e.at.elapsed() < ESTIMATE_KEEP;
            let paths: Vec<PathBuf> = e.seen.iter().map(|s| s.0.clone()).collect();
            let card = e.card.clone(); let was = e.seen.clone(); drop(k);
            // the stamps are taken again outside the lock (they touch the disk); a new folder, fab file, project or order changes its folder's time, so the same paths are enough
            if fresh && seen_now(&paths) == was { return (card, true) }
        }
    }
    let started = std::time::SystemTime::now();
    let paths = read_set(home, dir); let seen = seen_now(&paths);
    let card = look_in(home, cwd, thread, est_on, server, buy);
    let racy_hit = seen.iter().any(|(_, s)| s.map_or(false, |(t, _)| t + racy >= started));
    let estimated = est_on && !crate::copy::on() && !server.is_empty();
    // the stamps were taken before the read: a change made during it shows as a difference next time
    if card["error"].as_str().map_or(true, str::is_empty) && !racy_hit {
        let mut k = KEPT.lock().unwrap();
        if k.len() >= KEPT_MAX && !k.contains_key(&key) { if let Some(old) = k.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone()) { k.remove(&old); } }
        k.insert(key, Kept { card: card.clone(), seen, at: std::time::Instant::now(), estimated });
    }
    (card, false)
}

/// Which goal an edit began from, as `fab.intent`'s `base` names it.
pub fn intent_base(intent: &str) -> String { crate::commands::home::hash(intent.trim().as_bytes()) }
const INTENT_CHANGED: &str = "The goal was changed while you were editing it, so your text was not saved. It is still in the box. Save again to replace the goal with it, or look at .backplane/intent.md first.";
/// Writes the goal and notes of the project in `cwd`. A file that is there and cannot be read (no right to, or not UTF-8) looked like no goal to the person, so it is not
/// written over: the error is what they are told. Nor is one that is no longer the goal the edit began from (`base`; "": the client named none): the error then also
/// has the present goal's base, and a save that names that one goes through.
fn write_intent(cwd: &Path, text: &str, base: &str) -> Result<(), (&'static str, Option<String>)> {
    let d = cwd.join(".backplane"); let f = d.join("intent.md");
    let Ok(now) = crate::kept::text(&f) else { return Err(("The goal was not saved: the file .backplane/intent.md already there cannot be read. Check that you may open it and that it is saved as UTF-8 text, then save again.", None)) };
    let now = now.unwrap_or_default(); let is = intent_base(&now);
    if !base.is_empty() && base != is && now.trim() != text { return Err((INTENT_CHANGED, Some(is))) }
    let w = || -> std::io::Result<()> { std::fs::create_dir_all(&d)?; crate::kept::replace_text(&f, &format!("{text}\n"), Some(0o644)) };
    w().map_err(|_| ("the intent could not be written", None))
}

/// The answer to `fab.look` / `fab.intent` (the hub calls this for `fab.look` itself, to keep the read for the view's policy, and the handler below for `fab.intent`).
pub async fn reply(hub: &Arc<Hub>, id: &Value, method: &str, p: &Value) -> Value {
    let thread = p.get("thread").and_then(Value::as_str).unwrap_or("");
    // the project home asks by project (it is no thread)
    if method == "fab.look" && thread.is_empty() { if let Some(pr) = p.get("project").and_then(Value::as_str).filter(|x| !x.is_empty()) {
        let root = hub.model().await.projects.get(pr).filter(|x| !x.removed).map(|x| x.root.clone());
        if let Some(r) = root { if let Err(s) = crate::files::reach::ask(&r).await { return s.reply(id, "") } }
        return json!({"t":"reply","id":id,"ok":true,"result":look_project(hub, pr).await})
    } }
    if let Some(cwd) = crate::files::root_of(hub, thread).await { if let Err(s) = crate::files::reach::ask(&cwd.to_string_lossy()).await { return s.reply(id, thread) } }
    if method == "fab.intent" {
        // the person's own words for .backplane/intent.md, then the card; a copy writes nothing into the project
        if crate::copy::on() { return json!({"t":"reply","id":id,"ok":false,"error":crate::copy::HOME_ONLY}) }
        let Some(cwd) = crate::files::root_of(hub, thread).await else { return json!({"t":"reply","id":id,"ok":false,"error":"This thread has no project folder to keep an intent in."}) };
        {
            let text = p.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let base = p.get("base").and_then(Value::as_str).unwrap_or("").to_string();
            let c2 = cwd.clone();
            let w = tokio::task::spawn_blocking(move || write_intent(&c2, &text, &base)).await.unwrap_or(Err(("the intent could not be written", None)));
            if let Err((e, now)) = w { return json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"thread":thread,"base":now}}) }
        }
    }
    json!({"t":"reply","id":id,"ok":true,"result":look(hub, thread).await})
}

pub struct FabRpc;
impl RpcHandler for FabRpc {
    fn methods(&self) -> &'static [&'static str] { &["fab.look", "fab.intent"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move { vec![reply(hub, id, method, p).await] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("fab-{n}")) }
    #[cfg(unix)] #[test] fn a_fab_file_that_is_a_pipe_holds_up_no_card() {
        let (d, home) = (tmp("pipe"), tmp("pipe-home")); assert!(std::process::Command::new("mkfifo").arg(d.join("x.fab.json")).status().unwrap().success());
        let (tx, rx) = std::sync::mpsc::channel(); let (at, h) = (d.to_path_buf(), home.to_path_buf()); std::thread::spawn(move || { let _ = tx.send(look_kept(&h, Some(&at), "t", false, "", &[])); });
        rx.recv_timeout(std::time::Duration::from_secs(20)).expect("the card never came");
    }
    #[test] fn an_estimate_must_price_every_part_or_the_label_says_incomplete() {
        let ps = parts(&[("a.fab.json".into(), r#"{"name":"Main","kind":"pcb","features":{}}"#.into()), ("b.fab.json".into(), r#"{"name":"Cover","kind":"3dp","features":{}}"#.into())]);
        let full = json!({"label":"from $12","parts":[{"name":"Main","kind":"pcb","from":8,"problems":[]},{"name":"Cover","kind":"3dp","from":4,"problems":[]}]});
        assert_eq!(note(&ps, &full, true), ""); assert_eq!(label("from $12", ""), "last estimate: from $12");
        let short = json!({"label":"from $8","parts":[{"name":"Main","kind":"pcb","from":8,"problems":[]}]});
        assert_eq!(note(&ps, &short, true), "No estimate for Cover (b.fab.json): not returned by the estimate service"); assert_eq!(label("from $8", &note(&ps, &short, true)), "estimate incomplete");
        let prob = json!({"parts":[{"name":"Main","kind":"pcb","from":null,"problems":["too big","odd"]},{"name":"Cover","kind":"3dp","from":4,"problems":[]}]});
        assert_eq!(note(&ps, &prob, true), "No estimate for Main (a.fab.json): too big; odd");
        assert_eq!(note(&ps, &json!({"error":"x"}), true), "", "a failed estimate says its error, not a part problem"); assert_eq!(note(&ps, &Value::Null, false), "");
    }
    #[cfg(unix)]
    #[test]
    fn short_write_preserves_the_goal_and_its_edit_base() {
        use crate::store::short_write;
        if !short_write::child() { return }
        let d = tmp("intent-full");
        let f = d.join(".backplane/intent.md");
        write_intent(&d, "old goal", "").unwrap();
        let base = intent_base("old goal");
        let cap = short_write::limit(4);
        assert!(write_intent(&d, "the new goal", &base).is_err());
        drop(cap);
        assert_eq!(std::fs::read(&f).unwrap(), b"old goal\n");
        write_intent(&d, "the new goal", &base).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"the new goal\n");
    }

    #[test] fn a_goal_file_that_cannot_be_read_is_not_written_over() {
        let d = tmp("intent-unread"); let f = d.join(".backplane/intent.md");
        write_intent(&d, "# Goal\na lamp", "").unwrap(); assert_eq!(std::fs::read(&f).unwrap(), b"# Goal\na lamp\n", "no file yet: made");
        write_intent(&d, "# Goal\na fan", "").unwrap(); assert_eq!(std::fs::read(&f).unwrap(), b"# Goal\na fan\n");
        // as an editor saves it in Latin-1
        let latin = b"# Goal\nein Verst\xe4rker\n"; std::fs::write(&f, latin).unwrap();
        assert!(write_intent(&d, "# Goal\nx", "").unwrap_err().0.contains(".backplane/intent.md")); assert_eq!(std::fs::read(&f).unwrap(), latin);
        #[cfg(unix)] {
            // may be written, not read
            std::fs::write(&f, "# Goal\nmine\n").unwrap(); std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o200)).unwrap();
            if std::fs::read(&f).is_err() { // (root reads everything)
                assert!(write_intent(&d, "# Goal\nx", "").is_err()); std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap(); assert_eq!(std::fs::read(&f).unwrap(), b"# Goal\nmine\n");
            }
        }
    }
    #[test] fn a_goal_changed_since_the_edit_began_is_written_over_only_by_a_second_save() {
        let d = tmp("intent-changed"); let f = d.join(".backplane/intent.md"); let on_disk = || std::fs::read_to_string(&f).unwrap();
        write_intent(&d, "# Goal\na lamp", &intent_base("")).unwrap(); let base = intent_base("# Goal\na lamp");
        write_intent(&d, "# Goal\na red lamp", &base).unwrap(); assert_eq!(on_disk(), "# Goal\na red lamp\n", "nobody else wrote");
        write_intent(&d, "# Goal\na red lamp", &base).unwrap(); // sent twice: it is what is there
        std::fs::write(&f, "# Goal\na lamp\n# Parts\na shade\n").unwrap();
        let (why, now) = write_intent(&d, "# Goal\na blue lamp", &base).unwrap_err(); assert_eq!(why, INTENT_CHANGED); assert!(on_disk().contains("a shade"));
        // changed once more before the second save: told once more
        std::fs::write(&f, "# Goal\na lamp\n# Parts\na shade, a bulb\n").unwrap();
        let (_, now) = write_intent(&d, "# Goal\na blue lamp", &now.unwrap()).unwrap_err(); assert!(on_disk().contains("a bulb"));
        write_intent(&d, "# Goal\na blue lamp", &now.unwrap()).unwrap(); assert_eq!(on_disk(), "# Goal\na blue lamp\n");
        std::fs::write(&f, "# Goal\nanother\n").unwrap(); write_intent(&d, "# Goal\nx", "").unwrap(); assert_eq!(on_disk(), "# Goal\nx\n", "a client that names no base saves as before");
    }
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
    #[test] fn only_https_or_loopback_order_servers_are_accepted() {
        // A generic IP fixture must differ from DEFAULT_SERVER: test hubs deliberately redirect the built-in server to loopback.
        for ok in ["https://order.example.com", "https://order.example.com:8443/", "https://203.0.113.7", "http://127.0.0.1:8080", "http://localhost", "http://[::1]:9", "https://[2001:db8::1]"] { assert!(server_host(ok).is_some(), "{ok}"); assert_eq!(server_of(ok), ok.trim_end_matches('/')) }
        for bad in ["http://order.example.com", "http://10.0.0.5", "http://127.0.0.1.evil.com", "https://user@evil.com", "https://user:pw@evil.com", "http://127.0.0.1@evil.com", "ftp://x", "file:///etc/passwd", "garbage", "https://", "https://a b", "https://e.com/?x=1", "https://e.com#f", "https://e.com:80x", "https://evil.com\"x", "//evil.com"] { assert_eq!(server_of(bad), "", "{bad}"); assert!(server_host(bad).is_none(), "{bad}") }
    }
    #[test] fn curl_to_the_order_server_is_https_only_off_loopback() {
        assert_eq!(order_proto("https://a.b")[1], "=https"); assert_eq!(order_proto("http://127.0.0.1:9")[1], "=http,https"); assert!(order_proto("https://a.b").windows(2).any(|w| w == ["--proto-redir", "=https"]));
        assert!(server_label("https://order.example.com").contains("NOT Backplane's built-in")); assert!(!server_label(DEFAULT_SERVER).contains("NOT")); assert!(server_label("").contains("NO VALID"));
    }
    #[test] fn the_order_server_of_a_test_hub_is_never_the_real_one() {
        let _l = ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("BACKPLANE_ORDER_SERVER"); std::env::set_var("BACKPLANE_AGENTS", "/tmp/x");
        assert_eq!(server_of(""), "http://127.0.0.1:9"); assert_eq!(server_of("https://my.server"), "https://my.server");
        std::env::set_var("BACKPLANE_ORDER_SERVER", "http://127.0.0.1:1"); assert_eq!(server_of("  "), "http://127.0.0.1:1"); std::env::remove_var("BACKPLANE_ORDER_SERVER");
    }

    #[test]
    fn estimate_cache_persists_across_restart_and_refreshes_in_the_background() {
        let home = tmp("est-persist");
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let a2 = asked.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                use std::io::{Read, Write};
                let mut b = [0u8; 65536];
                let _ = c.read(&mut b);
                let n = a2.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                std::thread::sleep(std::time::Duration::from_millis(80));
                let price = if n == 1 { 12 } else { 15 };
                let body = format!(r#"{{"label":"from ${price}","parts":[{{"name":"Amp","kind":"pcb","from":{price},"problems":[]}}]}}"#);
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let body = r#"{"parts":[{"name":"Amp","kind":"pcb","qty":4,"features":{"width_mm":50}}]}"#;

        // 1. Cold miss: synchronous fetch (~80ms) populates memory + persists to <home>/cache/fab-estimates.json.
        let v1 = cached_estimate(&home, &url, "estimate", Some(body));
        assert_eq!(v1["label"], "from $12");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);

        let disk_path = estimate_cache_path(&home);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !disk_path.exists() {
            assert!(std::time::Instant::now() < deadline, "fab-estimates.json was never written");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // 2. Simulate hub restart with fresh entry (within ESTIMATE_KEEP): 0 HTTP calls, instant hit!
        let key = format!("{url}\x00estimate\x00{body}");
        ESTIMATE_CACHE.lock().unwrap().remove(&key);
        ESTIMATE_LOADED_HOMES.lock().unwrap().remove(&*home);
        let v2 = cached_estimate(&home, &url, "estimate", Some(body));
        assert_eq!(v2["label"], "from $12");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1, "fresh persisted estimate must not call curl after restart");

        // 3. Age persisted entry to 2h ago (past ESTIMATE_KEEP=600s, within 24h ESTIMATE_STALE_MAX) and simulate restart:
        //    the old answer comes at once and is refreshed in the background to "from $15".
        let mut disk_json: Value = serde_json::from_str(&std::fs::read_to_string(&disk_path).unwrap()).unwrap();
        disk_json["entries"][&key]["saved_at_s"] = json!(now_unix_s().saturating_sub(7200));
        std::fs::write(&disk_path, serde_json::to_vec(&disk_json).unwrap()).unwrap();
        ESTIMATE_CACHE.lock().unwrap().remove(&key);
        ESTIMATE_LOADED_HOMES.lock().unwrap().remove(&*home);

        let v3 = cached_estimate(&home, &url, "estimate", Some(body));
        assert_eq!(v3["label"], "from $12", "a stale answer comes at once: waiting for the server would have said $15");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let v = cached_estimate(&home, &url, "estimate", Some(body));
            if v["label"] == "from $15" { break }
            assert!(std::time::Instant::now() < deadline, "background SWR refresh never updated estimate");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);

        let _ = std::fs::remove_dir_all(&home);
    }
}
