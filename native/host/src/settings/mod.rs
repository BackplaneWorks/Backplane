//! The settings lane: `setting.set`, the telemetry choice, API keys, the secret vault and the masks that keep a stored value out of every
//! event, reply and tool answer. Registers its handlers with the hub through api.rs; the seam in main.rs is `settings::start(hub, agents)`.
//!
//! Masking is the one thing other lanes must do: `mask::events(&mut events)` before a step's events are written (Hub.step.go,
//! Secret.changes), `mask::json(&mut answer)` on every MCP answer (Mcp.masked), `mask::mask(line)` on every agent output line and every
//! line to an agent, and `secret::prompt()` / `keys::prompt(..)` in the prompt. See docs/HUB-API.md.

/// Probe both editor packages independently of the active engine. Keep filesystem
/// searches off the presenter thread and refresh after manual downloads, too.
fn hardware_snapshot(home: &std::path::Path, configured: &str) -> String {
    use crate::files::kicad::{install, project};
    use crate::update::tsci;
    let cli = project::cli_path(std::path::Path::new(""), configured);
    let managed = if configured.is_empty() && cli.is_none() { tsci::find(home) } else { None };
    let version = cli.as_deref().and_then(project::cli_version).or_else(||
        managed.as_ref()?.file_name()?.to_str().map(str::to_owned));
    let exe = cli.or_else(|| managed.as_deref().map(tsci::script));
    let blood = std::env::var_os("PATH").and_then(|dirs| {
        std::env::split_paths(&dirs).filter(|d| d.is_absolute())
            .map(|d| d.join(if cfg!(windows) { "blood-kicad-cli.exe" } else { "blood-kicad-cli" }))
            .find(|c| c.is_file())
    });
    serde_json::json!({
        "tscircuit": {"path": exe, "version": version, "installable": tsci::installable() && configured.is_empty()},
        "blood": {"version": install::blood_on_disk(home), "path": blood},
        "regular": install::legacy_on_disk(home)
    }).to_string()
}

#[test]
fn onboarding_detects_both_managed_kicad_engines_and_explicit_tsci() {
    use crate::files::kicad::install;
    let home = crate::plat::tmp::dir("onboard-tools");
    let script = home.join("tsci");
    std::fs::write(&script, b"").unwrap();
    std::fs::write(home.join("package.json"), r#"{"name":"tscircuit","version":"1.2.3"}"#).unwrap();
    for (v, exe) in [("10.99.0-bp.17.4", "kicad-cli"), ("10.99.0-bp.18.1", "blood-kicad-cli")] {
        let bin = install::parent(&home).join(v).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(exe), b"").unwrap();
    }
    let scan: serde_json::Value = serde_json::from_str(&hardware_snapshot(&home, script.to_str().unwrap())).unwrap();
    assert_eq!(scan["regular"], "10.99.0-bp.17.4");
    assert_eq!(scan["blood"]["version"], "10.99.0-bp.18.1");
    assert_eq!(scan["tscircuit"]["version"], "1.2.3");
    assert_eq!(scan["tscircuit"]["path"], script.to_str().unwrap());
}

pub mod accounts;
pub mod autopush;
pub mod browser_start;
pub mod offbranch;
pub mod alerts;
pub mod accounts_hub;
pub mod binding;
pub mod mentions;
#[cfg(test)]
mod copy_gate;
pub mod accounts_io;
pub mod accounts_phone;
pub mod accounts_people;
pub mod accounts_sync;
pub mod accounts_there;
pub mod signin_remote;
pub mod claude_usage;
pub mod diagnostics;
pub mod driver;
pub mod fab; pub mod skill_install;
pub mod order;
pub mod order_files;
pub mod order_package;
pub mod order_placed;
pub mod order_view;
pub mod fallback;
pub mod improvements;
pub mod issue_report;
pub mod diagnostics_http;
pub mod keys;
#[cfg(test)]
mod e2e;
#[cfg(test)]
mod failover_e2e;
#[cfg(test)]
mod restart_e2e;
pub mod mask;
pub mod misc;
pub mod onboard;
pub mod tools_install;
pub mod models;
pub mod model_compat;
pub mod model_find;
pub mod favorites;
pub mod models_probe;
pub mod agent_versions;
pub mod privacy;
pub mod provider_notice;
pub mod provider_usage;
pub mod usage_history;
pub mod proposal;
pub mod registry;
pub mod outside;
pub mod secret;
pub mod set;
pub mod telemetry;
pub mod telemetry_send;
pub mod telemetry_usage;
pub mod vault;
pub mod webhook;
pub mod zone;

use crate::hub::Hub;
use std::sync::Arc;

/// Opens the vault and starts the masks. Call it before agents start, so no turn resumes unmasked (a bad vault is locked, never repaired).
pub fn open(home: &std::path::Path) {
    let st = vault::open(home);
    mask::set_api_path(keys::path(home));
    let _ = diagnostics::start(home);
    if st["locked"] == true { eprintln!("vault: locked: {}", st["why"].as_str().unwrap_or("")); }
}

/// The Settings pages' status reads. The JS hub's replies to `secret.list` / `secret.set` / `secret.del` (`secrets` and `vault`, JSON texts) and to `bots.voice`
/// (`apiKeys`, `voiceKey`, ...) are FLAT: the client's Ui reads those fields from the reply itself (Sbox.reply, Voice.reply). The view's policy applies them
/// as reads (session::record_read, kinds "secret.list" and "bots.voice"); `body` is the reply without `t`, `id` and `ok`, which the policy must merge flat
/// into the reply it builds (it wraps `result` for the other kinds). A secret.set/del reply carries the same two fields as the list, so it is kind "secret.list" too.
/// A failure keeps its `error`. Values never come from the client.
pub fn read_of(method: &str, reply: &serde_json::Value) -> Option<(&'static str, bool, serde_json::Value)> {
    let kind = match method { "secret.list" | "secret.set" | "secret.del" => "secret.list", "bots.voice" => "bots.voice", _ => return None };
    if reply["t"] != "reply" { return None }
    let mut body = reply.clone();
    if let Some(o) = body.as_object_mut() { for k in ["t", "id", "ok"] { o.remove(k); } }
    Some((kind, reply["ok"].as_bool().unwrap_or(true), body))
}

#[cfg(test)]
mod read_tests {
    use super::*; use serde_json::json;
    #[test] fn a_planted_value_is_never_part_of_a_read() { let r = json!({"t":"reply","id":1,"ok":true,"secrets":"[{\"name\":\"k\"}]","vault":"{}"}); assert!(!read_of("secret.set", &r).unwrap().2.to_string().contains("value")); }
}

/// The settings' calls that act on the agents, given them: at the start, or later when the agents' own start was late (`start` had none then).
pub fn with_agents(hub: &Arc<Hub>, a: &Arc<crate::agents::Agents>) {
    hub.register_rpc(Arc::new(set::SettingSet));
    hub.register_rpc(Arc::new(secret::SecretRpc { agents: Some(a.clone()) }));
    // the OS sandbox agents start in (agents/sandbox): its calls, and what this machine can enforce, asked once now so the first page and the first launch do not wait
    hub.register_rpc(Arc::new(crate::agents::sandbox::rpc::SandboxRpc { agents: a.clone() }));
    // a test hub asks when a page or a launch needs it: hundreds of them start in one test run, and each probe starts three programs
    if !cfg!(test) { let h = hub.clone(); tokio::spawn(async move { crate::agents::sandbox::rpc::probe_and_publish(&h, false).await; }); }
}
/// Registers the handlers (after `open`).
pub fn start(hub: Arc<Hub>, agents: Option<Arc<crate::agents::Agents>>) {
    { let h = hub.clone(); tokio::spawn(async move {
        crate::files::kicad::project::set_backend(&h.setting("eda.backend").await.unwrap_or_default());
        let pairs = h.settings_with_prefix(crate::files::kicad::project::PROJECT_SETTING_PREFIX).await;
        crate::files::kicad::project::sync_project_backends(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }); }
    let weak = Arc::downgrade(&hub);
    tokio::spawn(async move {
        while let Some(hub) = weak.upgrade() {
            let projects: Vec<_> = hub.model().await.projects.iter()
                .filter(|(_, project)| !project.removed)
                .map(|(id, project)| (id.clone(), project.root.clone())).collect();
            let configured = hub.setting("tscircuit.path").await.unwrap_or_default();
            let home = hub.cfg.home.clone();
            let status = tokio::task::spawn_blocking(move || {
                let probe = |root: &str| crate::files::kicad::project::cli_status(&home, std::path::Path::new(root), &configured);
                let mut values = std::collections::BTreeMap::new();
                values.insert(String::new(), probe(""));
                for (id, root) in projects { values.insert(id, probe(&root)); }
                (serde_json::to_string(&values).unwrap_or_default(), hardware_snapshot(&home, &configured))
            }).await;
            if let Ok((status, hardware)) = status {
                hub.set_info("tscircuit.runtime", &status).await;
                if hub.info_arc()["onboard.hardware"].as_str() != Some(hardware.as_str()) {
                    hub.set_info("onboard.hardware", &hardware).await;
                    hub.bump_views();
                }
            }
            drop(hub);
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        }
    });
    match &agents { Some(a) => with_agents(&hub, a), None => { hub.register_rpc(Arc::new(set::SettingSet)); hub.register_rpc(Arc::new(secret::SecretRpc { agents: None })) } }
    hub.register_rpc(Arc::new(set::ModelsFavoriteRpc));
    hub.register_rpc(Arc::new(telemetry::TelemetryRpc));
    hub.register_rpc(Arc::new(autopush::AutoPushRpc));
    hub.register_rpc(Arc::new(browser_start::BrowserPage));
    crate::net::settings_backup::start(&hub); // the shared settings' Enterprise backup (docs/settings-backup.md)
    { let h = hub.clone(); tokio::spawn(async move { autopush::boot(&h).await; autopush::changed(&h).await }); } // #1171: an upgraded install is told once that it no longer pushes
    telemetry_send::start(&hub); // the sender: nothing runs in a build with no baked endpoint and key (docs/telemetry.md)
    hub.register_rpc(Arc::new(diagnostics::DiagnosticsRpc));
    hub.register_rpc(Arc::new(zone::ZoneRpc));
    let _desks = alerts::start(&hub);
    hub.register_rpc(Arc::new(fab::FabRpc));
    hub.register_rpc(Arc::new(order::OrderRpc));
    hub.register_rpc(Arc::new(skill_install::SkillRpc));
    hub.register_rpc(Arc::new(accounts::AccountsDefault));
    hub.register_rpc(Arc::new(privacy::PrivacyIds));
    let _accounts = accounts_hub::start(&hub, agents.clone());
    // Accounts.created for every writer: a new or forked thread freezes its account binding (settings/binding.rs)
    let bindings = binding::Bindings::new();
    hub.register_transform(bindings.clone()); hub.register_observer(bindings.clone());
    {
        let (h, b) = (hub.clone(), bindings);
        tokio::spawn(async move {
            // In main.rs, `statehost::start_with` runs right after `settings::start` + `commands::start`.
            // Wait briefly for `policy_of(&h)` to register so `Bindings::seed` reads in-memory State
            // instead of scanning all `account.thread.*` keys from archived zstd segments.
            if !cfg!(test) {
                for _ in 0..100 {
                    if crate::statehost::policy_of(&h).is_some() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            }
            b.seed(&h).await;
        });
    }
    hub.register_ticker(Arc::new(driver::ResumeTicker));
    hub.register_rpc(Arc::new(misc::SettingsMisc));
    crate::update::svc::install(&hub);
    crate::update::boathub::install(&hub);
    tools_install::repair_codex_soon(&hub);
    crate::net::alwayson::install(&hub);
    crate::net::enterprise_hub::install(&hub);
    crate::net::homemove::install(&hub);
    crate::net::presence::install(&hub);
    hub.register_rpc(Arc::new(onboard::OnboardRpc));
    #[cfg(not(test))]
    onboard::OnboardRpc::check_soon(&hub);
    hub.register_rpc(Arc::new(improvements::ImprovementsRpc));
    hub.register_http(Arc::new(diagnostics_http::DiagnosticsJson));
    if hub.rpc_for("bots.voice").is_none() { hub.register_rpc(Arc::new(keys_rpc::VoiceKeys)); }
}

/// `bots.voice` carries Settings' API keys (ops `api-add`, `api-del`) beside the voice ops. voice/session.rs registers the whole handler and calls
/// `answer` for the key ops; this one stands in on a hub started without it (tests), where the other ops answer "unknown voice request".
pub mod keys_rpc {
    use super::keys;
    use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
    use serde_json::{json, Value};
    use std::sync::Arc;
    pub struct VoiceKeys;
    impl RpcHandler for VoiceKeys {
        fn methods(&self) -> &'static [&'static str] { &["bots.voice"] }
        fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
            Box::pin(async move { vec![answer(&hub.cfg.home, id, p)] })
        }
    }
    /// VoiceJob.op for the key ops: the status goes back with the names only (never a value).
    pub fn answer(home: &std::path::Path, id: &Value, p: &Value) -> Value {
        let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let r = match s("op").as_str() {
            "api-add" => keys::add(home, &s("name"), &s("value")),
            "api-del" => keys::del(home, &s("name")),
            "status" => Ok(()),
            _ => return json!({"t":"reply","id":id,"ok":false,"error":"unknown voice request"}),
        };
        match r {
            Ok(()) => json!({"t":"reply","id":id,"ok":true,"apiKeys":keys::names_kept(home)}),
            Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e.strip_prefix("error: ").unwrap_or(&e)}),
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test] fn the_key_ops_answer_the_names_and_never_a_value() {
            let h = crate::plat::tmp::uncreated("keysrpc");
            let r = answer(&h, &json!(1), &json!({"op":"api-add","name":"OPENAI_KEY","value":"sk-secret-value-123"}));
            assert_eq!(r["ok"], true); assert_eq!(r["apiKeys"], "OPENAI_KEY"); assert!(!r.to_string().contains("sk-secret"));
            let r = answer(&h, &json!(2), &json!({"op":"api-add","name":"bad name","value":"x"})); assert_eq!(r["ok"], false); assert_eq!(r["error"], "Use the environment variable name: BAD_NAME");
            let r = answer(&h, &json!(3), &json!({"op":"api-del","name":"OPENAI_KEY"})); assert_eq!(r["apiKeys"], "");
            assert_eq!(answer(&h, &json!(4), &json!({"op":"start"}))["error"], "unknown voice request");
            let _ = std::fs::remove_dir_all(&h);
        }
    }
}

mod keybinds;
