//! Home P2: shared-settings allowlist over the signed owner link (`settings.sync`, docs/remote-architecture.md §9.2, §9.7–9.8).
//!
//! Only explicitly allowlisted user preferences sync between the owner's machines:
//! - theme (`ui.theme`, `theme`)
//! - language (`ui.lang`, `lang`)
//! - quiet hours & notifications (`notify.quiet`, `notify.quiet.urgent`, `notify.<kind>`)
//! - default and favorite models (`agent.provider`, `agent.model`, `agent.thinking`, `models.favorites`)
//! - project pins, icons, colors, and groups (`sidebar.view`, `sidebar.groups`, `sidebar.attention`,
//!   `sidebar.pin.*`, `sidebar.group.of.*`, `sidebar.group.name.*`, `sidebar.group.pick.*`,
//!   `sidebar.archived.*`, `sidebar.fold.*`, `project.icon.*`, `project.color.*`, `project.pick.*`)
//!
//! Machine-local folders/paths, ports, KiCad/SolidCraft pane & runtime state, local builds, accounts, and secrets stay local.
//! Conflict resolution is per-key Last-Write-Wins by `at` (unix seconds; tie-break by value), including
//! empty-value clears so unpinning or clearing a preference propagates cleanly.
use crate::hub::Hub;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

const MAX_ENTRIES: usize = 4096;
const MAX_VAL_LEN: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub value: String,
    pub at: u64,
}

/// Exact approved shared-settings allowlist (docs/remote-architecture.md §9.7).
pub fn is_shared(key: &str) -> bool {
    if key.is_empty() || key.len() > 256 || crate::push::reserved(key) {
        return false;
    }
    if matches!(
        key,
        "ui.theme"
            | "theme"
            | "ui.lang"
            | "lang"
            | "agent.provider"
            | "agent.model"
            | "agent.thinking"
            | "models.favorites"
            | "sidebar.view"
            | "sidebar.groups"
            | "sidebar.attention"
    ) {
        return true;
    }
    PREFIXES
        .iter()
        .any(|p| key.strip_prefix(p).is_some_and(|r| !r.is_empty()))
}

/// The shared settings kept one per item (a project, a thread, a folder): the key is the prefix and the item's id.
const PREFIXES: &[&str] = &[
    "notify.",
    "sidebar.pin.",
    "sidebar.group.of.",
    "sidebar.group.name.",
    "sidebar.group.pick.",
    "sidebar.archived.",
    "sidebar.fold.",
    "sidebar.folder.def.",
    "sidebar.folder.name.",
    "sidebar.folder.fold.",
    "project.icon.",
    "project.color.",
    "project.pick.",
];

/// The kind of shared setting `key` is: its per-item prefix (`sidebar.pin.`), or the key itself when it stands alone (`ui.theme`).
pub fn family(key: &str) -> &str {
    PREFIXES.iter().copied().find(|p| key.starts_with(p)).unwrap_or(key)
}

/// Validate a shared setting's value before accepting it from a peer (same rules as `setting.set`).
pub fn value_ok(key: &str, value: &str) -> bool {
    if value.len() > MAX_VAL_LEN {
        return false;
    }
    if key == crate::push::QUIET {
        return value.is_empty() || value == "off" || crate::push::window(value).is_some();
    }
    if key == crate::push::DESK_TIMEOUT {
        return crate::push::desk_timeout_ok(value);
    }
    if key == crate::push::SOUND_VOLUME {
        return crate::push::sound_volume_ok(value);
    }
    if key == crate::push::QUIET_URGENT
        || matches!(
            key,
            crate::push::CAT_NEEDS
                | crate::push::CAT_MAILROOM
                | crate::push::CAT_TURNS
                | crate::push::CAT_SETTLED
                | crate::push::CAT_SWARM
                | crate::push::CAT_SYSTEM
                | crate::push::CAT_REMINDERS
                | crate::push::CAT_ALL
        )
    {
        return matches!(value, "" | "on" | "off");
    }
    if key == crate::settings::models::FAVORITES_KEY {
        return crate::settings::models::favorites_value_ok(value);
    }
    true
}

/// Only a local choice advances the stamp it has seen. A peer or backup
/// must compete with its original stamp, even when its clock is behind.
pub(crate) fn stamp_choices(hub: &Hub, batch: &mut [Value]) {
    let mut seen = None;
    for event in batch {
        if event["$"] != "SettingSet" { continue }
        let Some(key) = event["key"].as_str().filter(|k| is_shared(k)) else { continue };
        let entries = seen.get_or_insert_with(|| collect(hub));
        if let Some(last) = entries.get_mut(key) {
            last.at = event["at"].as_u64().unwrap_or(0).max(last.at.saturating_add(1));
            event["at"] = json!(last.at);
        }
    }
}

/// Pure LWW merge: returns the `SettingSet` events needed to bring `local` up to date with `remote`.
pub fn merge(
    local: &BTreeMap<String, Entry>,
    remote: &BTreeMap<String, Entry>,
) -> Vec<Value> {
    let mut out = Vec::new();
    for (key, rem) in remote {
        if !is_shared(key) || !value_ok(key, &rem.value) {
            continue;
        }
        let take = match local.get(key) {
            None => true,
            Some(cur) => {
                // A newer choice of the same value must still beat an offline edit.
                rem.at > cur.at || (rem.at == cur.at && rem.value > cur.value)
            }
        };
        if take {
            out.push(json!({
                "$": "SettingSet",
                "key": key,
                "value": rem.value,
                "at": rem.at,
            }));
        }
    }
    let effective = |k: &str| -> (String, u64) {
        if let Some(ev) = out.iter().find(|e| e["key"].as_str() == Some(k)) {
            return (
                ev["value"].as_str().unwrap_or("").to_string(),
                ev["at"].as_u64().unwrap_or(0),
            );
        }
        local
            .get(k)
            .map(|e| (e.value.clone(), e.at))
            .unwrap_or_default()
    };
    let (eff_prov_raw, eff_prov_at) = effective("agent.provider");
    let eff_prov = if eff_prov_raw.is_empty() { "claude" } else { eff_prov_raw.as_str() };
    let (eff_model, eff_model_at) = effective("agent.model");
    let info = crate::settings::models::info_value();
    if !eff_model.is_empty()
        && !crate::settings::models::model_compatible(eff_prov, &eff_model, Some(&info))
    {
        out.retain(|e| e["key"].as_str() != Some("agent.model"));
        if local.get("agent.model").is_some_and(|e| {
            !e.value.is_empty()
                && !crate::settings::models::model_compatible(eff_prov, &e.value, Some(&info))
        }) {
            out.push(json!({
                "$": "SettingSet",
                "key": "agent.model",
                "value": "",
                "at": eff_prov_at.max(eff_model_at),
            }));
        }
    }
    out
}

#[derive(Default, Serialize, Deserialize)]
struct Cached {
    lines: usize,
    entries: BTreeMap<String, Entry>,
    #[serde(skip)]
    saved_lines: usize,
    #[serde(skip)]
    loaded: bool,
}

fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

pub(crate) fn ckpt_stamp() -> u64 {
    static STAMP: OnceLock<u64> = OnceLock::new();
    *STAMP.get_or_init(|| {
        let mut h = crate::ckpt::fnv(b"settings_sync:v1");
        for k in [
            "ui.theme",
            "theme",
            "ui.lang",
            "lang",
            "agent.provider",
            "agent.model",
            "agent.thinking",
            "models.favorites",
            "sidebar.view",
            "sidebar.groups",
            "sidebar.attention",
        ] {
            h ^= crate::ckpt::fnv(k.as_bytes()).rotate_left(7);
        }
        for p in PREFIXES {
            h ^= crate::ckpt::fnv(p.as_bytes()).rotate_left(13);
        }
        h
    })
}

fn ckpt_path(hub: &Hub) -> PathBuf {
    crate::ckpt::dir(hub.store.path()).join("settings-sync.json")
}

/// Incrementally collect all allowlisted shared settings (including empty-value clears) from `hub.store`.
/// Restores from `<home>/ckpt/settings-sync.json` on warm start and scans only unseen lines in chunked
/// `store.range` reads (never per-line `store.get`), preserving exact LWW `at` timestamps and empty-value clears.
pub fn collect(hub: &Hub) -> BTreeMap<String, Entry> {
    const CHUNK: usize = 4096;
    const SAVE_DELTA: usize = 5_000;
    let total = hub.store.len();
    let stamp = ckpt_stamp();
    let path = ckpt_path(hub);
    let mut map = cache().lock().unwrap();
    let entry = map.entry(hub.cfg.home.clone()).or_default();
    if !entry.loaded {
        entry.loaded = true;
        if let Some(mut restored) =
            crate::ckpt::load_json::<Cached>(&path, &hub.store, stamp, |c| c.lines)
        {
            restored.saved_lines = restored.lines;
            restored.loaded = true;
            *entry = restored;
        }
    }
    if entry.lines > total {
        entry.lines = 0;
        entry.saved_lines = 0;
        entry.entries.clear();
    }
    let mut changed = false;
    let mut at = entry.lines;
    while at < total {
        let to = (at + CHUNK).min(total);
        let Ok(lines) = hub.store.range(at, to) else {
            break;
        };
        if lines.is_empty() {
            break;
        }
        for line in &lines {
            if !line.contains("\"SettingSet\"") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if v["$"] != "SettingSet" {
                continue;
            }
            let key = v["key"].as_str().unwrap_or("");
            if !is_shared(key) {
                continue;
            }
            let value = v["value"].as_str().unwrap_or("").to_string();
            let ts = v["at"].as_u64().unwrap_or(0);
            let next = Entry { value, at: ts };
            if entry.entries.get(key) != Some(&next) {
                entry.entries.insert(key.to_string(), next);
                changed = true;
            }
        }
        at += lines.len();
    }
    entry.lines = at;
    if entry.lines > 0
        && !crate::copy::on()
        && (entry.saved_lines == 0
            || entry.lines >= entry.saved_lines.saturating_add(SAVE_DELTA)
            || (changed && entry.lines >= 256))
    {
        crate::ckpt::save_json(&path, &hub.store, entry.lines, stamp, entry);
        entry.saved_lines = entry.lines;
    }
    entry.entries.clone()
}

pub(crate) fn parse_entries(v: &Value) -> BTreeMap<String, Entry> {
    let mut out = BTreeMap::new();
    let Some(obj) = v.as_object() else {
        return out;
    };
    for (k, val) in obj.iter().take(MAX_ENTRIES) {
        if !is_shared(k) {
            continue;
        }
        let Some(value) = val.get("value").and_then(Value::as_str) else {
            continue;
        };
        let at = val.get("at").and_then(Value::as_u64).unwrap_or(0);
        if value_ok(k, value) {
            out.insert(
                k.clone(),
                Entry {
                    value: value.to_string(),
                    at,
                },
            );
        }
    }
    out
}

pub(crate) async fn apply_remote(hub: &Arc<Hub>, remote: &BTreeMap<String, Entry>) -> Result<usize, String> {
    let local = collect(hub);
    let events = merge(&local, remote);
    if events.is_empty() {
        return Ok(0);
    }
    let n = events.len();
    hub.commit_many(&events)
        .await
        .map_err(|e| format!("{e:#}"))?;
    Ok(n)
}

/// Owning/receiving side of `settings.sync` on `/far/rpc` (signed owner-only link).
pub async fn serve(hub: &Arc<Hub>, p: &Value) -> Value {
    if let Some(hash)=p["digest"].as_str(){
        if super::quiet::digest(&json!(collect(hub)))==hash{
            return json!({"t":"reply","ok":true,"result":{"same":true}})
        }
        return json!({"t":"reply","ok":true,"result":{"same":false}})
    }
    let remote = parse_entries(&p["entries"]);
    if let Err(error) = apply_remote(hub, &remote).await {
        return json!({"t":"reply","ok":false,"error":error});
    }
    let mine = collect(hub);
    json!({"t":"reply","ok":true,"result":{"entries":mine}})
}

/// Exchange shared settings with one linked owner machine.
pub async fn sync_with(hub: &Arc<Hub>, link: &str) -> Result<usize, String> {
    if crate::copy::on() || link.is_empty() {
        return Ok(0);
    }
    let mine = collect(hub);
    use super::quiet::{Plan,Poll,Action,digest};
    let hash=digest(&json!(mine));
    let plan=Plan::for_peer(&hub.cfg.home,link,Poll::Settings,hash.clone());
    if plan.action==Action::Skip {return Ok(0)}
    if plan.action==Action::Check {
        let (status,text)=hub.far_raw_paired(link,"settings.sync",&json!({"digest":hash})).await;
        if status==200 && serde_json::from_str::<Value>(&text).is_ok_and(|v|v["ok"]==true && v["result"]["same"]==true){
            plan.ack(Value::Null);return Ok(0)
        }
    }
    let (code, body) = hub
        .far_raw_paired(link, "settings.sync", &json!({"entries": mine}))
        .await;
    if crate::net::rpc::unavailable(code) || code == 501 || code == 403 {
        return Ok(0);
    }
    if code != 200 {
        return Err(format!("settings.sync to {link}: {code}"));
    }
    let reply: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if reply["ok"] != true {
        return Err(reply["error"]
            .as_str()
            .unwrap_or("invalid settings.sync reply")
            .to_string());
    }
    let remote = parse_entries(&reply["result"]["entries"]);
    let n=apply_remote(hub, &remote).await?;
    if mine==remote && reply["result"]["entries"].is_object(){plan.ack(Value::Null)}
    Ok(n)
}

/// Trigger an immediate sync pass after a local allowlisted `setting.set` write.
pub fn push_now(hub: Arc<Hub>) {
    if crate::copy::on() {
        return;
    }
    // and the person's Enterprise backup, once the changes settle (net/settings_backup.rs)
    super::settings_backup::changed(hub.clone());
    tokio::spawn(async move {
        let mut links: Vec<String> = hub
            .far_machines()
            .into_iter()
            .map(|(id, _, _)| id)
            .collect();
        let home: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default())
            .unwrap_or(Value::Null);
        if let Some(hl) = home["link"].as_str().filter(|s| !s.is_empty()) {
            if !links.iter().any(|l| l == hl) {
                links.push(hl.to_string());
            }
        }
        for link in links {
            let _ = sync_with(&hub, &link).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hub::Cfg, presenter::Canned};

    async fn start(tag: &str) -> (crate::plat::tmp::TempDir, Arc<Hub>) {
        let dir = crate::plat::tmp::dir(&format!("settings-sync-{tag}"));
        let hub = Hub::start(
            Cfg {
                home: dir.to_path_buf(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(Canned { reply: json!({}) }),
        )
        .await
        .unwrap();
        (dir, hub)
    }

    #[test]
    fn allowlist_includes_approved_categories_and_excludes_local_and_secrets() {
        for k in [
            "ui.theme",
            "theme",
            "ui.lang",
            "lang",
            "notify.quiet",
            "notify.quiet.urgent",
            "notify.all",
            "notify.ask",
            "agent.provider",
            "agent.model",
            "agent.thinking",
            "models.favorites",
            "sidebar.view",
            "sidebar.groups",
            "sidebar.attention",
            "sidebar.pin.github.com/org/repo",
            "sidebar.group.of.github.com/org/repo",
            "sidebar.group.name.custom:hw",
            "sidebar.group.pick.custom:hw",
            "sidebar.archived.github.com/org/repo",
            "sidebar.fold.github.com/org/repo",
            "project.icon.p1",
            "project.color.p1",
            "project.pick.p1",
        ] {
            assert!(is_shared(k), "expected shared: {k}");
        }
        for k in [
            "",
            "project.link.p1",
            "machine.id",
            "peer.own.x",
            "home.at",
            "home.here",
            "accounts.claude",
            "account.thread.t1.claude",
            "push.apns.key",
            "push.book",
            "ring.front",
            "ring.front.link",
            "kicad.embed.pane",
            "layout:p1",
            "probe:x",
            "restart.continue",
            "update.channel",
            "sandbox.id",
            "launch.input.t1",
            "tok.secret",
            "notify.",
            "sidebar.pin.",
            "project.icon.",
        ] {
            assert!(!is_shared(k), "expected local-only: {k}");
        }
    }

    #[test]
    fn newer_matching_choice_beats_an_intermediate_offline_edit() {
        let theme = |value: &str, at| BTreeMap::from([(
            "ui.theme".to_string(), Entry { value: value.to_string(), at },
        )]);
        let latest = theme("dark", 30);
        let events = merge(&theme("dark", 10), &latest);
        assert_eq!(events.len(), 1);
        let seen = theme("dark", events[0]["at"].as_u64().unwrap());
        assert_eq!(seen, latest);
        assert!(merge(&seen, &theme("light", 20)).is_empty());
        assert!(merge(&seen, &latest).is_empty());
    }

    #[test]
    fn merge_uses_last_write_wins_and_propagates_clears() {
        let mut local = BTreeMap::new();
        local.insert("ui.theme".into(), Entry { value: "dark".into(), at: 100 });
        local.insert("ui.lang".into(), Entry { value: "en".into(), at: 200 });
        local.insert("sidebar.pin.org/repo".into(), Entry { value: "100".into(), at: 100 });

        let mut remote = BTreeMap::new();
        remote.insert("ui.theme".into(), Entry { value: "light".into(), at: 150 }); // newer wins
        remote.insert("ui.lang".into(), Entry { value: "ja".into(), at: 150 }); // older ignored
        remote.insert("sidebar.pin.org/repo".into(), Entry { value: "".into(), at: 120 }); // clear wins
        remote.insert("agent.model".into(), Entry { value: "opus".into(), at: 50 }); // missing locally -> taken
        remote.insert("models.favorites".into(), Entry { value: r#"["claude/opus"]"#.into(), at: 60 }); // valid -> taken
        remote.insert("machine.id".into(), Entry { value: "evil".into(), at: 999 }); // not allowlisted -> ignored
        remote.insert("solidcraft.runtime".into(), Entry { value: "/opt/sc".into(), at: 999 }); // machine-local -> ignored
        remote.insert("editor.solidcraft.pane".into(), Entry { value: "open".into(), at: 999 }); // machine-local -> ignored
        remote.insert("notify.quiet".into(), Entry { value: "not-a-window".into(), at: 999 }); // invalid -> ignored

        assert!(!is_shared("solidcraft.runtime"));
        assert!(!is_shared("editor.solidcraft.pane"));
        assert!(!is_shared("solidcraft.last_path"));

        let evs = merge(&local, &remote);
        assert_eq!(evs.len(), 4, "{evs:?}");
        assert!(evs.iter().any(|e| e["key"] == "ui.theme" && e["value"] == "light" && e["at"] == 150));
        assert!(evs.iter().any(|e| e["key"] == "sidebar.pin.org/repo" && e["value"] == "" && e["at"] == 120));
        assert!(evs.iter().any(|e| e["key"] == "agent.model" && e["value"] == "opus" && e["at"] == 50));
        assert!(evs.iter().any(|e| e["key"] == "models.favorites" && e["value"] == r#"["claude/opus"]"# && e["at"] == 60));
        assert!(!value_ok("models.favorites", "not-json"));
        assert!(value_ok("models.favorites", ""));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn r128_seen_choice_can_be_changed_on_the_slower_hub() {
        use crate::api::{Caller, RpcHandler};
        let (_da, a) = start("ahead").await;
        let (_db, b) = start("behind").await;
        let set = crate::settings::set::SettingSet { agents: None };
        let who = Caller { gen: "1".into(), client: 1 };
        for skew in [180, 3600, 86400] {
            let at = crate::hub::now_ms() / 1000 + skew;
            a.commit_many(&[json!({"$":"SettingSet","key":"ui.theme","value":"light","at":at})]).await.unwrap();
            let backup = collect(&a);
            apply_remote(&b, &backup).await.unwrap();
            assert_eq!(b.setting("ui.theme").await.as_deref(), Some("light"));
            let reply = set.call(&b, &who, &json!(1), "setting.set", &json!({"key":"ui.theme","value":"dark"})).await;
            assert_eq!(reply[0]["ok"], true);
            assert_eq!(collect(&b)["ui.theme"].at, at + 1);
            let reply = serve(&a, &json!({"entries":collect(&b)})).await;
            apply_remote(&b, &parse_entries(&reply["result"]["entries"])).await.unwrap();
            for hub in [&a, &b] {
                assert_eq!(apply_remote(hub, &backup).await.unwrap(), 0);
                assert_eq!(hub.setting("ui.theme").await.as_deref(), Some("dark"));
            }
            assert_eq!(apply_remote(&a, &collect(&b)).await.unwrap(), 0);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_settings_sync_round_trip_and_offline_catchup() {
        let (_da, a) = start("a").await;
        let (_db, b) = start("b").await;

        a.commit_many(&[
            json!({"$":"SettingSet","key":"ui.theme","value":"light","at":10}),
            json!({"$":"SettingSet","key":"notify.quiet","value":"22:00-07:00","at":10}),
            json!({"$":"SettingSet","key":"models.favorites","value":r#"["claude/opus","codex/gpt-6"]"#,"at":10}),
            json!({"$":"SettingSet","key":"machine.id","value":"m-a","at":10}),
        ])
        .await
        .unwrap();
        b.commit_many(&[
            json!({"$":"SettingSet","key":"ui.lang","value":"ja","at":20}),
            json!({"$":"SettingSet","key":"ui.theme","value":"dark","at":5}), // older than A's 10
            json!({"$":"SettingSet","key":"machine.id","value":"m-b","at":20}),
        ])
        .await
        .unwrap();

        // A calls serve on B, then applies B's reply (exact mirror of sync_with over /far/rpc)
        let reply = serve(&b, &json!({"entries": collect(&a)})).await;
        assert_eq!(reply["ok"], true);
        let remote_from_b = parse_entries(&reply["result"]["entries"]);
        apply_remote(&a, &remote_from_b).await.unwrap();

        // Both hubs now converge on shared keys while keeping local-only machine.id untouched
        assert_eq!(a.setting("ui.theme").await.as_deref(), Some("light"));
        assert_eq!(b.setting("ui.theme").await.as_deref(), Some("light"));
        assert_eq!(a.setting("ui.lang").await.as_deref(), Some("ja"));
        assert_eq!(b.setting("ui.lang").await.as_deref(), Some("ja"));
        assert_eq!(b.setting("notify.quiet").await.as_deref(), Some("22:00-07:00"));
        assert_eq!(b.setting("models.favorites").await.as_deref(), Some(r#"["claude/opus","codex/gpt-6"]"#));
        assert_eq!(a.setting("machine.id").await.as_deref(), Some("m-a"));
        assert_eq!(b.setting("machine.id").await.as_deref(), Some("m-b"));

        // Offline edit on B (clearing notify.quiet + changing theme + clearing favorites at newer timestamp) catches up on next round
        b.commit_many(&[
            json!({"$":"SettingSet","key":"notify.quiet","value":"","at":30}),
            json!({"$":"SettingSet","key":"ui.theme","value":"dark","at":30}),
            json!({"$":"SettingSet","key":"models.favorites","value":"","at":30}),
        ])
        .await
        .unwrap();
        let reply2 = serve(&b, &json!({"entries": collect(&a)})).await;
        apply_remote(&a, &parse_entries(&reply2["result"]["entries"])).await.unwrap();
        assert_eq!(a.setting("notify.quiet").await, None);
        assert_eq!(a.setting("ui.theme").await.as_deref(), Some("dark"));
        assert_eq!(a.setting("models.favorites").await, None);
    }

}
