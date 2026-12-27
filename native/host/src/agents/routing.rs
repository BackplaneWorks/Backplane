//! Persistent role & stage model-routing presets (`mission.roles.default`, RFC #3187 Slice 2).
//!
//! Lets a user configure which `(provider, model, effort, account, read_only)` runs each role
//! (e.g. `orchestrator`, `architect`, `schematic_builder`, `pcb_builder`, `cad_builder`, `validator`)
//! and map lifecycle stages (`architecture`, `schematic`, `layout`, `enclosure`, `firmware`,
//! `software`, `manufacturing`) to roles. Consumed directly by `delegate_task`, `thread_launch`,
//! `orchestrator_capabilities`, and the system prompt (zero bytes when unset).
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Hub setting storing the JSON routing preset (`{ "roles": { ... }, "stage_roles": { ... } }`).
pub const SETTING_KEY: &str = "mission.roles.default";

/// Supported product/hardware lifecycle stages for automatic role routing.
pub const STAGES: [&str; 7] = [
    "architecture",
    "schematic",
    "layout",
    "enclosure",
    "firmware",
    "software",
    "manufacturing",
];

const KNOWN_PROVIDERS: [&str; 8] = [
    "claude",
    "codex",
    "antigravity",
    "grok",
    "muse",
    "opencode",
    "pi",
    "omp",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleSpec {
    pub provider: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fallback_account: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
}

fn is_false(b: &bool) -> bool { !*b }

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingPreset {
    #[serde(default)]
    pub roles: BTreeMap<String, RoleSpec>,
    #[serde(default)]
    pub stage_roles: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRoute {
    pub role: String,
    pub stage: Option<String>,
    pub spec: RoleSpec,
}

fn valid_role_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name != "auto"
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Validate and normalize a raw `mission.roles.default` JSON string (empty string clears the preset).
pub fn validate_setting(raw: &str) -> Result<Option<RoutingPreset>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut preset: RoutingPreset = serde_json::from_str(trimmed)
        .map_err(|e| format!("invalid {SETTING_KEY} JSON (expected {{\"roles\": {{...}}, \"stage_roles\": {{...}}}} without speed overrides): {e}"))?;

    if preset.roles.is_empty() && !preset.stage_roles.is_empty() {
        return Err(format!("{SETTING_KEY}: stage_roles requires at least one entry in roles"));
    }

    for (role, spec) in &mut preset.roles {
        if !valid_role_name(role) {
            return Err(format!("{SETTING_KEY}: invalid role name `{role}` (use 1-48 lowercase letters, digits, `_` or `-`; `auto` is reserved)"));
        }
        spec.provider = spec.provider.trim().to_ascii_lowercase();
        spec.model = spec.model.trim().to_string();
        spec.effort = spec.effort.trim().to_ascii_lowercase();
        spec.account = spec.account.trim().to_string();
        spec.fallback_account = spec.fallback_account.trim().to_string();
        if !KNOWN_PROVIDERS.contains(&spec.provider.as_str()) {
            return Err(format!("{SETTING_KEY}: role `{role}` has unknown provider `{}` (expected one of: {})", spec.provider, KNOWN_PROVIDERS.join(", ")));
        }
    }

    for (stage, target_role) in &preset.stage_roles {
        if !STAGES.contains(&stage.as_str()) {
            return Err(format!("{SETTING_KEY}: unknown stage `{stage}` (valid stages: {})", STAGES.join(", ")));
        }
        if !preset.roles.contains_key(target_role) {
            return Err(format!("{SETTING_KEY}: stage `{stage}` maps to undefined role `{target_role}`"));
        }
    }

    if preset.roles.is_empty() {
        return Ok(None);
    }
    Ok(Some(preset))
}

/// Parse stored `mission.roles.default` best-effort (returns `None` if empty or invalid).
pub fn parse_stored(raw: &str) -> Option<RoutingPreset> {
    validate_setting(raw).ok().flatten()
}

impl RoutingPreset {
    /// Resolve an explicit `role` (or `"auto"` / omitted + `stage`) to a `ResolvedRoute`.
    pub fn resolve(&self, role: Option<&str>, stage: Option<&str>) -> Result<Option<ResolvedRoute>, String> {
        let role_clean = role.map(str::trim).filter(|s| !s.is_empty());
        let stage_clean = stage.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());

        if let Some(st) = stage_clean.as_deref() {
            if !STAGES.contains(&st) {
                return Err(format!("unknown stage `{st}` (valid stages: {})", STAGES.join(", ")));
            }
        }

        let target_role: Option<String> = match (role_clean, stage_clean.as_deref()) {
            (Some(r), _) if !r.eq_ignore_ascii_case("auto") => Some(r.to_string()),
            (_, Some(st)) => match self.stage_roles.get(st) {
                Some(r) => Some(r.clone()),
                None => {
                    let configured: Vec<&str> = self.stage_roles.keys().map(String::as_str).collect();
                    return Err(format!(
                        "no role configured for stage `{st}` in {SETTING_KEY} (configured stages: {})",
                        if configured.is_empty() { "none".to_string() } else { configured.join(", ") }
                    ));
                }
            },
            (Some(_), None) => {
                return Err("role \"auto\" requires a `stage` argument (e.g. architecture, schematic, layout, enclosure, firmware, software, manufacturing)".into());
            }
            (None, None) => None,
        };

        let Some(role_name) = target_role else { return Ok(None) };
        let Some(spec) = self.roles.get(&role_name) else {
            let avail: Vec<&str> = self.roles.keys().map(String::as_str).collect();
            return Err(format!("unknown role `{role_name}` in {SETTING_KEY} (configured roles: {})", avail.join(", ")));
        };

        Ok(Some(ResolvedRoute { role: role_name, stage: stage_clean, spec: spec.clone() }))
    }

    /// Compact system-prompt block advertising configured roles and stage routing (empty when no roles exist).
    pub fn prompt_block(&self) -> String {
        if self.roles.is_empty() {
            return String::new();
        }
        let roles: Vec<String> = self.roles.iter().map(|(name, spec)| {
            let mut target = if spec.model.is_empty() { spec.provider.clone() } else { format!("{}/{}", spec.provider, spec.model) };
            let mut tags = Vec::new();
            if !spec.effort.is_empty() { tags.push(spec.effort.clone()); }
            if !spec.account.is_empty() { tags.push(format!("account:{}", spec.account)); }
            if spec.read_only { tags.push("read-only".into()); }
            if !tags.is_empty() { target.push_str(&format!(" ({})", tags.join(", "))); }
            format!("{name}={target}")
        }).collect();
        let stages: Vec<String> = STAGES.iter()
            .filter_map(|st| self.stage_roles.get(*st).map(|r| format!("{st}->{r}")))
            .collect();
        let stage_part = if stages.is_empty() {
            String::new()
        } else {
            format!(" Stage routing: {}.", stages.join(", "))
        };
        format!(
            "<role_routing>Configured model routing (`{SETTING_KEY}`): {}.{} Pass `role` or `stage` (with `role: \"auto\"` or omitted) to `delegate_task` / `thread_launch` to route each stage to its configured provider/model/tier automatically.</role_routing>",
            roles.join("; "),
            stage_part
        )
    }

    pub fn to_json(&self) -> Value {
        json!({
            "key": SETTING_KEY,
            "roles": self.roles,
            "stage_roles": self.stage_roles,
        })
    }
}

/// Apply optional `role` / `stage` arguments on `delegate_task` or `thread_launch` using `mission.roles.default`.
/// Explicit `provider`, `model`, `effort`, and `account` arguments always override preset defaults.
/// When neither `role` nor `stage` is given, returns `a` unchanged with `None`.
pub fn apply_to_args(raw_setting: &str, a: &Value) -> Result<(Value, Option<ResolvedRoute>), String> {
    let role = a.get("role").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let stage = a.get("stage").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    if role.is_none() && stage.is_none() {
        return Ok((a.clone(), None));
    }
    let Some(preset) = validate_setting(raw_setting)? else {
        return Err(format!("`role`/`stage` routing requested, but `{SETTING_KEY}` is not configured"));
    };
    let Some(resolved) = preset.resolve(role, stage)? else {
        return Ok((a.clone(), None));
    };

    let mut out = a.clone();
    let Some(obj) = out.as_object_mut() else {
        return Ok((out, Some(resolved)));
    };
    let blank = |k: &str, m: &serde_json::Map<String, Value>| {
        m.get(k).and_then(Value::as_str).map_or(true, |s| s.trim().is_empty())
    };
    let explicit_provider = !blank("provider", obj);
    if !explicit_provider && !resolved.spec.provider.is_empty() {
        obj.insert("provider".into(), json!(resolved.spec.provider));
    }
    if blank("model", obj) && !resolved.spec.model.is_empty() && (!explicit_provider || obj.get("provider").and_then(Value::as_str) == Some(resolved.spec.provider.as_str())) {
        obj.insert("model".into(), json!(resolved.spec.model));
    }
    if blank("effort", obj) && !resolved.spec.effort.is_empty() {
        obj.insert("effort".into(), json!(resolved.spec.effort));
    }
    if blank("account", obj) && !resolved.spec.account.is_empty() {
        obj.insert("account".into(), json!(resolved.spec.account));
    }
    Ok((out, Some(resolved)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_json() -> String {
        json!({
            "roles": {
                "orchestrator": { "provider": "claude", "model": "claude-fable-5-2", "effort": "high" },
                "schematic_builder": { "provider": "claude", "model": "claude-opus-5-6", "effort": "high" },
                "pcb_builder": { "provider": "codex", "model": "gpt-6.3-astra", "effort": "high", "account": "work" },
                "validator": { "provider": "claude", "model": "claude-fable-5-2", "effort": "high", "read_only": true }
            },
            "stage_roles": {
                "architecture": "orchestrator",
                "schematic": "schematic_builder",
                "layout": "pcb_builder",
                "enclosure": "pcb_builder"
            }
        }).to_string()
    }

    #[test]
    fn validate_accepts_valid_preset_and_rejects_bad_stage_role_provider_or_speed() {
        assert!(validate_setting("").unwrap().is_none());
        let p = validate_setting(&sample_json()).unwrap().unwrap();
        assert_eq!(p.roles.len(), 4);
        assert_eq!(p.stage_roles.get("layout").map(String::as_str), Some("pcb_builder"));
        assert!(p.roles["validator"].read_only);

        assert!(validate_setting(r#"{"roles":{"pcb":{"provider":"codex"}},"stage_roles":{"bogus":"pcb"}}"#).unwrap_err().contains("unknown stage"));
        assert!(validate_setting(r#"{"roles":{"pcb":{"provider":"codex"}},"stage_roles":{"layout":"missing"}}"#).unwrap_err().contains("undefined role"));
        assert!(validate_setting(r#"{"roles":{"auto":{"provider":"codex"}}}"#).unwrap_err().contains("invalid role name"));
        assert!(validate_setting(r#"{"roles":{"pcb":{"provider":"unknown_cli"}}}"#).unwrap_err().contains("unknown provider"));
        // Speed must not be configurable inside routing presets (remains a person setting)
        assert!(validate_setting(r#"{"roles":{"pcb":{"provider":"codex","speed":"ultrafast"}}}"#).is_err());
    }

    #[test]
    fn apply_to_args_routes_by_stage_and_role_and_respects_explicit_overrides() {
        let raw = sample_json();

        // Untouched when neither role nor stage is passed
        let plain = json!({"prompt": "hi"});
        let (out, res) = apply_to_args(&raw, &plain).unwrap();
        assert_eq!(out, plain);
        assert!(res.is_none());

        // Stage auto-routing: layout -> pcb_builder (codex / gpt-6.3-astra / high / work)
        let (out, res) = apply_to_args(&raw, &json!({"prompt": "route USB", "role": "auto", "stage": "layout"})).unwrap();
        let r = res.unwrap();
        assert_eq!(r.role, "pcb_builder");
        assert_eq!(r.stage.as_deref(), Some("layout"));
        assert_eq!(out["provider"], "codex");
        assert_eq!(out["model"], "gpt-6.3-astra");
        assert_eq!(out["effort"], "high");
        assert_eq!(out["account"], "work");

        // Stage alone without role also routes cleanly
        let (out, res) = apply_to_args(&raw, &json!({"prompt": "draw sch", "stage": "schematic"})).unwrap();
        assert_eq!(res.unwrap().role, "schematic_builder");
        assert_eq!(out["provider"], "claude");
        assert_eq!(out["model"], "claude-opus-5-6");

        // Explicit effort override wins while provider/model still fill from role
        let (out, res) = apply_to_args(&raw, &json!({"prompt": "audit", "role": "validator", "effort": "medium"})).unwrap();
        let r = res.unwrap();
        assert_eq!(r.role, "validator");
        assert!(r.spec.read_only);
        assert_eq!(out["provider"], "claude");
        assert_eq!(out["model"], "claude-fable-5-2");
        assert_eq!(out["effort"], "medium");

        // Explicit provider override does not mix incompatible preset model from another provider
        let (out, _) = apply_to_args(&raw, &json!({"prompt": "route", "stage": "layout", "provider": "claude"})).unwrap();
        assert_eq!(out["provider"], "claude");
        assert!(out.get("model").is_none());

        // Error when preset unset
        assert!(apply_to_args("", &json!({"prompt": "x", "stage": "layout"})).unwrap_err().contains(SETTING_KEY));
    }

    #[test]
    fn prompt_block_formats_roles_and_stages_compactly() {
        let p = validate_setting(&sample_json()).unwrap().unwrap();
        let block = p.prompt_block();
        assert!(block.starts_with("<role_routing>") && block.ends_with("</role_routing>"), "{block}");
        assert!(block.contains("pcb_builder=codex/gpt-6.3-astra (high, account:work)"), "{block}");
        assert!(block.contains("validator=claude/claude-fable-5-2 (high, read-only)"), "{block}");
        assert!(block.contains("layout->pcb_builder"), "{block}");
        assert_eq!(RoutingPreset::default().prompt_block(), "");
    }

    #[test]
    fn world_tracks_mission_roles_default_setting() {
        let mut w = super::super::world::World::default();
        let raw = sample_json();
        let ev = json!({"$": "SettingSet", "key": SETTING_KEY, "value": raw, "at": 1}).to_string();
        w.apply(&ev);
        assert_eq!(w.setting(SETTING_KEY), raw);
        let parsed = parse_stored(&w.setting(SETTING_KEY)).expect("preset readable from World");
        assert_eq!(parsed.resolve(None, Some("layout")).unwrap().unwrap().role, "pcb_builder");
    }
}
