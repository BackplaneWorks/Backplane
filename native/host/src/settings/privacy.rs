//! `privacy.ids`: the person's own identifiers, for a client's streamer mode to hide wherever they are drawn (the desktop client's
//! `streamer.rs`). Account labels and emails (Claude/Codex profiles and the CLIs' own logins), Google accounts, the machines this
//! hub knows (linked machines and tailnet peers, by name and host), and this hub's home folder, login and host name. No secret value:
//! those are masked by the hub itself before anything reaches a client (`mask.rs`).
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};

type Names = Box<dyn Fn() -> Vec<String> + Send + Sync>;
static MACHINES: OnceLock<Names> = OnceLock::new();
/// The networking lane hands over how to name the machines it knows (net/mod.rs), once it is up.
pub fn set_machines(f: Names) { let _ = MACHINES.set(f); }

/// The host of a URL ("https://box.tail1.ts.net:443/x" -> "box.tail1.ts.net"); "" for none.
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let hp = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hp = hp.rsplit_once('@').map_or(hp, |(_, h)| h);
    if hp.starts_with('[') { return hp.trim_start_matches('[').split(']').next().unwrap_or("").to_string() }
    hp.split(':').next().unwrap_or("").to_string()
}
/// Machine names and hosts from the routes' machines (`{"self":{name,url,domain},"peers":[{name,url}]}`).
pub fn machine_names(machines: &Value) -> Vec<String> {
    let mut out = vec![];
    for m in std::iter::once(&machines["self"]).chain(machines["peers"].as_array().into_iter().flatten()) {
        for k in ["name", "domain", "host", "hostname", "dnsName", "ip"] { if let Some(s) = m[k].as_str() { out.push(s.to_string()) } }
        for ip in m["ips"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if ip.parse::<std::net::IpAddr>().is_ok() { out.push(ip.to_owned()); }
        }
        if let Some(u) = m["url"].as_str() { out.push(host_of(u)) }
    }
    out
}
fn push(v: &mut Vec<String>, s: &str) {
    let s = s.trim();
    // an address is masked by the client's own patterns; loopback names nothing
    if s.is_empty() || matches!(s, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0") || v.iter().any(|x| x.eq_ignore_ascii_case(s)) { return }
    v.push(s.to_string());
}
/// The last directory name of a project root path (`/a/b/my-proj/` -> `my-proj`); empty for a drive root or blank.
pub fn folder_basename(root: &str) -> String {
    let trimmed = root.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed.ends_with(':') { return String::new() }
    trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string()
}
fn push_project(v: &mut Vec<(String, String)>, title: &str, folder: &str) {
    let (t, f) = (title.trim(), folder.trim());
    if t.is_empty() && f.is_empty() { return }
    if !t.is_empty() {
        if let Some(existing) = v.iter_mut().find(|x| x.0.eq_ignore_ascii_case(t)) {
            if existing.1.is_empty() && !f.is_empty() { existing.1 = f.to_string(); }
            if f.is_empty() || existing.1.eq_ignore_ascii_case(f) { return }
        }
    }
    if v.iter().any(|x| x.0.eq_ignore_ascii_case(t) && x.1.eq_ignore_ascii_case(f)) { return }
    v.push((t.to_string(), f.to_string()));
}
/// The answer, from what the hub knows: its accounts inventory (the setting's JSON), allowance/CLI emails, Google accounts' emails,
/// machine names, projects and groups, and this computer's home, login and host name.
pub fn ids(inventory: &Value, extra_emails: &[String], google: &[String], machines: &[String], projects: &[(String, String)], groups: &[String], home: &str, user: &str, host: &str) -> Value {
    let (mut emails, mut names, mut users, mut homes, mut labels) = (vec![], vec![], vec![], vec![], vec![]);
    for p in inventory["profiles"].as_array().into_iter().flatten() {
        if let Some(e) = p["identity"]["email"].as_str() { push(&mut emails, e) }
        if let Some(e) = p["allowance"]["email"].as_str() { push(&mut emails, e) }
        if let Some(n) = p["identity"]["name"].as_str() { push(&mut names, n) }
        if let Some(l) = p["label"].as_str() { push(&mut labels, l) }
    }
    for (_, d) in inventory["defaultLogin"].as_object().into_iter().flatten() {
        if let Some(e) = d["email"].as_str() { push(&mut emails, e) }
        if let Some(n) = d["name"].as_str() { push(&mut names, n) }
    }
    for e in extra_emails { push(&mut emails, e) }
    for e in google { push(&mut emails, e) }
    for m in machines { push(&mut names, m) }
    push(&mut names, host);
    if let Some((short, _)) = host.split_once('.') { push(&mut names, short); }
    push(&mut users, user); push(&mut homes, home);
    let mut projs = vec![];
    for (t, f) in projects { push_project(&mut projs, t, f); }
    projs.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()).then(a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase())));
    let mut grps: Vec<String> = vec![];
    for g in groups {
        let g = g.trim();
        if !g.is_empty() && !grps.iter().any(|x| x.eq_ignore_ascii_case(g)) { grps.push(g.to_string()); }
    }
    grps.sort_by_key(|g| g.to_ascii_lowercase());
    let projs_json: Vec<Value> = projs.into_iter().map(|(title, folder)| json!({"title": title, "folder": folder})).collect();
    json!({"emails": emails, "names": names, "users": users, "homes": homes, "labels": labels, "projects": projs_json, "groups": grps})
}

/// The emails of the Antigravity accounts in the hub's `models` info (its JSON text): a profile is named by the email it signs in with.
fn agy_emails(models: &str) -> Vec<String> {
    let v = serde_json::from_str::<Value>(models).unwrap_or(Value::Null);
    ["accts", "signed"].iter().flat_map(|k| v["agy"][*k].as_array().into_iter().flatten())
        .filter_map(Value::as_str).filter(|s| s.contains('@')).map(str::to_string).collect()
}

pub struct PrivacyIds;
impl RpcHandler for PrivacyIds {
    fn methods(&self) -> &'static [&'static str] { &["privacy.ids"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let inventory = serde_json::from_str::<Value>(&hub.setting("accounts.inventory").await.unwrap_or_default()).unwrap_or(Value::Null);
            let google: Vec<String> = tokio::task::spawn_blocking(|| crate::google::store::accounts().into_iter().map(|a| a.email).collect()).await.unwrap_or_default();
            let mut machines = MACHINES.get().map(|f| f()).unwrap_or_default();
            if let Ok(label) = std::env::var("BACKPLANE_NAME") { push(&mut machines, &label); }
            let mut projects: Vec<(String, String)> = {
                let m = hub.model().await;
                m.projects.iter()
                    .filter(|(pid, p)| !p.removed && pid.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(pid))
                    .map(|(_, p)| (p.title.clone(), folder_basename(&p.root)))
                    .collect()
            };
            let batch = hub.settings_batch(
                &["allowance.", "sidebar.group.name.", "sidebar.group.pick.", "sidebar.folder.name."],
                &[],
            ).await;
            // `models` is hub info (what the CLIs answered), never a committed setting
            let mut extra_emails = agy_emails(hub.info_arc()["models"].as_str().unwrap_or(""));
            let mut groups = vec![];
            for (k, raw) in &batch {
                if k.starts_with("allowance.") {
                    if let Ok(v) = serde_json::from_str::<Value>(raw) {
                        if let Some(e) = v["email"].as_str() { extra_emails.push(e.to_string()); }
                    }
                } else {
                    groups.push(raw.clone());
                }
            }
            hub.mirrors().shown(|far| {
                for (_, st) in far {
                    for (pid, p) in &st.projects {
                        if !p.removed && pid.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(pid) {
                            projects.push((p.title.clone(), folder_basename(&p.root)));
                        }
                    }
                    for (k, v) in &st.settings {
                        if k.starts_with("sidebar.group.name.") || k.starts_with("sidebar.group.pick.") || k.starts_with("sidebar.folder.name.") {
                            groups.push(v.clone());
                        }
                    }
                }
            });
            let home = crate::plat::dirs::home().unwrap_or_default();
            let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
            let host = host_name();
            vec![json!({"t":"reply","id":id,"ok":true,"result":ids(&inventory, &extra_emails, &google, &machines, &projects, &groups, &home, &user, &host)})]
        })
    }
}

fn host_name() -> String {
    #[cfg(unix)] {
        let mut b = [0u8; 256];
        // SAFETY: the buffer is ours and its length is passed.
        if unsafe { libc::gethostname(b.as_mut_ptr() as *mut libc::c_char, b.len()) } != 0 { return String::new() }
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..n]).into_owned()
    }
    #[cfg(windows)] { std::env::var("COMPUTERNAME").unwrap_or_default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn distinct_folders_and_peer_addresses_survive_without_secrets() {
        let machines = machine_names(&json!({"self":{"url":"https://sam:private@desk.example.org/x?token=private"},
            "peers":[{"ips":["fd12::4","invalid"],"token":"private"}]}));
        let projects = [("Demo".into(), "alpha".into()), ("Demo".into(), "beta".into())];
        let inventory = json!({"profiles":[{"label":"account", "secret":"private"}]});
        let v = ids(&inventory, &[], &[], &machines, &projects, &[], "", "", "desk.example.org");
        assert_eq!(v["projects"].as_array().unwrap().len(), 2);
        assert_eq!(v["names"], json!(["desk.example.org","fd12::4","desk"]));
        assert!(!v.to_string().contains("private"));
    }
    #[tokio::test] async fn antigravity_accounts_in_the_models_info_are_hidden_too() {
        let home = crate::plat::tmp::dir("privacy-agy");
        let h = Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.15.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let h = crate::hub::TestHub::new(h, home);
        // this hub's own info, as a client that joins gets it (the detected list is process-wide)
        assert!(h.set_info("models", &json!({"agy":{"accts":["alex@example.com","work"],"signed":["alex@example.com","sam@example.com"]}}).to_string()).await);
        let r = PrivacyIds.call(&h, &Caller { gen: String::new(), client: 0 }, &json!(1), "privacy.ids", &json!({})).await.remove(0);
        let emails: Vec<&str> = r["result"]["emails"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        for e in ["alex@example.com", "sam@example.com"] { assert_eq!(emails.iter().filter(|x| **x == e).count(), 1, "{e} once in {emails:?}"); }
        assert!(!emails.contains(&"work"), "a profile's plain name is no email: {emails:?}");
    }
}
