//! `setting.set`: a client writes one setting; the hub logs a SettingSet and every client hears it in the
//! log. `peer.own.*` is the hub's own; the telemetry keys go through the choice rules (telemetry.rs); `account.*` / `accounts.*` are
//! refused from a client. An empty value removes the setting.
use super::telemetry;
use crate::{api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::sync::Arc;

pub const ACCOUNT_GATE: &str = "This thread uses a named account. Use updated Backplane web or desktop to continue; your draft is preserved.";

static FAVORITES_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
fn favorites_lock() -> &'static tokio::sync::Mutex<()> {
    FAVORITES_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub struct SettingSet { pub agents: Option<Arc<crate::agents::Agents>> }
impl RpcHandler for SettingSet {
    fn methods(&self) -> &'static [&'static str] { &["setting.set", "keybinds.list", "keybinds.sync", "keybinds.set"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if _method.starts_with("keybinds.") {
                return vec![super::keybinds::handle(hub, id, _method, p).await];
            }
            if p["key"] == "keybinds" { return vec![json!({"t":"reply","id":id,"ok":false,"error":"Use keybinds.set"})] }
            let (key, value) = (p.get("key").and_then(Value::as_str).unwrap_or(""), p.get("value").and_then(Value::as_str).unwrap_or(""));
            if key == crate::agents::mcp::kicad_code::SETTING && !(value == "off" || value == "on" && crate::agents::mcp::pilot::SUPPORTED) {
                return vec![json!({"t":"reply","id":id,"ok":false,"error":"KiCad Code Mode needs on or off and a supported Linux hub"})]
            }
            if (key == "eda.backend" || key.starts_with(crate::files::kicad::project::PROJECT_SETTING_PREFIX)) && !matches!(value, "" | "auto" | "kicad" | "tscircuit") {
                return vec![json!({"t":"reply","id":id,"ok":false,"error":"Choose auto, kicad or tscircuit"})]
            }
            if key.starts_with("account.") || key.starts_with("accounts.") { return vec![json!({"t":"reply","id":id,"ok":false,"error":ACCOUNT_GATE})] }
            if crate::push::reserved(key) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that setting is the hub's own"})] }
            // quiet hours are a window the push gate can read, or off; urgent is on or off: a value it could not read would silently turn the respect off
            if key == crate::push::QUIET && !(value.is_empty() || value == "off" || crate::push::window(value).is_some()) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"quiet hours are HH:MM-HH:MM, or off"})] }
            if key == crate::push::QUIET_URGENT && !matches!(value, "" | "on" | "off") { return vec![json!({"t":"reply","id":id,"ok":false,"error":"urgent is on or off"})] }
            if key == "tray.enabled" && !matches!(value, "" | "on" | "off") { return vec![json!({"t":"reply","id":id,"ok":false,"error":"tray.enabled is on or off"})] }
            if key == crate::agents::budget::ENABLED_KEY && !matches!(value, "" | "on" | "off") { return vec![json!({"t":"reply","id":id,"ok":false,"error":"limits.budgets is on or off"})] }
            if matches!(key, "update.silent.app" | "update.silent.providers" | "update.silent.peers") && !matches!(value, "" | "on" | "off") { return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{key} is on or off")})] }
            // the sandbox: a profile that is one, and no folder an agent must never be given (agents/sandbox/policy.rs), whichever client asks
            if key.starts_with("sandbox.") { let home = std::path::PathBuf::from(crate::plat::dirs::home().unwrap_or_default()); if let Err(e) = crate::agents::sandbox::policy::validate_setting(key, value, &home) { return vec![json!({"t":"reply","id":id,"ok":false,"error":e})] } }
            if let Err(e) = crate::bots::focus_tools::validate_setting(key, value) { return vec![json!({"t":"reply","id":id,"ok":false,"error":e})] }
            if key == super::browser_start::KEY && !super::browser_start::storable(value) { return vec![json!({"t":"reply","id":id,"ok":false,"error":super::browser_start::BAD})] }
            if key == super::models::FAVORITES_KEY && !super::models::favorites_value_ok(value) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"invalid models.favorites"})] }
            if key.starts_with("peer.own.") { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that setting is the hub's own"})] }
            // a zone is only right once its rule is known: person.tz goes through zone.set (settings/zone.rs), which looks the rule up and refuses a name that is not a zone
            if key == "person.tz" { if let Some(z) = hub.rpc_for("zone.set") { return z.call(hub, _who, id, "zone.set", &json!({"zone": value})).await } }
            if telemetry::reserved(key) { return vec![telemetry::legacy(hub, id, key, value).await] }
            let info = super::models::info_value();
            if key == "agent.model" && !value.is_empty() {
                let cur_prov = hub.setting("agent.provider").await.unwrap_or_default();
                let eff_prov = if cur_prov.is_empty() { "claude" } else { cur_prov.as_str() };
                if !super::models::model_compatible(eff_prov, value, Some(&info)) {
                    return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("model {value} is not compatible with provider {eff_prov}")})];
                }
            }
            let _fav_guard = if key == super::models::FAVORITES_KEY { Some(favorites_lock().lock().await) } else { None };
            let at = now_ms() / 1000;
            let mut batch = vec![json!({"$":"SettingSet","key":key,"value":value,"at":at})];
            if key == "agent.provider" {
                let prev_prov = hub.setting("agent.provider").await.unwrap_or_default();
                let cur_model = hub.setting("agent.model").await.unwrap_or_default();
                let prev_norm = if prev_prov.is_empty() { "claude" } else { prev_prov.as_str() };
                let next_norm = if value.is_empty() { "claude" } else { value };
                if !cur_model.is_empty() && (next_norm != prev_norm || !super::models::model_compatible(next_norm, &cur_model, Some(&info))) {
                    batch.push(json!({"$":"SettingSet","key":"agent.model","value":"","at":at}));
                }
            } else if key == "text.provider" {
                let prev_prov = hub.setting("text.provider").await.unwrap_or_default();
                let cur_model = hub.setting("text.model").await.unwrap_or_default();
                let prev_norm = if prev_prov.is_empty() { "claude" } else { prev_prov.as_str() };
                let next_norm = if value.is_empty() { "claude" } else { value };
                if !cur_model.is_empty() && (next_norm != prev_norm || !super::models::model_compatible(next_norm, &cur_model, Some(&info))) {
                    batch.push(json!({"$":"SettingSet","key":"text.model","value":"","at":at}));
                }
            } else if key == "fallback.add.provider" {
                let prev_prov = hub.setting("fallback.add.provider").await.unwrap_or_default();
                let cur_model = hub.setting("fallback.add.model").await.unwrap_or_default();
                if !cur_model.is_empty() && cur_model != "default" && (value != prev_prov || !super::models::model_compatible(value, &cur_model, Some(&info))) {
                    batch.push(json!({"$":"SettingSet","key":"fallback.add.model","value":"default","at":at}));
                }
            }
            // a write to either fallback setting closes the open settings proposals in the same batch (Proposal.invalidate)
            if let Some(a) = &self.agents { let open: Vec<(String, String)> = a.world().await.asks.iter().filter(|(_, k)| k.tool == super::proposal::TOOL).map(|(i, k)| (i.clone(), k.options.clone())).collect(); let extra = super::proposal::invalidate(&batch.clone(), &open, at); batch.extend(extra); batch = super::proposal::with_pending(a, batch, at).await; }
            match hub.commit_many(&batch).await {
                Ok(_) => {
                    if key == "eda.backend" { crate::files::kicad::project::set_backend(value); hub.bump_views(); }
                    if let Some(root) = key.strip_prefix(crate::files::kicad::project::PROJECT_SETTING_PREFIX) {
                        crate::files::kicad::project::set_project_backend(root, value);
                        hub.bump_views();
                    }
                    if key == super::autopush::KEY { super::autopush::changed(hub).await }
                    if key.starts_with("sandbox.") { hub.bump_views(); }
                    if matches!(key, "update.silent.app" | "update.silent.providers" | "update.silent.peers") {
                        if let Some(f) = crate::update::fleet::of(hub) { f.refresh_silent_status(hub).await; }
                    }
                    if crate::net::settings_sync::is_shared(key) { crate::net::settings_sync::push_now(hub.clone()) }
                    vec![json!({"t":"reply","id":id,"ok":true})]
                }
                Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})],
            }
        })
    }
}

/// Toggle or set a favorite `(provider, model)` entry in `models.favorites` and sync across connected devices.
pub struct ModelsFavoriteRpc;
impl RpcHandler for ModelsFavoriteRpc {
    fn methods(&self) -> &'static [&'static str] { &["models.favorite"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let provider = p.get("provider").and_then(Value::as_str).unwrap_or("");
            let model = p.get("model").and_then(Value::as_str).unwrap_or("");
            let on = p.get("on").and_then(Value::as_bool);
            let _fav_guard = favorites_lock().lock().await;
            let cur = hub.setting(super::models::FAVORITES_KEY).await.unwrap_or_default();
            let (next, starred, keys) = match super::models::toggle_favorite(&cur, provider, model, on) {
                Ok(v) => v,
                Err(why) => return vec![json!({"t":"reply","id":id,"ok":false,"error":why})],
            };
            if !super::models::favorites_value_ok(&next) {
                return vec![json!({"t":"reply","id":id,"ok":false,"error":"invalid models.favorites"})];
            }
            let at = now_ms() / 1000;
            match hub.commit_many(&[json!({"$":"SettingSet","key":super::models::FAVORITES_KEY,"value":next,"at":at})]).await {
                Ok(_) => {
                    crate::net::settings_sync::push_now(hub.clone());
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"starred":starred,"favorites":keys}})]
                }
                Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})],
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hub::Cfg, presenter::Canned};
    async fn start(home: &std::path::Path) -> Arc<Hub> {
        Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap()
    }
    async fn call(hub: &Arc<Hub>, m: &'static str, p: Value) -> Value {
        hub.register_rpc(Arc::new(SettingSet { agents: None })); hub.register_rpc(Arc::new(ModelsFavoriteRpc)); hub.register_rpc(Arc::new(telemetry::TelemetryRpc));
        let h = hub.rpc_for(m).unwrap(); h.call(hub, &Caller { gen: "1".into(), client: 1 }, &json!(5), m, &p).await.remove(0)
    }
    #[tokio::test(flavor="multi_thread",worker_threads=2)]
    async fn keybinds_persist_and_refuse_conflicting_edits(){
        let home=crate::plat::tmp::dir("keybinds-set");
        let hub=start(&home).await;
        let set=|key:&str|json!({"id":"new","key":key});
        assert_eq!(call(&hub,"keybinds.set",set("ctrl-alt-g")).await["ok"],true);
        assert_eq!(call(&hub,"keybinds.set",set("ctrl-k")).await["ok"],false);
        drop(hub);
        let hub=start(&home).await;
        let read=json!({"compact":true});
        assert_eq!(call(&hub,"keybinds.list",read.clone()).await["result"]["overrides"]["new"],"ctrl-alt-g");
        assert_eq!(call(&hub,"keybinds.set",json!({"id":"new"})).await["ok"],true);
        assert_eq!(call(&hub,"keybinds.list",read).await["result"]["overrides"],json!({}));
    }
    #[tokio::test(flavor="multi_thread",worker_threads=2)]
    async fn keybinds_import_once_and_refresh(){
        let home=crate::plat::tmp::dir("keybinds-import");
        let hub=start(&home).await;
        for k in ["ctrl-alt--","ctrl-alt-g"] {
            assert_eq!(call(&hub,"keybinds.set",json!({"import":{"new":k}})).await["ok"],true);
        }
        let data=call(&hub,"keybinds.sync",json!({})).await;
        assert_eq!(data["result"]["overrides"]["new"],"ctrl-alt--");
        assert_eq!(data["result"]["sync"]["SolidCraft"]["state"],"defaults");
        assert_eq!(call(&hub,"keybinds.set",json!({"reset":"All"})).await["ok"],true);
        assert_eq!(call(&hub,"keybinds.list",json!({"compact":true})).await["result"]["overrides"],json!({}));
    }
    #[tokio::test]
    async fn keybinds_swap_is_atomic_and_rechecks_the_owner(){
        let home=crate::plat::tmp::dir("keybinds-swap");
        let hub=start(&home).await;
        let swap=json!({"id":"new","key":"ctrl-k","replace":"palette","swap":true});
        assert_eq!(call(&hub,"keybinds.set",swap.clone()).await["ok"],true);
        assert_eq!(call(&hub,"keybinds.set",swap).await["ok"],false);
        let current=call(&hub,"keybinds.list",json!({"compact":true})).await;
        assert_eq!(current["result"]["overrides"],json!({"palette":"secondary-n","new":"ctrl-k"}));
        let replace=json!({"id":"palette","key":"ctrl-k","replace":"new"});
        assert_eq!(call(&hub,"keybinds.set",replace).await["ok"],true);
        assert_eq!(call(&hub,"keybinds.list",json!({"compact":true})).await["result"]["overrides"]["new"],"");
    }
    // the tour's Skip: the app sends setting.set onboard.done=1 (and onboard.uber=1); it must be answered, logged and still there after a restart
    #[tokio::test(flavor = "multi_thread")] async fn the_tours_skip_is_answered_logged_and_survives_a_restart() {
        let home = crate::plat::tmp::dir("set-skip");
        let hub = start(&home).await;
        for k in ["onboard.done", "onboard.uber"] { let r = call(&hub, "setting.set", json!({"key":k,"value":"1"})).await; assert_eq!(r, json!({"t":"reply","id":5,"ok":true})); }
        assert_eq!(hub.setting("onboard.done").await.as_deref(), Some("1"));
        let log = std::fs::read_to_string(home.join("events.jsonl")).unwrap();
        assert!(log.contains("\"key\":\"onboard.done\",\"value\":\"1\"") && log.contains("\"key\":\"onboard.uber\""), "{log}");
        drop(hub);
        let again = start(&home).await;
        assert_eq!(again.setting("onboard.done").await.as_deref(), Some("1"), "the tour does not come back");
        // the hub's own and the account keys are refused, not written
        assert_eq!(call(&again, "setting.set", json!({"key":"peer.own.x","value":"1"})).await["ok"], false);
        assert_eq!(call(&again, "setting.set", json!({"key":"account.thread.t1.claude","value":"x"})).await["error"], ACCOUNT_GATE);
        // an empty value removes
        call(&again, "setting.set", json!({"key":"onboard.done","value":""})).await; assert_eq!(again.setting("onboard.done").await, None);
        // the telemetry answer: Off applies at once and is remembered
        let r = call(&again, "telemetry.choice", json!({"value":"off","expected":"","decision":"d1","popup":true})).await;
        assert_eq!(r["ok"], true); assert_eq!(again.setting("telemetry.share").await.as_deref(), Some("off")); assert_eq!(again.setting("telemetry.asked").await.as_deref(), Some("1"));
    }

    // setting.set person.tz is zone.set: the rule is looked up and stored with the zone, a name that is no zone is refused and nothing is written
    #[tokio::test(flavor = "multi_thread")] async fn setting_set_person_tz_resolves_the_rule_like_zone_set() {
        let home = crate::plat::tmp::dir("set-tz");
        let hub = start(&home).await; hub.register_rpc(Arc::new(super::super::zone::ZoneRpc));
        let r = call(&hub, "setting.set", json!({"key":"person.tz","value":"Not/AZone"})).await; assert_eq!(r["ok"], false, "{r}"); assert_eq!(hub.setting("person.tz").await, None);
        let r = call(&hub, "setting.set", json!({"key":"person.tz","value":"Asia/Tokyo"})).await;
        if r["ok"] == true { assert_eq!(hub.setting("person.tz").await.as_deref(), Some("Asia/Tokyo")); assert_eq!(hub.setting("tz.rule.Asia/Tokyo").await.as_deref(), Some("JST-9"), "the rule came with the zone") }
        else { assert!(r["error"].as_str().unwrap().contains("time zone"), "no zoneinfo on this machine: {r}"); assert_eq!(hub.setting("person.tz").await, None) }
        let r = call(&hub, "setting.set", json!({"key":"person.tz","value":""})).await; assert_eq!(r["ok"], true); assert_eq!(hub.setting("person.tz").await, None);
    }

    // slim's `private` scenario: a client writes a turn's input; the JS hub logs it whole and sends it blank
    #[tokio::test(flavor = "multi_thread")] async fn a_turn_input_written_by_a_client_is_logged_whole_and_goes_out_blank() {
        let home = crate::plat::tmp::dir("set-input");
        std::fs::write(home.join("events.jsonl"), "{\"$\":\"SettingSet\",\"key\":\"launch.input.t1\",\"value\":\"PRIVLAUNCH-0004 a turn input\",\"at\":1}\n").unwrap();
        let hub = start(&home).await;
        let mut rx = hub.frames.subscribe();
        for k in ["launch.input.t1", "fallback.input.t1", "ride.t1"] {
            let r = call(&hub, "setting.set", json!({"key":k,"value":format!("PRIVLIVE-0007 live for {k}")})).await; assert_eq!(r["ok"], true);
            assert_eq!(hub.setting(k).await.unwrap(), format!("PRIVLIVE-0007 live for {k}"), "the log keeps the value: {k}");
        }
        let log = std::fs::read_to_string(home.join("events.jsonl")).unwrap();
        assert_eq!(log.matches("PRIVLIVE-0007").count(), 3, "three events in the log, value whole: {log}");
        // a client's frame holds the value blank (Hub::wire_item)
        let line = log.lines().find(|l| l.contains("launch.input.t1") && l.contains("PRIVLIVE")).unwrap();
        assert_eq!(Hub::wire_item(line).unwrap()["value"], "", "blank on the wire");
        // clearing it is an event too, and an empty value over nothing is not 'no change' for these keys (they are kept blank, not removed, in the log)
        assert_eq!(call(&hub, "setting.set", json!({"key":"launch.input.t9","value":""})).await["ok"], true);
        assert!(std::fs::read_to_string(home.join("events.jsonl")).unwrap().contains("\"key\":\"launch.input.t9\",\"value\":\"\""), "an empty write is logged");
        let _ = rx.try_recv(); let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test(flavor = "multi_thread")] async fn provider_change_clears_stale_model_and_incompatible_agent_model_is_refused() {
        let home = crate::plat::tmp::dir("set-prov-model");
        let hub = start(&home).await;
        assert_eq!(call(&hub, "setting.set", json!({"key":"agent.provider","value":"claude"})).await["ok"], true);
        assert_eq!(call(&hub, "setting.set", json!({"key":"agent.model","value":"opus"})).await["ok"], true);
        assert_eq!(hub.setting("agent.model").await.as_deref(), Some("opus"));

        // Switching agent.provider to codex clears agent.model atomically
        assert_eq!(call(&hub, "setting.set", json!({"key":"agent.provider","value":"codex"})).await["ok"], true);
        assert_eq!(hub.setting("agent.provider").await.as_deref(), Some("codex"));
        assert_eq!(hub.setting("agent.model").await, None);

        // Trying to set a Claude model while agent.provider is codex is refused
        let bad = call(&hub, "setting.set", json!({"key":"agent.model","value":"opus"})).await;
        assert_eq!(bad["ok"], false, "{bad}");
        assert!(bad["error"].as_str().unwrap_or("").contains("not compatible"), "{bad}");
        assert_eq!(hub.setting("agent.model").await, None);

        // Switching text.provider clears stale text.model
        assert_eq!(call(&hub, "setting.set", json!({"key":"text.provider","value":"claude"})).await["ok"], true);
        assert_eq!(call(&hub, "setting.set", json!({"key":"text.model","value":"haiku"})).await["ok"], true);
        assert_eq!(call(&hub, "setting.set", json!({"key":"text.provider","value":"codex"})).await["ok"], true);
        assert_eq!(hub.setting("text.model").await, None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test(flavor = "multi_thread")] async fn models_favorite_toggles_persists_across_restart_and_validates() {
        let home = crate::plat::tmp::dir("set-favs");
        let hub = start(&home).await;

        assert_eq!(call(&hub, "setting.set", json!({"key":"models.favorites","value":"not-json"})).await["ok"], false);
        assert_eq!(call(&hub, "models.favorite", json!({"provider":"","model":"opus"})).await["ok"], false);

        let r1 = call(&hub, "models.favorite", json!({"provider":"@Claude","model":"opus"})).await;
        assert_eq!(r1["ok"], true);
        assert_eq!(r1["result"], json!({"starred":true,"favorites":["claude/opus"]}));

        let r2 = call(&hub, "models.favorite", json!({"provider":"codex","model":"gpt-6","on":true})).await;
        assert_eq!(r2["ok"], true);
        assert_eq!(r2["result"], json!({"starred":true,"favorites":["claude/opus","codex/gpt-6"]}));
        assert_eq!(hub.setting("models.favorites").await.as_deref(), Some(r#"["claude/opus","codex/gpt-6"]"#));

        drop(hub);
        let again = start(&home).await;
        assert_eq!(again.setting("models.favorites").await.as_deref(), Some(r#"["claude/opus","codex/gpt-6"]"#));

        let r3 = call(&again, "models.favorite", json!({"provider":"claude","model":"opus"})).await;
        assert_eq!(r3["result"], json!({"starred":false,"favorites":["codex/gpt-6"]}));
        let r4 = call(&again, "models.favorite", json!({"provider":"codex","model":"gpt-6","on":false})).await;
        assert_eq!(r4["result"], json!({"starred":false,"favorites":[]}));
        assert_eq!(again.setting("models.favorites").await, None);

        // Concurrent toggles serialize without overwriting each other
        let (c1, c2) = tokio::join!(
            call(&again, "models.favorite", json!({"provider":"claude","model":"opus","on":true})),
            call(&again, "models.favorite", json!({"provider":"codex","model":"gpt-6","on":true})),
        );
        assert_eq!(c1["ok"], true);
        assert_eq!(c2["ok"], true);
        let saved = crate::settings::models::parse_favorite_keys(&again.setting("models.favorites").await.unwrap_or_default());
        assert_eq!(saved.len(), 2, "{saved:?}");
        assert!(saved.contains(&"claude/opus".to_string()) && saved.contains(&"codex/gpt-6".to_string()), "{saved:?}");
    }

    #[tokio::test(flavor = "multi_thread")] async fn tray_enabled_validates_and_persists_across_restart() {
        let home = crate::plat::tmp::dir("set-tray");
        let hub = start(&home).await;
        assert_eq!(call(&hub, "setting.set", json!({"key":"tray.enabled","value":"maybe"})).await["ok"], false);
        assert_eq!(call(&hub, "setting.set", json!({"key":"tray.enabled","value":"off"})).await["ok"], true);
        assert_eq!(hub.setting("tray.enabled").await.as_deref(), Some("off"));
        drop(hub);
        let again = start(&home).await;
        assert_eq!(again.setting("tray.enabled").await.as_deref(), Some("off"), "tray.enabled=off survives hub restart");
        assert_eq!(call(&again, "setting.set", json!({"key":"tray.enabled","value":"on"})).await["ok"], true);
        assert_eq!(again.setting("tray.enabled").await.as_deref(), Some("on"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test(flavor = "multi_thread")] async fn limits_budgets_validates_and_persists_across_restart() {
        let home = crate::plat::tmp::dir("set-limits-budgets");
        let hub = start(&home).await;
        assert_eq!(call(&hub, "setting.set", json!({"key":"limits.budgets","value":"maybe"})).await["ok"], false);
        assert_eq!(call(&hub, "setting.set", json!({"key":"limits.budgets","value":"off"})).await["ok"], true);
        assert_eq!(hub.setting("limits.budgets").await.as_deref(), Some("off"));
        drop(hub);
        let again = start(&home).await;
        assert_eq!(again.setting("limits.budgets").await.as_deref(), Some("off"), "limits.budgets=off survives hub restart");
        assert_eq!(call(&again, "setting.set", json!({"key":"limits.budgets","value":"on"})).await["ok"], true);
        assert_eq!(again.setting("limits.budgets").await.as_deref(), Some("on"));
        assert_eq!(call(&again, "setting.set", json!({"key":"limits.budgets","value":""})).await["ok"], true);
        assert_eq!(again.setting("limits.budgets").await, None);
        let _ = std::fs::remove_dir_all(&home);
    }
}
