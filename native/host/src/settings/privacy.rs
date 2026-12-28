//! `privacy.ids`: the person's own identifiers, for a client's streamer mode to hide wherever they are drawn (the desktop client's
//! `streamer.rs`). Account labels and emails (Claude/Codex profiles and the CLIs' own logins), Google accounts, the machines this
//! hub knows (linked machines and tailnet peers, by name and host), and this hub's home folder, login and host name. No secret value:
//! those are masked by the hub itself before anything reaches a client (`mask.rs`).
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock},
};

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
fn push_unique(v: &mut Vec<String>, seen: &mut HashSet<String>, s: &str) {
    let s = s.trim();
    // an address is masked by the client's own patterns; loopback names nothing
    if s.is_empty() || matches!(s, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0") { return }
    if seen.insert(s.to_ascii_lowercase()) {
        v.push(s.to_string());
    }
}
fn push(v: &mut Vec<String>, s: &str) {
    let s = s.trim();
    if s.is_empty() || matches!(s, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0") || v.iter().any(|x| x.eq_ignore_ascii_case(s)) { return }
    v.push(s.to_string());
}
/// The last directory name of a project root path (`/a/b/my-proj/` -> `my-proj`); empty for a drive root or blank.
pub fn folder_basename(root: &str) -> String {
    let trimmed = root.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed.ends_with(':') { return String::new() }
    trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string()
}
fn push_project(
    v: &mut Vec<(String, String)>,
    first_by_title: &mut HashMap<String, usize>,
    seen_pairs: &mut HashSet<(String, String)>,
    title: &str,
    folder: &str,
) {
    let (t, f) = (title.trim(), folder.trim());
    if t.is_empty() && f.is_empty() { return }
    let tl = t.to_ascii_lowercase();
    let fl = f.to_ascii_lowercase();
    if !t.is_empty() {
        if let Some(&idx) = first_by_title.get(&tl) {
            let existing = &mut v[idx];
            if existing.1.is_empty() && !f.is_empty() {
                existing.1 = f.to_string();
                seen_pairs.remove(&(tl.clone(), String::new()));
                seen_pairs.insert((tl, fl));
                return;
            }
            if f.is_empty() || existing.1.eq_ignore_ascii_case(f) { return }
        }
    }
    if !seen_pairs.insert((tl.clone(), fl)) { return }
    let idx = v.len();
    v.push((t.to_string(), f.to_string()));
    if !t.is_empty() {
        first_by_title.entry(tl).or_insert(idx);
    }
}
/// The answer, from what the hub knows: its accounts inventory (the setting's JSON), allowance/CLI emails, Google accounts' emails,
/// machine names, projects and groups, and this computer's home, login and host name.
pub fn ids(inventory: &Value, extra_emails: &[String], google: &[String], machines: &[String], projects: &[(String, String)], groups: &[String], home: &str, user: &str, host: &str) -> Value {
    let (mut emails, mut names, mut users, mut homes, mut labels) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut seen_emails, mut seen_names, mut seen_users, mut seen_homes, mut seen_labels) =
        (HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new());
    for p in inventory["profiles"].as_array().into_iter().flatten() {
        if let Some(e) = p["identity"]["email"].as_str() { push_unique(&mut emails, &mut seen_emails, e) }
        if let Some(e) = p["allowance"]["email"].as_str() { push_unique(&mut emails, &mut seen_emails, e) }
        if let Some(n) = p["identity"]["name"].as_str() { push_unique(&mut names, &mut seen_names, n) }
        if let Some(l) = p["label"].as_str() { push_unique(&mut labels, &mut seen_labels, l) }
    }
    for (_, d) in inventory["defaultLogin"].as_object().into_iter().flatten() {
        if let Some(e) = d["email"].as_str() { push_unique(&mut emails, &mut seen_emails, e) }
        if let Some(n) = d["name"].as_str() { push_unique(&mut names, &mut seen_names, n) }
    }
    for e in extra_emails { push_unique(&mut emails, &mut seen_emails, e) }
    for e in google { push_unique(&mut emails, &mut seen_emails, e) }
    for m in machines { push_unique(&mut names, &mut seen_names, m) }
    push_unique(&mut names, &mut seen_names, host);
    if let Some((short, _)) = host.split_once('.') { push_unique(&mut names, &mut seen_names, short); }
    push_unique(&mut users, &mut seen_users, user);
    push_unique(&mut homes, &mut seen_homes, home);
    let mut projs = Vec::with_capacity(projects.len());
    let mut first_by_title = HashMap::with_capacity(projects.len());
    let mut seen_pairs = HashSet::with_capacity(projects.len());
    for (t, f) in projects { push_project(&mut projs, &mut first_by_title, &mut seen_pairs, t, f); }
    projs.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()).then(a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase())));
    let mut grps: Vec<String> = Vec::with_capacity(groups.len());
    let mut seen_grps = HashSet::with_capacity(groups.len());
    for g in groups {
        let g = g.trim();
        if !g.is_empty() && seen_grps.insert(g.to_ascii_lowercase()) { grps.push(g.to_string()); }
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

/// Incremental per-hub cache for non-lean settings read by `privacy.ids` (`accounts.inventory`
/// and `allowance.*`), avoiding O(100k+) full `Model.settings` scans under `model.read()` on
/// every `privacy.ids` call while staying 100% fresh as the log advances.
#[derive(Clone)]
struct PrivacySettingsSnap {
    seen: usize,
    inventory: Value,
    allowance_emails: BTreeMap<String, String>,
}

static PRIVACY_SETTINGS_CACHE: OnceLock<Mutex<HashMap<(u64, usize), PrivacySettingsSnap>>> = OnceLock::new();

fn apply_privacy_setting_lines(snap: &mut PrivacySettingsSnap, lines: &[String]) {
    for line in lines {
        if !line.contains("\"SettingSet\"") { continue }
        if !line.contains("\"allowance.") && !line.contains("\"accounts.inventory\"") { continue }
        let Ok(ev) = serde_json::from_str::<Value>(line) else { continue };
        if ev["$"].as_str() != Some("SettingSet") { continue }
        let key = ev["key"].as_str().unwrap_or("");
        let val = ev["value"].as_str().unwrap_or("");
        if key == "accounts.inventory" {
            snap.inventory = serde_json::from_str::<Value>(val).unwrap_or(Value::Null);
        } else if key.starts_with("allowance.") {
            let email = serde_json::from_str::<Value>(val).ok()
                .and_then(|v| v["email"].as_str().map(str::to_string))
                .filter(|e| !e.is_empty());
            match email {
                Some(e) => { snap.allowance_emails.insert(key.to_string(), e); }
                None => { snap.allowance_emails.remove(key); }
            }
        }
    }
}

async fn privacy_non_lean_settings(hub: &Arc<Hub>) -> (Value, Vec<String>) {
    let cache_key = (hub.store.instance_id(), hub.store.quarantine_count());
    let now_len = hub.store.len();
    let existing = PRIVACY_SETTINGS_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&cache_key)
        .cloned();

    let snap = if let Some(mut snap) = existing.filter(|s| now_len >= s.seen && now_len - s.seen <= 4096) {
        if now_len > snap.seen {
            let from = snap.seen;
            let store = hub.store.clone();
            let lines = if now_len - from > 64 {
                tokio::task::spawn_blocking(move || store.range(from, now_len).ok()).await.ok().flatten()
            } else {
                store.range(from, now_len).ok()
            };
            if let Some(lines) = lines {
                apply_privacy_setting_lines(&mut snap, &lines);
                snap.seen = now_len;
                let mut g = PRIVACY_SETTINGS_CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
                g.insert(cache_key, snap.clone());
                snap
            } else {
                seed_privacy_settings(hub, cache_key).await
            }
        } else {
            snap
        }
    } else {
        seed_privacy_settings(hub, cache_key).await
    };

    (snap.inventory, snap.allowance_emails.into_values().collect())
}

async fn seed_privacy_settings(hub: &Arc<Hub>, cache_key: (u64, usize)) -> PrivacySettingsSnap {
    let before_len = hub.store.len();
    let batch = hub.settings_batch(&["allowance."], &["accounts.inventory"]).await;
    let inventory = batch.get("accounts.inventory")
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    let mut allowance_emails = BTreeMap::new();
    for (k, raw) in batch {
        if k.starts_with("allowance.") {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(e) = v["email"].as_str().filter(|e| !e.is_empty()) {
                    allowance_emails.insert(k, e.to_string());
                }
            }
        }
    }
    let mut snap = PrivacySettingsSnap { seen: before_len, inventory, allowance_emails };
    let after_len = hub.store.len();
    if after_len > before_len {
        if let Ok(lines) = hub.store.range(before_len, after_len) {
            apply_privacy_setting_lines(&mut snap, &lines);
            snap.seen = after_len;
        }
    }
    let mut g = PRIVACY_SETTINGS_CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= 16 && !g.contains_key(&cache_key) {
        g.clear();
    }
    g.insert(cache_key, snap.clone());
    snap
}

pub struct PrivacyIds;
impl RpcHandler for PrivacyIds {
    fn methods(&self) -> &'static [&'static str] { &["privacy.ids"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let (inventory, mut extra_emails) = privacy_non_lean_settings(hub).await;
            let google: Vec<String> = crate::google::store::accounts().into_iter().map(|a| a.email).collect();
            let mut machines = MACHINES.get().map(|f| f()).unwrap_or_default();
            if let Ok(label) = std::env::var("BACKPLANE_NAME") { push(&mut machines, &label); }
            let mut projects: Vec<(String, String)> = if let Some(ps) = crate::statehost::with_state_of(hub, |st| {
                st.projects.iter()
                    .filter(|(pid, p)| !p.removed && pid.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(pid))
                    .map(|(_, p)| (p.title.clone(), folder_basename(&p.root)))
                    .collect()
            }) {
                ps
            } else {
                let m = hub.model().await;
                m.projects.iter()
                    .filter(|(pid, p)| !p.removed && pid.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(pid))
                    .map(|(_, p)| (p.title.clone(), folder_basename(&p.root)))
                    .collect()
            };
            // `sidebar.group.*` and `sidebar.folder.*` are served directly from lean policy state (O(log N + K), no model.read).
            let batch = hub.settings_batch(
                &["sidebar.group.name.", "sidebar.group.pick.", "sidebar.folder.name."],
                &[],
            ).await;
            // `models` is hub info (what the CLIs answered), never a committed setting
            extra_emails.extend(agy_emails(hub.info_arc()["models"].as_str().unwrap_or("")));
            let mut groups: Vec<String> = batch.into_values().collect();
            hub.mirrors().shown(|far| {
                for (_, st) in far {
                    for (pid, p) in &st.projects {
                        if !p.removed && pid.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(pid) {
                            projects.push((p.title.clone(), folder_basename(&p.root)));
                        }
                    }
                    for (_, v) in st.settings_prefix("sidebar.group.name.")
                        .chain(st.settings_prefix("sidebar.group.pick."))
                        .chain(st.settings_prefix("sidebar.folder.name."))
                    {
                        groups.push(v.clone());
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
    #[test] fn ids_hashset_preserves_order_case_dedup_and_empty_folder_backfill() {
        let projects = [
            ("Alpha".into(), "".into()),
            ("alpha".into(), "dir-a".into()),
            ("Alpha".into(), "".into()),
            ("ALPHA".into(), "dir-b".into()),
            ("alpha".into(), "DIR-B".into()),
            ("".into(), "only-dir".into()),
            ("".into(), "ONLY-DIR".into()),
        ];
        let groups = ["GroupB".into(), "groupa".into(), "GROUPB".into(), " ".into()];
        let extra = ["Sam@Example.com".into(), "sam@example.com".into(), "alex@example.com".into()];
        let v = ids(&Value::Null, &extra, &[], &["localhost".into(), "box.ts.net".into(), "BOX.TS.NET".into()], &projects, &groups, "/home/user", "user", "box.ts.net");
        assert_eq!(v["emails"], json!(["Sam@Example.com", "alex@example.com"]));
        assert_eq!(v["names"], json!(["box.ts.net", "box"]));
        assert_eq!(v["groups"], json!(["groupa", "GroupB"]));
        assert_eq!(v["projects"], json!([
            {"title": "", "folder": "only-dir"},
            {"title": "Alpha", "folder": "dir-a"},
            {"title": "ALPHA", "folder": "dir-b"},
        ]));
    }
    #[tokio::test] async fn privacy_ids_incremental_cache_tracks_updates_and_fast_far_mirror_scan() {
        let home = crate::plat::tmp::dir("privacy-inc-scale");
        let h = Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.15.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let h = crate::hub::TestHub::new(h, home);
        let now = 1_750_000_000u64;
        h.commit_many(&[
            json!({"$":"SettingSet","key":"allowance.claude","value":json!({"email":"one@example.com"}).to_string(),"at":now}),
            json!({"$":"SettingSet","key":"accounts.inventory","value":json!({"profiles":[{"identity":{"email":"inv@example.com"},"label":"Work"}]}).to_string(),"at":now}),
            json!({"$":"SettingSet","key":"sidebar.group.name.g1","value":"Hardware","at":now}),
        ]).await.unwrap();
        let call = || async {
            PrivacyIds.call(&h, &Caller { gen: String::new(), client: 0 }, &json!(1), "privacy.ids", &json!({})).await.remove(0)["result"].clone()
        };
        let r1 = call().await;
        assert!(r1["emails"].as_array().unwrap().contains(&json!("one@example.com")));
        assert!(r1["emails"].as_array().unwrap().contains(&json!("inv@example.com")));
        assert!(r1["groups"].as_array().unwrap().contains(&json!("Hardware")));

        // Incremental updates after initial seed
        h.commit_many(&[
            json!({"$":"SettingSet","key":"allowance.claude","value":"","at":now + 1}),
            json!({"$":"SettingSet","key":"allowance.codex","value":json!({"email":"two@example.com"}).to_string(),"at":now + 1}),
            json!({"$":"SettingSet","key":"accounts.inventory","value":json!({"profiles":[{"identity":{"email":"inv2@example.com"},"label":"Personal"}]}).to_string(),"at":now + 1}),
            json!({"$":"SettingSet","key":"sidebar.group.name.g2","value":"Firmware","at":now + 1}),
        ]).await.unwrap();
        let r2 = call().await;
        assert!(!r2["emails"].as_array().unwrap().contains(&json!("one@example.com")), "cleared allowance email must disappear");
        assert!(r2["emails"].as_array().unwrap().contains(&json!("two@example.com")), "new allowance email must appear");
        assert!(r2["emails"].as_array().unwrap().contains(&json!("inv2@example.com")), "updated inventory email must appear");
        assert!(r2["groups"].as_array().unwrap().contains(&json!("Firmware")));

        // Scale test: 100k settings in a far mirror (prefix scan vs full scan)
        let mut far_events = Vec::with_capacity(20_005);
        for i in 0..20_000u32 {
            far_events.push(json!({"$":"SettingSet","key":format!("z.noise.{i:06}"),"value":"x","at":now}));
        }
        far_events.push(json!({"$":"SettingSet","key":"sidebar.group.name.fg1","value":"FarGroup","at":now}));
        far_events.push(json!({"$":"SettingSet","key":"sidebar.folder.name.ff1","value":"FarFolder","at":now}));
        h.mirrors().set_names(Arc::new(|| vec![("link1".into(), "remote-box".into())]));
        h.mirrors().replace("link1", &far_events);

        let t0 = std::time::Instant::now();
        let r3 = call().await;
        let dt = t0.elapsed();
        eprintln!("privacy.ids steady-state + 20k far mirror settings: {dt:?}");
        assert!(r3["groups"].as_array().unwrap().contains(&json!("FarGroup")));
        assert!(r3["groups"].as_array().unwrap().contains(&json!("FarFolder")));
    }
}
