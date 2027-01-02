//! `setting.set`: a client writes one setting; the hub logs a SettingSet and every client hears it in the
//! log. The checks (`prepare`) and what follows a write (`applied`) are shared with settings proposals. `peer.own.*` is the hub's own; the telemetry keys go through the choice rules (telemetry.rs); `account.*` / `accounts.*` are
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

/// What a write of `key` to `value` puts in the log, or why it is refused, in words the person reads. The one check there is: `setting.set` (every
/// client's Settings) and an accepted settings proposal (proposal.rs) both come through here. `batch`: what the same commit writes before it (the
/// provider a default model goes with).
pub async fn prepare(hub: &Arc<Hub>, key: &str, value: &str, at: u64, batch: &[Value]) -> Result<Vec<Value>, String> {
    let no = |why: &str| Err(why.to_string());
    if key == kicad_code::SETTING && !kicad_code::SETTING_VALUES.contains(&value) { return no("KiCad Code Mode needs on or off and a supported Linux hub") }
    if key == crate::files::kicad::bloodroute::SETTING {
        if !matches!(value, "" | "on" | "off") { return no("Bloodroute is on or off") }
        if value == "on" && !crate::files::kicad::bloodroute::supported() { return no(crate::files::kicad::bloodroute::UNSUPPORTED) }
    }
    if (key == "eda.backend" || key.starts_with(crate::files::kicad::project::PROJECT_SETTING_PREFIX)) && !matches!(value, "" | "auto" | "kicad" | "tscircuit") { return no("Choose auto, kicad or tscircuit") }
    if key == "kicad.engine" && !matches!(value, "" | "auto" | "blood" | "legacy") { return no("Choose auto, blood or legacy") }
    if key.starts_with("account.") || key.starts_with("accounts.") { return no(ACCOUNT_GATE) }
    if crate::push::reserved(key) || key.starts_with("peer.own.") { return no("that setting is the hub's own") }
    // quiet hours are a window the push gate can read, or off; urgent is on or off: a value it could not read would silently turn the respect off
    if key == crate::push::QUIET && !(value.is_empty() || value == "off" || crate::push::window(value).is_some()) { return no("quiet hours are HH:MM-HH:MM, or off") }
    if key == crate::push::QUIET_URGENT && !matches!(value, "" | "on" | "off") { return no("urgent is on or off") }
    if key == crate::push::SOUND_VOLUME && !crate::push::sound_volume_ok(value) { return no("volume must be 0..100") }
    if key == "tray.enabled" && !matches!(value, "" | "on" | "off") { return no("tray.enabled is on or off") }
    if key == crate::agents::budget::ENABLED_KEY && !matches!(value, "" | "on" | "off") { return no("limits.budgets is on or off") }
    if matches!(key, "update.silent.app" | "update.silent.providers" | "update.silent.peers") && !matches!(value, "" | "on" | "off") { return Err(format!("{key} is on or off")) }
    if key == super::registry::WEB && !matches!(value, "" | "0" | "1") { return no("invalid access setting") }
    // the sandbox: a profile that is one, and no folder an agent must never be given (agents/sandbox/policy.rs), whichever client asks
    if key.starts_with("sandbox.") { let home = std::path::PathBuf::from(crate::plat::dirs::home().unwrap_or_default()); crate::agents::sandbox::policy::validate_setting(key, value, &home)?; }
    crate::bots::focus_tools::validate_setting(key, value)?;
    if key == super::browser_start::KEY && !super::browser_start::storable(value) { return no(super::browser_start::BAD) }
    if key == super::models::FAVORITES_KEY && !super::models::favorites_value_ok(value) { return no("invalid models.favorites") }
    // a zone is only right once its rule is known: settings/zone.rs looks the rule up and refuses a name that is not a zone
    if key == "person.tz" { return super::zone::set_events(hub, value, at).await }
    // telemetry is one recorded choice of five settings (telemetry.rs)
    if key == super::registry::TELEMETRY {
        if !matches!(value, "on" | "off") { return no("telemetry.share is on or off") }
        let s = telemetry::state(hub).await;
        return Ok(telemetry::changes(&s, value, &telemetry::fingerprint("", &s.token(), value, false), at))
    }
    let info = super::models::info_value();
    let held = |k: &'static str| async move {
        match batch.iter().rev().find(|e| e["$"] == "SettingSet" && e["key"] == k) { Some(e) => e["value"].as_str().unwrap_or("").to_string(), None => hub.setting(k).await.unwrap_or_default() }
    };
    let or_claude = |p: String| if p.is_empty() { "claude".to_string() } else { p };
    if key == "agent.model" && !value.is_empty() {
        let provider = or_claude(held("agent.provider").await);
        if !super::models::model_compatible(&provider, value, Some(&info)) { return Err(format!("model {value} is not compatible with provider {provider}")) }
    }
    let mut out = vec![json!({"$":"SettingSet","key":key,"value":value,"at":at})];
    if matches!(key, "agent.provider" | "text.provider") {
        let (provider_key, model_key) = if key == "agent.provider" { ("agent.provider", "agent.model") } else { ("text.provider", "text.model") };
        let (before, after) = (or_claude(held(provider_key).await), or_claude(value.to_string()));
        let model = held(model_key).await;
        if !model.is_empty() && (after != before || !super::models::model_compatible(&after, &model, Some(&info))) { out.push(json!({"$":"SettingSet","key":model_key,"value":"","at":at})) }
    } else if key == "fallback.add.provider" {
        let (before, model) = (held("fallback.add.provider").await, held("fallback.add.model").await);
        if !model.is_empty() && model != "default" && (value != before || !super::models::model_compatible(value, &model, Some(&info))) { out.push(json!({"$":"SettingSet","key":"fallback.add.model","value":"default","at":at})) }
    }
    Ok(out)
}

/// What follows once the log holds these settings: what each switch does beyond being kept, each once however many were written. Both writers
/// (`prepare`) call it, so a proposal the person accepts does what the same press in Settings does.
pub async fn applied(hub: &Arc<Hub>, written: &[(String, String)]) {
    let mut bump = false;
    for (key, value) in written {
        let (key, value) = (key.as_str(), value.as_str());
        if key == "eda.backend" { crate::files::kicad::project::set_backend(value); bump = true; }
        if let Some(root) = key.strip_prefix(crate::files::kicad::project::PROJECT_SETTING_PREFIX) { crate::files::kicad::project::set_project_backend(root, value); bump = true; }
        if key == "kicad.engine" || key.starts_with("sandbox.") { bump = true; }
        if key == crate::files::kicad::bloodroute::SETTING { bump = true; if value == "on" { crate::files::kicad::bloodroute::ensure(hub) } }
        if key == super::autopush::KEY { super::autopush::changed(hub).await }
        if key == crate::net::alwayson::other::STAYS_ON { crate::net::alwayson::other::load(hub).await }
        if key == super::registry::WEB && value != "1" { crate::net::devicespage::browsers_off(hub) }
        if key == super::registry::TELEMETRY { telemetry::changed(hub).await }
        // the tool servers' page is drawn from what they published last (mcpx, skillx)
        if key == crate::mcpx::svc::PCBPARTS_KEY || key == crate::agents::mcp::pilot::SETTING || key.starts_with("mcp.agents.") { if let Some(m) = crate::mcpx::svc::get() { m.publish().await } }
        if key.starts_with("skills.agents.") { if let Some(s) = crate::skillx::svc::get() { s.publish().await } }
    }
    if written.iter().any(|(k, _)| matches!(k.as_str(), "update.silent.app" | "update.silent.providers" | "update.silent.peers")) {
        if let Some(f) = crate::update::fleet::of(hub) { f.refresh_silent_status(hub).await; }
    }
    if bump { hub.bump_views(); }
    if written.iter().any(|(k, _)| crate::net::settings_sync::is_shared(k)) { crate::net::settings_sync::push_now(hub.clone()) }
}

pub struct SettingSet;
impl RpcHandler for SettingSet {
    fn methods(&self) -> &'static [&'static str] { &["setting.set", "keybinds.list", "keybinds.sync", "keybinds.set"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if _method.starts_with("keybinds.") {
                return vec![super::keybinds::handle(hub, id, _method, p).await];
            }
            if p["key"] == "keybinds" { return vec![json!({"t":"reply","id":id,"ok":false,"error":"Use keybinds.set"})] }
            let (key, value) = (p.get("key").and_then(Value::as_str).unwrap_or(""), p.get("value").and_then(Value::as_str).unwrap_or(""));
            let no = |why: String| vec![json!({"t":"reply","id":id,"ok":false,"error":why})];
            // a zone answers with its name, and an old client's telemetry write with the choice as it stands: theirs are other replies
            if key == "person.tz" { if let Some(z) = hub.rpc_for("zone.set") { return z.call(hub, _who, id, "zone.set", &json!({"zone": value})).await } }
            if telemetry::reserved(key) { return vec![telemetry::legacy(hub, id, key, value).await] }
            let _fav_guard = if key == super::models::FAVORITES_KEY { Some(favorites_lock().lock().await) } else { None };
            let at = now_ms() / 1000;
            let mut batch = match prepare(hub, key, value, at, &[]).await { Ok(b) => b, Err(e) => return no(e) };
            // An account star must never switch providers if the login has
            // expired since it was drawn. Validate before committing either.
            if let Some(account) = p.get("account").filter(|_| key == "agent.provider") {
                if !super::accounts_hub::is_granted(_who) || account["provider"] != value { return no(ACCOUNT_GATE.into()) }
                let Some(event) = super::accounts::default_event(hub, account, at).await else { return no(super::accounts::RECONNECT.into()) };
                batch.insert(1, event);
            }
            // (an open settings proposal that names what this writes is closed in the same batch: state/policy.rs)
            crate::net::settings_sync::stamp_choices(hub, &mut batch);
            match hub.commit_many(&batch).await {
                Ok(_) => { applied(hub, &[(key.to_string(), value.to_string())]).await; vec![json!({"t":"reply","id":id,"ok":true})] }
                Err(e) => no(format!("{e:#}")),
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
        hub.register_rpc(Arc::new(SettingSet)); hub.register_rpc(Arc::new(ModelsFavoriteRpc)); hub.register_rpc(Arc::new(telemetry::TelemetryRpc));
        let h = hub.rpc_for(m).unwrap(); h.call(hub, &Caller { gen: "1".into(), client: 1 }, &json!(5), m, &p).await.remove(0)
    }

    /// A client hands its own shortcuts to a hub that has none yet: Ctrl+, somebody gave to the privacy switch stays there, though it is the
    /// default of Settings now. A real double is still refused, and a key chosen for Settings is kept.
    #[tokio::test(flavor = "multi_thread")] async fn a_key_chosen_before_settings_had_it_is_taken_in() {
        for (mac, comma) in [(false, "ctrl-,"), (true, "super-,")] {
            let dir = crate::plat::tmp::dir("keybinds-import"); let hub = start(&dir).await;
            assert_eq!(call(&hub, "keybinds.list", json!({"compact": true})).await["result"]["initial"], true);
            let r = call(&hub, "keybinds.set", json!({"import": {"streamer": comma, "new": "secondary-k"}, "mac": mac})).await; assert_eq!(r["result"]["saved"], true, "{r}");
            let r = call(&hub, "keybinds.list", json!({"compact": true})).await; assert_eq!(r["result"]["overrides"], json!({"streamer": comma}), "{r}");
            let dir = crate::plat::tmp::dir("keybinds-import-both"); let hub = start(&dir).await;
            call(&hub, "keybinds.set", json!({"import": {"settings": comma, "streamer": comma}, "mac": mac})).await;
            let r = call(&hub, "keybinds.list", json!({"compact": true})).await; assert_eq!(r["result"]["overrides"], json!({"settings": comma}), "{r}");
        }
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
