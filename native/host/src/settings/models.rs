//! The `models` info key: the picker's models per agent, what is installed, and the labels.
//! Claude's list is built in and does not depend on an installed CLI; the other agents list what their CLI reports, so with no CLI
//! installed (a stand-in test hub, a fresh machine) they are empty. The hub's detection (models_probe.rs) replaces the built-in value
//! with what the machine's CLIs report (`set_live`); `info` and `all` answer the value in force.
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock, RwLock};

pub use super::model_compat::{model_compatible, sanitize_model};

/// Claude Code's aliases, for a CLI that cannot say its own list.
pub const CLAUDE: &[&str] = &["fable", "opus", "sonnet", "haiku"];

/// The detected info as detected, as served (with `accepts`), its `models.all`, the served info parsed, and `models.all` parsed, once the hub has detected (or read its cache), or a gateway
/// account's models were accepted; None: the built-in value.
static LIVE: RwLock<Option<(String, String, String, Arc<Value>, Arc<Value>)>> = RwLock::new(None);
/// The models Claude threads may run beyond the detected list: those of the hub's Claude gateway accounts (accounts_io.rs `GATEWAY`, `set_accepts`). The info in force carries
/// them as `accepts: {claude: [...]}` only when there are some, so every sanitizer (`model_compatible`) keeps a gateway thread's model; the picker never lists them
/// from there (a thread on the gateway gets its account's catalog, present/keys.rs `info_for_thread`).
static ACCEPTS: RwLock<Vec<String>> = RwLock::new(Vec::new());
/// The models Codex threads may run beyond the detected list: those of the hub's OpenAI-compatible accounts (`OPENAI_COMPAT`, `set_codex_accepts`).
static CODEX_ACCEPTS: RwLock<Vec<String>> = RwLock::new(Vec::new());
fn served(raw: &str) -> (String, String, String, Arc<Value>, Arc<Value>) {
    let accepts = ACCEPTS.read().map(|a| a.clone()).unwrap_or_default();
    let codex_accepts = CODEX_ACCEPTS.read().map(|a| a.clone()).unwrap_or_default();
    let mut parsed = serde_json::from_str::<Value>(raw).unwrap_or(Value::Null);
    let text = if (accepts.is_empty() && codex_accepts.is_empty()) || !parsed.is_object() {
        raw.to_string()
    } else {
        let mut obj = serde_json::Map::new();
        if !accepts.is_empty() { obj.insert("claude".into(), json!(accepts)); }
        if !codex_accepts.is_empty() { obj.insert("codex".into(), json!(codex_accepts)); }
        parsed["accepts"] = Value::Object(obj);
        parsed.to_string()
    };
    let all_val = all_value_of(&parsed);
    let all = all_val.to_string();
    (raw.to_string(), text, all, Arc::new(parsed), Arc::new(all_val))
}
/// The gateway accounts' models become the ones Claude threads may run beyond the detected list (`ACCEPTS`); answers whether that changed.
pub fn set_accepts(mut ids: Vec<String>) -> bool {
    ids.sort(); ids.dedup();
    { let mut a = ACCEPTS.write().unwrap_or_else(|e| e.into_inner()); if *a == ids { return false } *a = ids; }
    let mut g = LIVE.write().unwrap_or_else(|e| e.into_inner());
    let raw = g.as_ref().map(|x| x.0.clone()).unwrap_or_else(builtin);
    *g = Some(served(&raw)); true
}
/// The OpenAI-compatible accounts' models become the ones Codex threads may run beyond the detected list (`CODEX_ACCEPTS`); answers whether that changed.
pub fn set_codex_accepts(mut ids: Vec<String>) -> bool {
    ids.sort(); ids.dedup();
    { let mut a = CODEX_ACCEPTS.write().unwrap_or_else(|e| e.into_inner()); if *a == ids { return false } *a = ids; }
    let mut g = LIVE.write().unwrap_or_else(|e| e.into_inner());
    let raw = g.as_ref().map(|x| x.0.clone()).unwrap_or_else(builtin);
    *g = Some(served(&raw)); true
}
static BUILTIN_VAL: OnceLock<Arc<Value>> = OnceLock::new();
static BUILTIN_ALL_VAL: OnceLock<Arc<Value>> = OnceLock::new();
/// Whether the hub detects its agents' models (the binary's start, models_probe::start): a test hub keeps the built-in value and asks no CLI.
static DETECTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether this hub process has completed at least one live CLI probe (separate from `models.cache`'s persisted `"probed": true`).
static PROBED_HERE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn live() -> bool { DETECTS.load(std::sync::atomic::Ordering::Relaxed) }
pub fn set_detects() { DETECTS.store(true, std::sync::atomic::Ordering::Relaxed) }
pub fn probed_here() -> bool { PROBED_HERE.load(std::sync::atomic::Ordering::Relaxed) }
pub fn mark_probed() { PROBED_HERE.store(true, std::sync::atomic::Ordering::Relaxed) }
/// The info in force becomes `info`; answers whether it changed.
pub fn set_live(info: &str) -> bool {
    let mut g = LIVE.write().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().map_or(false, |(i, _, _, _, _)| i == info) { return false }
    *g = Some(served(info)); true
}

/// Agy.version: the pinned Antigravity agent.
pub const AGY_PIN: &str = "1.3.0";

pub fn about() -> Value {
    json!({
        "claude":{"cli":"","labels":{"default":"Claude Code's own default","fable":"Fable 5.1 \u{b7} claude-fable-5-1","opus":"Opus 5.5 \u{b7} claude-opus-5-5","sonnet":"Sonnet 5 \u{b7} claude-sonnet-5","haiku":"Haiku 4.5 \u{b7} claude-haiku-4-5"}},
        "codex":{"cli":"","labels":{"default":"Codex's configured default"}},
        "grok":{"cli":"","labels":{}},
        "muse":{"cli":"","labels":{}},
        "antigravity":{"cli":"","labels":{"default":"Antigravity's own default"}},
        "opencode":{"cli":"","version":"","labels":{"default":"opencode's configured default"},"error":""},
        "pi":{"cli":"","labels":{"default":"Pi's configured default"},"efforts":{"default":["off","minimal","low","medium","high"]}},
        "omp":{"cli":"","labels":{"default":"Oh My Pi's configured default"},"efforts":{"default":["off","auto","minimal","low","medium","high"]}}
    })
}

/// The info value in force (a JSON text, as the JS hub sends it): what the hub detected, else the built-in one.
pub fn info() -> String { LIVE.read().ok().and_then(|g| g.as_ref().map(|(_, i, _, _, _)| i.clone())).unwrap_or_else(builtin) }
/// Parsed `models` info value in force (cached).
pub fn info_value() -> Arc<Value> {
    if let Ok(g) = LIVE.read() {
        if let Some((_, _, _, v, _)) = g.as_ref() { return v.clone() }
    }
    BUILTIN_VAL.get_or_init(|| Arc::new(serde_json::from_str::<Value>(&builtin()).unwrap_or(Value::Null))).clone()
}
/// Parsed `models.all` value in force (cached).
pub fn all_value() -> Arc<Value> {
    if let Ok(g) = LIVE.read() {
        if let Some((_, _, _, _, a)) = g.as_ref() { return a.clone() }
    }
    BUILTIN_ALL_VAL.get_or_init(|| Arc::new(all_value_of(&info_value()))).clone()
}
/// Sanitize `model` against `provider` using the live (or built-in) models catalog.
pub fn sanitize_model_now(provider: &str, model: &str) -> String {
    sanitize_model(provider, model, Some(&info_value()))
}
/// The info for a machine whose CLIs have not been asked: Claude's aliases and nothing else.
pub fn builtin() -> String {
    json!({"claude":["fable","opus","sonnet","haiku"],"codex":[],"grok":[],"muse":[],"antigravity":[],"opencode":[],"pi":[],"omp":[],
        "agy":{"pin":AGY_PIN,"have":"","old":"","plat":true,"accts":[],"signed":[]},"about":about()}).to_string()
}

/// The `models.all` info (new, not in the JS hub): every provider's models as rows the `&` mention offers, `{provider: [{value, label, ok, why}]}`. `value` is the id the
/// `model` actions use; `ok` is false, with `why`, when the agent cannot be used now (its CLI is not installed). Claude's list is built in and always usable.
pub fn all() -> String { LIVE.read().ok().and_then(|g| g.as_ref().map(|(_, _, a, _, _)| a.clone())).unwrap_or_else(|| all_value().to_string()) }
pub fn all_value_of(models: &Value) -> Value {
    let mut out = serde_json::Map::new();
    let Some(o) = models.as_object() else { return Value::Object(out) };
    for (agent, ids) in o {
        let Some(ids) = ids.as_array() else { continue };
        let about = &models["about"][agent];
        let installed = is_installed(models, agent);
        let rows: Vec<Value> = ids.iter().filter_map(Value::as_str).map(|id| {
            let label = about["labels"][id].as_str().unwrap_or(id);
            json!({"value":id,"label":label,"ok":installed,"why":if installed { "" } else { "its CLI is not installed on this machine" }})
        }).collect();
        out.insert(agent.clone(), Value::Array(rows));
    }
    Value::Object(out)
}
pub fn all_of(models: &Value) -> String { all_value_of(models).to_string() }

/// Whether `agent` can run here (present/keys.rs `is_installed`: the one answer the picker, `&` mentions, Settings and a new thread's agent all read).
pub fn is_installed(models: &Value, agent: &str) -> bool { crate::present::keys::is_installed(models, agent) }
/// The agents found here, in the picker's order; None until the CLIs have been asked (nothing is known to be missing yet).
pub fn installed(models: &Value) -> Option<Vec<&'static str>> {
    (models["probed"] == true).then(|| crate::present::keys::AGENTS.iter().map(|a| a.0).filter(|a| is_installed(models, a)).collect())
}
/// The providers with a connected account in the accounts inventory (the setting `accounts.inventory`, the same snapshot Settings › Accounts draws): a named
/// profile whose state is connected, or the CLI's own login (`defaultLogin.<provider>.state` known).
pub fn connected(inventory: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(inventory).unwrap_or(Value::Null);
    let mut out: Vec<String> = v["profiles"].as_array().into_iter().flatten().filter(|p| p["state"] == "connected").filter_map(|p| p["provider"].as_str().map(str::to_string)).collect();
    for (k, d) in v["defaultLogin"].as_object().into_iter().flatten() { if d["state"] == "known" && !out.contains(k) { out.push(k.clone()) } }
    out
}
/// The agent a new thread (or bot) gets: `chosen` (the `agent.provider` setting; "" is Claude) when it is installed here, or as it is when nothing is known yet;
/// else the first installed agent with a connected account, else the first installed one; with none installed, `chosen` (its turn then says it is missing).
/// A machine with only Codex gets Codex, never Claude it does not have.
pub fn default_agent(chosen: &str, models: &Value, connected: &[String]) -> String {
    let Some(have) = installed(models) else { return chosen.to_string() }; // nothing known yet: the setting as it is (a stored "" stays "", M.Setting.get)
    let chosen = if chosen.is_empty() { "claude" } else { chosen };
    if have.contains(&chosen) { return chosen.to_string() }
    have.iter().find(|a| connected.iter().any(|c| c == *a)).or(have.first()).map_or(chosen.to_string(), |a| a.to_string())
}
/// default_agent for the models info in force.
pub fn default_now(chosen: &str, inventory: &str) -> String {
    default_agent(chosen, &info_value(), &connected(inventory))
}

pub use super::favorites::*;

/// Enrich persisted favorite `(provider, model)` entries against `info` for `thread.picker`.
pub fn favorite_rows(info: &Value, raw_favs: &str, cur_provider: &str, cur_model: &str) -> Vec<Value> {
    let cp = cur_provider.trim().trim_start_matches('@').to_ascii_lowercase();
    let cm = cur_model.trim();
    let info_opt = info.is_object().then_some(info);
    parse_favorites(raw_favs)
        .into_iter()
        .map(|(p, m)| {
            let note = info["about"][&p]["labels"][&m].as_str().unwrap_or("");
            let (mut ok, mut why) = crate::present::keys::agent_ok(info_opt, &p);
            if ok {
                if let Some(arr) = info.get(&p).and_then(Value::as_array) {
                    let has_catalog = arr.iter().filter_map(Value::as_str).any(|s| !s.is_empty());
                    if has_catalog && !arr.iter().filter_map(Value::as_str).any(|s| s == m) {
                        ok = false;
                        why = "not available on this machine".to_string();
                    }
                }
            }
            json!({
                "key": format!("{p}/{m}"),
                "provider": p,
                "model": m,
                "label": m,
                "note": note,
                "on": p == cp && m == cm,
                "ok": ok,
                "why": why,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    /// The JS hub's `models` info with no agent CLI installed (build/gpui/results/parity-current/recA/session-mobile.json).
    const JS: &str = r#"{"claude":["fable","opus","sonnet","haiku"],"codex":[],"grok":[],"muse":[],"antigravity":[],"opencode":[],"pi":[],"omp":[],"agy":{"pin":"1.3.0","have":"","old":"","plat":true,"accts":[],"signed":[]},"about":{"claude":{"cli":"","labels":{"default":"Claude Code's own default","fable":"Fable 5.1 · claude-fable-5-1","opus":"Opus 5.5 · claude-opus-5-5","sonnet":"Sonnet 5 · claude-sonnet-5","haiku":"Haiku 4.5 · claude-haiku-4-5"}},"codex":{"cli":"","labels":{"default":"Codex's configured default"}},"grok":{"cli":"","labels":{}},"muse":{"cli":"","labels":{}},"antigravity":{"cli":"","labels":{"default":"Antigravity's own default"}},"opencode":{"cli":"","version":"","labels":{"default":"opencode's configured default"},"error":""},"pi":{"cli":"","labels":{"default":"Pi's configured default"},"efforts":{"default":["off","minimal","low","medium","high"]}},"omp":{"cli":"","labels":{"default":"Oh My Pi's configured default"},"efforts":{"default":["off","auto","minimal","low","medium","high"]}}}}"#;
    #[test] fn models_info_is_the_js_hubs_for_a_machine_with_no_cli() { assert_eq!(super::builtin(), JS); }
    #[test] fn connected_is_what_settings_shows_connected() {
        let inv = serde_json::json!({"profiles":[{"provider":"codex","state":"connected"},{"provider":"claude","state":"expired"}],"defaultLogin":{"claude":{"state":"signed-out"},"grok":{"state":"known"}}}).to_string();
        assert_eq!(super::connected(&inv), ["codex", "grok"]);
        let info = serde_json::json!({"probed": true, "about": {"claude": {"cli": "2.1.322"}, "codex": {"cli": "codex-cli 0.169.0"}}});
        assert_eq!(super::default_agent("grok", &info, &super::connected(&inv)), "codex", "grok not installed: the installed and connected one before Claude");
        assert_eq!(super::default_agent("", &info, &[]), "claude", "Claude installed: the default stays");
    }
    #[test] fn the_picker_gets_five_claude_models() { let v: serde_json::Value = serde_json::from_str(&super::builtin()).unwrap(); assert_eq!(v["claude"].as_array().unwrap().len(), 4); assert!(v["about"]["claude"]["labels"]["default"].is_string()); }
    #[test] fn models_all_lists_claude_usable_and_other_agents_by_their_cli() {
        let v: serde_json::Value = serde_json::from_str(&super::all()).unwrap();
        assert_eq!(v["claude"][1], serde_json::json!({"value":"opus","label":"Opus 5.5 \u{b7} claude-opus-5-5","ok":true,"why":""}));
        assert_eq!(v["codex"], serde_json::json!([]), "no CLI listing: nothing to offer");
        let m = serde_json::json!({"codex":["gpt-6"],"about":{"codex":{"cli":"","labels":{}}}});
        assert_eq!(serde_json::from_str::<serde_json::Value>(&super::all_of(&m)).unwrap()["codex"][0], serde_json::json!({"value":"gpt-6","label":"gpt-6","ok":false,"why":"its CLI is not installed on this machine"}));
        let m = serde_json::json!({"codex":["gpt-6"],"about":{"codex":{"cli":"/bin/codex","labels":{"gpt-6":"GPT 6"}}}});
        assert_eq!(serde_json::from_str::<serde_json::Value>(&super::all_of(&m)).unwrap()["codex"][0]["ok"], true);
    }
    #[test] fn favorites_normalize_dedup_toggle_validate_and_enrich() {
        assert_eq!(super::norm_fav_pair(" @Claude ", " opus "), Some(("claude".into(), "opus".into())));
        assert_eq!(super::norm_fav_pair("", "opus"), None);
        assert_eq!(super::norm_fav_pair("claude", ""), None);
        assert_eq!(super::norm_fav_pair("claude/sub", "opus"), None);
        assert_eq!(super::norm_fav_pair("cl aude", "opus"), None);
        assert_eq!(super::norm_fav_pair("claude", "opus\n"), None);
        assert_eq!(super::fav_key("@Codex", "gpt-6"), Some("codex/gpt-6".into()));

        let parsed = super::parse_favorites(r#"["@Claude/opus","codex/gpt-6","claude/opus",{"provider":"@Grok","model":"grok-4"},"bad"]"#);
        assert_eq!(parsed, vec![("claude".into(), "opus".into()), ("codex".into(), "gpt-6".into()), ("grok".into(), "grok-4".into())]);
        assert_eq!(super::parse_favorites("not-json"), vec![]);
        assert_eq!(super::format_favorites(&[]), "");

        let (v1, starred1, k1) = super::toggle_favorite("", "@Claude", "opus", None).unwrap();
        assert!(starred1);
        assert_eq!(k1, vec!["claude/opus"]);
        assert_eq!(v1, r#"["claude/opus"]"#);

        let (v2, starred2, k2) = super::toggle_favorite(&v1, "codex", "gpt-6", Some(true)).unwrap();
        assert!(starred2);
        assert_eq!(k2, vec!["claude/opus", "codex/gpt-6"]);
        // idempotent re-star preserves order
        let (v2_again, s_again, k_again) = super::toggle_favorite(&v2, "claude", "opus", Some(true)).unwrap();
        assert!(s_again);
        assert_eq!(k_again, vec!["claude/opus", "codex/gpt-6"]);
        assert_eq!(v2_again, v2);

        let (v3, starred3, k3) = super::toggle_favorite(&v2, "claude", "opus", None).unwrap();
        assert!(!starred3);
        assert_eq!(k3, vec!["codex/gpt-6"]);
        let (v4, starred4, k4) = super::toggle_favorite(&v3, "codex", "gpt-6", Some(false)).unwrap();
        assert!(!starred4);
        assert!(k4.is_empty());
        assert_eq!(v4, "");

        // At the 64-favorite cap, adding a 65th returns an error instead of evicting
        let sixty_four: Vec<String> = (0..super::MAX_FAVORITES).map(|i| format!("claude/m{i}")).collect();
        let raw_64 = serde_json::to_string(&sixty_four).unwrap();
        assert!(super::favorites_value_ok(&raw_64));
        assert!(super::toggle_favorite(&raw_64, "codex", "gpt-6", Some(true)).is_err());
        assert_eq!(super::parse_favorite_keys(&raw_64).len(), super::MAX_FAVORITES);

        // Exceeding 4096 bytes returns an error and format_favorites respects the byte cap
        let long_model = "m".repeat(180);
        let long_pairs: Vec<(String, String)> = (0..22).map(|i| ("claude".into(), format!("{i:02}-{long_model}"))).collect();
        let bounded = super::format_favorites(&long_pairs);
        assert!(super::favorites_value_ok(&bounded) && bounded.len() <= super::MAX_FAVORITES_BYTES);
        assert!(super::toggle_favorite(&bounded, "claude", &format!("99-{long_model}"), Some(true)).is_err());

        assert!(super::favorites_value_ok(""));
        assert!(super::favorites_value_ok(r#"["claude/opus","codex/gpt-6"]"#));
        assert!(!super::favorites_value_ok("not-json"));
        assert!(!super::favorites_value_ok(r#"["claude/"]"#));
        assert!(!super::favorites_value_ok(r#"["/opus"]"#));
        assert!(!super::favorites_value_ok(r#"[123]"#));

        let info = serde_json::json!({"probed":true,"claude":["opus","sonnet"],"about":{"claude":{"cli":"/bin/claude","labels":{"opus":"Opus 5.5"}},"grok":{"cli":"","labels":{}}}});
        let rows = super::favorite_rows(&info, r#"["claude/opus","claude/retired","grok/grok-4"]"#, "claude", "opus");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], serde_json::json!({"key":"claude/opus","provider":"claude","model":"opus","label":"opus","note":"Opus 5.5","on":true,"ok":true,"why":""}));
        assert_eq!(rows[1]["ok"], false);
        assert_eq!(rows[1]["why"], "not available on this machine");
        assert_eq!(rows[2]["ok"], false);
        assert_eq!(rows[2]["on"], false);
        assert_eq!(rows[2]["why"], "not installed on this machine");
    }
}

/// The picker as the hub draws it (present/keys.rs) from this detection: here, not beside keys.rs, whose tests also build into the small bins without `settings`.
#[cfg(test)]
mod picker_tests {
    use crate::present::keys::{picker_with, picker_agents, AGENTS};
    use serde_json::{json, Value};
    /// 0.16.0 (the person, Ubuntu): only Codex installed and connected; the picker had Claude ticked and Codex "not installed". Detected as it is: Codex
    /// installed with its models, Claude not installed (its built-in aliases do not make it installed), and a new thread's agent is Codex.
    #[test] fn only_codex_installed_shows_codex_with_its_models_and_selects_it() {
        let cache = r#"{"models":[{"slug":"gpt-6.1-sol","visibility":"list","display_name":"GPT-6.1-Sol","supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]}]}"#;
        let f = crate::settings::models_probe::Found { codex: Some(("codex-cli 0.169.0".into(), cache.into())), ..Default::default() };
        let info: Value = serde_json::from_str(&crate::settings::models_probe::info_of(&f)).unwrap();
        let inv = json!({"profiles":[{"id":"k","provider":"codex","state":"connected","label":"alex@example.net"}]}).to_string();
        let to = crate::settings::models::default_agent("", &info, &crate::settings::models::connected(&inv));
        assert_eq!(to, "codex", "the first installed and connected agent, not Claude");
        let p = picker_with(&to, "", "", "", Some(&info));
        let row = |a: &str| p["providers"].as_array().unwrap().iter().find(|r| r["label"] == a).unwrap().clone();
        assert_eq!((row("codex")["ok"].clone(), row("codex")["on"].clone(), row("codex")["note"].clone()), (json!(true), json!(true), json!("Codex CLI")));
        assert_eq!((row("claude")["ok"].clone(), row("claude")["on"].clone(), row("claude")["note"].clone()), (json!(false), json!(false), json!("not installed")));
        for a in ["grok", "muse", "antigravity", "opencode", "pi", "omp"] { assert_eq!(row(a)["ok"], false, "{a}") }
        assert_eq!(p["models"].as_array().unwrap().iter().map(|m| m["value"].as_str().unwrap()).collect::<Vec<_>>(), ["", "gpt-6.1-sol"]);
        let agents = picker_agents(Some(&info));
        assert_eq!(agents["codex"]["ok"], true); assert_eq!(agents["codex"]["models"].as_array().unwrap().len(), 2); assert_eq!(agents["claude"]["ok"], false);
        assert_eq!(crate::settings::models::default_agent("claude", &info, &[]), "codex", "a default set to Claude it does not have: the installed one");
    }
    /// The same for each agent alone: whichever is the only one installed is the one a new thread gets and the picker offers.
    #[test] fn each_agent_alone_is_the_default_and_the_only_one_offered() {
        for (a, _) in AGENTS {
            let mut info: Value = serde_json::from_str(&crate::settings::models_probe::info_of(&Default::default())).unwrap();
            info["about"][*a]["cli"] = json!(format!("{a} 99.0.0"));
            assert_eq!(crate::settings::models::default_agent("", &info, &[]), *a);
            assert_eq!(crate::settings::models::installed(&info).unwrap(), [*a]);
            let p = picker_with(a, "", "", "", Some(&info));
            for r in p["providers"].as_array().unwrap() { assert_eq!(r["ok"] == true, r["label"] == *a, "{a}: {r}") }
        }
        let none: Value = serde_json::from_str(&crate::settings::models_probe::info_of(&Default::default())).unwrap();
        assert_eq!(crate::settings::models::default_agent("codex", &none, &[]), "codex", "nothing installed: the chosen one, whose turn says it is missing");
        let unasked: Value = serde_json::from_str(&crate::settings::models::builtin()).unwrap();
        assert_eq!(crate::settings::models::default_agent("", &unasked, &[]), "", "before detection: the setting as it is");
    }
    #[test] fn an_old_cli_is_offered_with_update_needed_and_a_newer_one_with_a_quiet_note() {
        let mut info: Value = serde_json::from_str(&crate::settings::models_probe::info_of(&crate::settings::models_probe::Found { codex: Some(("codex-cli 0.100.0".into(), String::new())), opencode: Some(("opencode v9.0.0".into(), String::new())), ..Default::default() })).unwrap();
        let p = picker_with("codex", "", "", "", Some(&info));
        let row = |p: &Value, a: &str| p["providers"].as_array().unwrap().iter().find(|r| r["label"] == a).unwrap().clone();
        assert_eq!((row(&p, "codex")["ok"].clone(), row(&p, "codex")["note"].clone()), (json!(true), json!("update needed: v0.100.0, needs ≥ v0.169.0")), "never 'not installed'");
        assert_eq!(row(&p, "opencode")["note"], "OpenCode · v9.0.0, newer than tested v2.3.0");
        assert_eq!(picker_agents(Some(&info))["codex"]["update"], "update needed: v0.100.0, needs ≥ v0.169.0"); assert_eq!(picker_agents(Some(&info))["opencode"]["update"], Value::Null);
        info["about"]["codex"]["cli"] = json!("codex-cli 0.169.0"); info["about"]["codex"]["support"] = Value::Null;
        assert_eq!(row(&picker_with("codex", "", "", "", Some(&info)), "codex")["note"], "Codex CLI");
    }
}
