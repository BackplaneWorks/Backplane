//! Clear zero-provider notification and actionable send guard across desktop, web, iOS, and Android.
//! Pure detection over `(models, accounts.inventory)` so every client renders the hub's single source of truth
//! without false positives during startup or in test fixtures before CLI detection completes.
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::Arc;

pub const INFO_KEY: &str = "provider.notice";
pub const ACCOUNTS_URL: &str = "backplane://settings/accounts";
pub const HEAD: &str = "No AI provider connected";
pub const TEXT_NONE_INSTALLED: &str = "Connect Claude, Codex, Antigravity, or another provider to start chatting.";
pub const TEXT_SIGNED_OUT: &str = "Sign in to Claude, Codex, or another provider in Settings → Accounts to start chatting.";
pub const BUTTON: &str = "Open Settings → Accounts";
pub const SEND_GUARD_ERROR: &str = "No AI provider connected yet. Open Settings → Accounts to connect Claude, Codex, Antigravity, or another provider.";
pub const SEND_GUARD_CODE: &str = "no_provider";
pub const SEND_GUARD_REMOTE_CODE: &str = "no_provider_remote";

/// Refusal copy for a send routed to a linked machine that has zero providers connected.
pub fn remote_send_guard_error(machine: &str) -> String {
    let who = if machine.trim().is_empty() { "that machine" } else { machine.trim() };
    format!(
        "No AI provider connected on {who}. Open Settings → Accounts on {who} to connect Claude, Codex, Antigravity, or another provider."
    )
}

/// RPC reply frame for a local send-guard refusal, preserving string `error` plus structured `errorCode`.
pub fn rpc_error_reply(id: &Value, why: &str) -> Value {
    json!({"t": "reply", "id": id, "ok": false, "error": why, "errorCode": SEND_GUARD_CODE})
}

/// True when a reply frame is a local zero-provider refusal from a hub.
pub fn is_local_refusal_reply(frame: &Value) -> bool {
    frame["ok"] == false
        && (frame["errorCode"].as_str() == Some(SEND_GUARD_CODE)
            || frame["error"].as_str() == Some(SEND_GUARD_ERROR))
}

/// Rewrites a forwarded destination-hub zero-provider refusal so it names `machine` instead of directing the user to local Settings.
pub fn rewrite_remote_reply(mut frame: Value, machine: &str) -> Value {
    if is_local_refusal_reply(&frame) {
        if let Some(o) = frame.as_object_mut() {
            o.insert("error".into(), json!(remote_send_guard_error(machine)));
            o.insert("errorCode".into(), json!(SEND_GUARD_REMOTE_CODE));
            if !machine.trim().is_empty() {
                o.insert("machine".into(), json!(machine.trim()));
            }
        }
    }
    frame
}

const NON_ACCOUNT_PROVIDERS: &[&str] = &["grok", "muse", "antigravity", "opencode", "pi", "omp", "deepseek"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub reason: &'static str, // "none_installed" | "signed_out"
    pub head: &'static str,
    pub text: &'static str,
    pub button: &'static str,
    pub url: &'static str,
}

impl Notice {
    pub fn json(&self) -> Value {
        json!({
            "reason": self.reason,
            "head": self.head,
            "text": self.text,
            "button": self.button,
            "url": self.url,
        })
    }
}

fn provider_usable(inv: &Value, provider: &str) -> bool {
    let profiles = inv["profiles"].as_array();
    if profiles.into_iter().flatten().any(|p| {
        p["provider"].as_str() == Some(provider)
            && matches!(p["state"].as_str(), Some("connected" | "unchecked"))
    }) {
        return true;
    }
    match inv["defaultLogin"][provider]["state"].as_str() {
        Some("signed-out") => false,
        // Not yet checked, known login, or unknown auth (e.g. API key / env var): never false-positive.
        None | Some(_) => true,
    }
}

/// Pure zero-provider check over probed `models` info and `accounts.inventory`.
pub fn check(models: &Value, inventory: &str) -> Option<Notice> {
    if models["probed"] != true {
        return None;
    }
    if NON_ACCOUNT_PROVIDERS.iter().any(|p| crate::present::keys::is_installed(models, p)) {
        return None;
    }
    let claude_cli = crate::present::keys::is_installed(models, "claude");
    let codex_cli = crate::present::keys::is_installed(models, "codex");
    if !claude_cli && !codex_cli {
        return Some(Notice {
            reason: "none_installed",
            head: HEAD,
            text: TEXT_NONE_INSTALLED,
            button: BUTTON,
            url: ACCOUNTS_URL,
        });
    }
    let inv_arc = crate::present::keys::accounts_inventory_cached(inventory);
    let inv = inv_arc.as_deref().unwrap_or(&Value::Null);
    if !inv["error"].as_str().unwrap_or("").is_empty() {
        return None;
    }
    if (claude_cli && provider_usable(inv, "claude")) || (codex_cli && provider_usable(inv, "codex")) {
        return None;
    }
    Some(Notice {
        reason: "signed_out",
        head: HEAD,
        text: TEXT_SIGNED_OUT,
        button: BUTTON,
        url: ACCOUNTS_URL,
    })
}

/// Pure JSON value for presenter `shown["noProvider"]` (Null when a provider is usable or detection has not run).
pub fn from_screen(models_raw: Option<&str>, probed_here: Option<bool>, inventory: &str) -> Value {
    if probed_here == Some(false) {
        return Value::Null;
    }
    let models = models_raw
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    check(&models, inventory).map_or(Value::Null, |n| n.json())
}

/// Same as `from_screen` when the caller already holds a parsed `models` `Value` (avoids re-parsing `models` JSON on every view update).
pub fn from_screen_value(models: &Value, probed_here: Option<bool>, inventory: &str) -> Value {
    if probed_here == Some(false) {
        return Value::Null;
    }
    check(models, inventory).map_or(Value::Null, |n| n.json())
}

/// Pure send guard predicate for testability without mutating process-global `models` state.
pub fn guard_for(models: &Value, inventory: &str, client: u64, retry: bool, has_content: bool) -> Option<&'static str> {
    if client == 0 || retry || !has_content {
        return None;
    }
    check(models, inventory).map(|_| SEND_GUARD_ERROR)
}

#[cfg(test)]
static TEST_MODELS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<usize, (u64, bool, Value)>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
static TEST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[cfg(test)]
pub struct TestOverride {
    key: usize,
    seq: u64,
}

#[cfg(test)]
impl Drop for TestOverride {
    fn drop(&mut self) {
        if let Ok(mut g) = TEST_MODELS.lock() {
            if g.get(&self.key).is_some_and(|(s, _, _)| *s == self.seq) {
                g.remove(&self.key);
            }
        }
    }
}

/// Per-hub test override for `(probed_here, models)` without mutating global `models::LIVE` or `PROBED_HERE`.
#[cfg(test)]
pub fn override_for_test(hub: &Arc<Hub>, probed_here: bool, models: Value) -> TestOverride {
    let key = Arc::as_ptr(hub) as usize;
    let seq = TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    TEST_MODELS.lock().unwrap().insert(key, (seq, probed_here, models));
    TestOverride { key, seq }
}

pub async fn for_hub(hub: &Arc<Hub>) -> Option<Notice> {
    let inventory = hub.setting("accounts.inventory").await.unwrap_or_default();
    for_hub_with_inventory(hub, &inventory)
}

/// Evaluate the provider notice using an already-fetched `accounts.inventory` value (no `model.read` lock).
pub fn for_hub_with_inventory(hub: &Arc<Hub>, inventory: &str) -> Option<Notice> {
    #[cfg(test)]
    let test_override = TEST_MODELS
        .lock()
        .unwrap()
        .get(&(Arc::as_ptr(hub) as usize))
        .map(|(_, probed, models)| (*probed, models.clone()));
    #[cfg(not(test))]
    let test_override: Option<(bool, Value)> = None;

    let (probed_here, models) = match test_override {
        Some(v) => v,
        None => (
            super::models::probed_here(),
            (*super::models::info_value()).clone(),
        ),
    };
    if !probed_here {
        return None;
    }
    check(&models, inventory)
}

pub async fn send_guard(hub: &Arc<Hub>) -> Option<&'static str> {
    for_hub(hub).await.map(|_| SEND_GUARD_ERROR)
}

pub async fn publish(hub: &Arc<Hub>) {
    let val = for_hub(hub).await.map_or_else(String::new, |n| n.json().to_string());
    let _ = hub.set_info(INFO_KEY, &val).await;
}

/// Publish the provider notice using an already-fetched `accounts.inventory` value (avoids a redundant `hub.setting()` call).
pub async fn publish_with_inventory(hub: &Arc<Hub>, inventory: &str) {
    let val = for_hub_with_inventory(hub, inventory).map_or_else(String::new, |n| n.json().to_string());
    let _ = hub.set_info(INFO_KEY, &val).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probed_with(installed: &[&str]) -> Value {
        let mut about = serde_json::Map::new();
        for (agent, _) in crate::present::keys::AGENTS {
            let cli = if installed.contains(agent) { format!("/usr/bin/{agent}") } else { String::new() };
            about.insert((*agent).to_string(), json!({"cli": cli}));
        }
        json!({"probed": true, "about": about})
    }

    #[test]
    fn other_installed_provider_or_codex_connected_stays_quiet() {
        let both = probed_with(&["claude", "codex"]);
        let inv_codex_ok = json!({
            "profiles": [{"id": "c1", "provider": "codex", "state": "connected"}],
            "defaultLogin": {"claude": {"state": "signed-out"}, "codex": {"state": "signed-out"}}
        }).to_string();
        assert_eq!(check(&both, &inv_codex_ok), None);

        for p in NON_ACCOUNT_PROVIDERS {
            let m = probed_with(&[p]);
            assert_eq!(check(&m, ""), None, "non-account provider {p} installed");
        }
    }

}
