//! `setting.set`: a client writes one setting; the hub logs a SettingSet and every client hears it in the
//! log. `peer.own.*` is the hub's own; the telemetry keys go through the choice rules (telemetry.rs); `account.*` / `accounts.*` are
//! refused from a client. An empty value removes the setting.
use super::telemetry;
use crate::agents::mcp::kicad_code;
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
            if key == kicad_code::SETTING && !kicad_code::SETTING_VALUES.contains(&value) {
                return vec![json!({"t":"reply","id":id,"ok":false,"error":"KiCad Code Mode needs on or off and a supported Linux hub"})]
            }
            if (key == "eda.backend" || key.starts_with(crate::files::kicad::project::PROJECT_SETTING_PREFIX)) && !matches!(value, "" | "auto" | "kicad" | "tscircuit") {
                return vec![json!({"t":"reply","id":id,"ok":false,"error":"Choose auto, kicad or tscircuit"})]
            }
            if key == "kicad.engine" && !matches!(value, "" | "auto" | "blood" | "legacy") {
                return vec![json!({"t":"reply","id":id,"ok":false,"error":"Choose auto, blood or legacy"})]
            }
            if key.starts_with("account.") || key.starts_with("accounts.") { return vec![json!({"t":"reply","id":id,"ok":false,"error":ACCOUNT_GATE})] }
            if crate::push::reserved(key) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that setting is the hub's own"})] }
            // quiet hours are a window the push gate can read, or off; urgent is on or off: a value it could not read would silently turn the respect off
            if key == crate::push::QUIET && !(value.is_empty() || value == "off" || crate::push::window(value).is_some()) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"quiet hours are HH:MM-HH:MM, or off"})] }
            if key == crate::push::QUIET_URGENT && !matches!(value, "" | "on" | "off") { return vec![json!({"t":"reply","id":id,"ok":false,"error":"urgent is on or off"})] }
            if key == crate::push::SOUND_VOLUME && !crate::push::sound_volume_ok(value) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"volume must be 0..100"})] }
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
            // An account star must never switch providers if the login has
            // expired since it was drawn. Validate before committing either.
            if let Some(account) = p.get("account").filter(|_| key == "agent.provider") {
                if !super::accounts_hub::is_granted(_who) || account["provider"] != value {
                    return vec![json!({"t":"reply","id":id,"ok":false,"error":ACCOUNT_GATE})]
                }
                let Some(event) = super::accounts::default_event(hub, account, at).await else {
                    return vec![json!({"t":"reply","id":id,"ok":false,"error":super::accounts::RECONNECT})]
                };
                batch.push(event);
            }
            if matches!(key, "agent.provider" | "text.provider") {
                let model_key = if key == "agent.provider" { "agent.model" } else { "text.model" };
                let prev_prov = hub.setting(key).await.unwrap_or_default();
                let cur_model = hub.setting(model_key).await.unwrap_or_default();
                let prev_norm = if prev_prov.is_empty() { "claude" } else { prev_prov.as_str() };
                let next_norm = if value.is_empty() { "claude" } else { value };
                if !cur_model.is_empty() && (next_norm != prev_norm || !super::models::model_compatible(next_norm, &cur_model, Some(&info))) {
                    batch.push(json!({"$":"SettingSet","key":model_key,"value":"","at":at}));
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
            crate::net::settings_sync::stamp_choices(hub, &mut batch);
            match hub.commit_many(&batch).await {
                Ok(_) => {
                    if key == "eda.backend" { crate::files::kicad::project::set_backend(value); hub.bump_views(); }
                    if key == "kicad.engine" { hub.bump_views(); }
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
            let mut batch = [json!({"$":"SettingSet","key":super::models::FAVORITES_KEY,"value":next,"at":at})];
            crate::net::settings_sync::stamp_choices(hub, &mut batch);
            match hub.commit_many(&batch).await {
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

}
