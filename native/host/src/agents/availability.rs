//! The same evidence and alternatives for a launch refusal and a worker's provider failure.
//! Unknown readings (including an unprobed CLI) are not evidence of an outage.
use super::{account_tools::Chosen, budget, lines::s, now_s, quota, Agents};
use crate::settings::{accounts, fallback as fb, mask, models};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc};

struct Availability {
    now: u64,
    settings: BTreeMap<String, String>,
    profiles: Vec<Value>,
    logins: Value,
    models: Arc<Value>,
    policy: crate::enterprise::policy::PolicyState,
}

type Block = (String, u64);

impl Availability {
    async fn read(ag: &Agents) -> Self {
        let mut settings = ag.hub.settings_batch(
            &["fallback.outage.", "account.limit.", "account.default.", "allowance."],
            &[quota::FIVE_HOUR_KEY, quota::WEEKLY_KEY, budget::ENABLED_KEY],
        ).await;
        let (profiles, mut logins, claude, codex) = ag.accounts_snapshot().await;
        // Before the first CLI refresh the last inventory can already say signed-out.
        if let Some(raw) = ag.hub.setting("accounts.inventory").await {
            if let Ok(saved) = serde_json::from_str::<Value>(&raw) {
                for p in ["claude", "codex"] {
                    if logins[p].is_null() && !saved["defaultLogin"][p].is_null() {
                        logins[p] = saved["defaultLogin"][p].clone();
                    }
                }
            }
        }
        for (p, live) in [("claude", claude), ("codex", codex)] {
            if !live.is_null() { settings.insert(format!("allowance.{p}"), live.to_string()); }
        }
        Self { now: now_s(), settings, profiles, logins, models: models::info_value(),
               policy: crate::enterprise::policy::state_for(&ag.hub.cfg.home) }
    }

    fn get(&self, key: &str) -> &str { self.settings.get(key).map(String::as_str).unwrap_or("") }
    fn record(&self, key: &str) -> Value { serde_json::from_str(self.get(key)).unwrap_or_default() }

    fn profile(&self, provider: &str, id: &str) -> Value {
        if id.is_empty() {
            let mut own = fb::default_profile(provider, self.get(&format!("allowance.{provider}")));
            if own["allowance"]["windows"].as_array().is_none_or(Vec::is_empty) {
                if let Some(twin) = self.profiles.iter().find(|p| p["provider"] == provider && p["sameAsDefault"] == true) {
                    own["allowance"] = twin["allowance"].clone();
                }
            }
            return own
        }
        self.profiles.iter().find(|p| p["id"] == id && p["provider"] == provider).cloned().unwrap_or_default()
    }

    fn blocked(&self, provider: &str, model: &str, id: &str, epoch: u64) -> Option<Block> {
        let m = if model.is_empty() { self.models[provider][0].as_str().unwrap_or("") } else { model };
        if let Err(d) = self.policy.check_llm(provider, m, None, "") { return Some((d.message, 0)) }
        let (ok, why) = crate::present::keys::agent_ok(Some(&self.models), provider);
        if !ok { return Some((why, 0)) }
        let p = self.profile(provider, id);
        if !id.is_empty() {
            if !accounts::ready(&p, provider, epoch) && p["state"] != "unchecked" {
                return Some((accounts::unavailable(&p, epoch).into(), 0))
            }
            if !fb::profile_model(&p, model) { return Some(("Model unavailable on this account".into(), 0)) }
        } else {
            if matches!(s(&self.logins[provider], "state"), "signed-out" | "disabled" | "unauthenticated") { return Some(("Default login is signed out".into(), 0)) }
            for reason in [&why[..], s(&p["allowance"], "reason")] {
                if fb::auth_text(reason) { return Some((reason.into(), 0)) }
            }
        }
        let target = format!("{provider}/{model}");
        let effective = format!("{provider}/{m}");
        let mut keys = vec![fb::Limit::key(provider), fb::Limit::key(&target), fb::Limit::key(&effective),
                            crate::settings::provider_usage::seen_key(provider)];
        let logins = std::iter::once((id.to_string(), epoch)).chain(fb::same_logins(&self.profiles, provider, id, epoch));
        for (i, e) in logins {
            keys.extend([fb::hold_key(provider, &i, e), fb::hold_model_key(provider, &i, e, model), fb::hold_model_key(provider, &i, e, m)]);
        }
        for key in keys {
            let hold = self.record(&key);
            if !fb::hold_active(&hold, self.now) { continue }
            if hold["auth"] == true && p["allowance"]["state"] == "ok"
                && p["allowance"]["at"].as_u64().is_some_and(|at| at <= self.now && at > hold["at"].as_u64().unwrap_or(0)) {
                continue // a fresh authenticated reading after sign-in
            }
            if key.starts_with("allowance.seen.") {
                let scope = s(&hold, "scope");
                if ![provider, &target, &effective].contains(&scope) || self.settings.contains_key(&fb::Limit::key(scope)) { continue }
            }
            let why = hold["reason"].as_str().filter(|v| !v.is_empty()).unwrap_or("Provider cooldown active");
            return Some((why.into(), hold["reset"].as_u64().unwrap_or(0)))
        }
        if let Some((scope, reset)) = fb::exhausted(&p, self.now, m) {
            return Some((format!("Usage limit reached (100% of {scope})"), reset))
        }
        if fb::usage_score(&p, self.now, m) == Some(0) { return Some(("Usage limit reached (100%)".into(), 0)) }
        if budget::enabled(self.get(budget::ENABLED_KEY)) {
            let pct = |k| quota::parse_pct_stored(self.get(k));
            if let Some(b) = quota::check_snapshot(&p["allowance"], provider, m, pct(quota::FIVE_HOUR_KEY), pct(quota::WEEKLY_KEY), self.now) {
                return Some((format!("Unattended {} quota stop at {}% ({}% used)", b.window.label(), b.limit_pct, b.used_pct), b.resets_at))
            }
        }
        None
    }

    // One usable choice per provider, including a different account on the requested model.
    fn alternatives(&self, provider: &str, model: &str, id: &str) -> Vec<Value> {
        let mut out = vec![];
        for (p, ids) in self.models.as_object().into_iter().flatten() {
            let Some(ids) = ids.as_array() else { continue };
            if p != "claude" && super::providers::driver(p).is_none() { continue }
            let named = self.profiles.iter().filter(|a| a["provider"] == p.as_str() && a["state"] == "connected" && a["kind"] != crate::settings::accounts_io::GATEWAY)
                .map(|a| (s(a, "id"), a["epoch"].as_u64().unwrap_or(0)));
            let mut accounts: Vec<_> = named.collect();
            if models::is_installed(&self.models, p) || self.logins[p]["state"] == "known" {
                accounts.push(("", 0));
            }
            let choices = (p == provider).then_some(model).into_iter().chain(ids.iter().filter_map(Value::as_str));
            'models: for m in choices {
                for &(i, epoch) in &accounts {
                    if p == provider && i == id && (m == model || model.is_empty()) { continue }
                    if self.blocked(p, m, i, epoch).is_none() {
                        let mut option = json!({"provider":p,"model":m});
                        if accounts::supported(p) { option["account"] = json!(if i.is_empty() {"default"} else {i}); }
                        out.push(option);
                        break 'models
                    }
                }
            }
        }
        out
    }

    fn refusal(&self, p: &str, m: &str, id: &str, (reason, reset): Block) -> Value {
        let reason = super::rules::err_scrub(&mask::mask(&reason)).chars().take(600).collect::<String>();
        let account = if id.is_empty() { "default" } else { id };
        let alternatives = self.alternatives(p, m, id);
        let when = if reset > 0 { format!(" Reset at {reset} (Unix seconds).") } else { String::new() };
        let fallback = if alternatives.is_empty() { "No available alternative found. Check account_list and model_list before retrying.".into() }
            else { format!("Other options from current checks: {}", Value::Array(alternatives.clone())) };
        let label = if m.is_empty() { "default" } else { m };
        let error = format!("{p}/{label} (account {account}) unavailable. {}.{when} {fallback}", reason.trim_end_matches('.'));
        json!({"code":"provider_unavailable","error":error,"provider":p,"model":m,"account":account,"reason":reason,
               "resetsAt":(reset > 0).then_some(reset),"alternatives":alternatives})
    }
}

impl Agents {
    pub(super) async fn launch_check(&self, provider: &str, model: &str, chosen: Option<&Chosen>) -> Option<Value> {
        let a = Availability::read(self).await;
        let d = a.record(&format!("account.default.{provider}"));
        let (id, epoch) = chosen.map(|c| (c.id.as_str(), c.epoch)).unwrap_or((s(&d, "id"), d["epoch"].as_u64().unwrap_or(0)));
        let mut block = a.blocked(provider, model, id, epoch)?;
        // A thread-local pick cannot fix the default, and the launcher may use another provider.
        if chosen.is_none() && block.0 == accounts::SIGN_IN_CHANGED {
            block.0 = "The default account's sign-in changed. In desktop Settings → Accounts, click Use for new threads on the intended account.".into();
        }
        Some(a.refusal(provider, model, id, block))
    }

    pub(super) async fn launch_error(&self, args: &Value, provider: &str, reason: String) -> Value {
        let a = Availability::read(self).await;
        let name = s(args, "account");
        let profile = accounts::find(&a.profiles, provider, name).ok().flatten();
        let p = profile.map(|v| s(v, "provider")).unwrap_or(provider);
        let id = profile.map(|v| s(v, "id")).unwrap_or(name);
        a.refusal(p, s(args, "model"), id, (reason, 0))
    }
}

impl Agents {
    /// Only the failing provider's own error row can qualify an otherwise ordinary failed
    /// turn. Never classify assistant replies, tool output, or the launcher's prompt.
    pub(super) async fn provider_event(self: &Arc<Self>, child: &str, event: &Value) -> bool {
        let terminal = event["$"] == "TurnChanged" && event["failover"] != true;
        let mut failure = event["providerFailure"].clone();
        if failure.is_null() {
            if event["state"] != "failed" && event["kind"] != "quota" { return false }
            let w = self.world().await;
            let Some(t) = w.threads.get(child) else { return false };
            let p = &t.provider;
            let binding: Value = serde_json::from_str(&w.setting(&accounts::binding_key(child, p))).unwrap_or_default();
            let (reason, reset) = if event["kind"] == "quota" {
                let pause: Value = serde_json::from_str(&w.setting(&quota::paused_key(child))).unwrap_or_default();
                (s(event, "summary").to_string(), pause["resets_at"].as_u64().unwrap_or(0))
            } else if let Some(l) = fb::from_stderr(p, &t.model, &t.why) {
                (l.reason, l.reset)
            } else if fb::missing_text(&t.why) || ["is blocked:", "model disabled", "model is disabled", "provider is disabled",
                      "account is disabled", "account is not connected", "sign-in could not be verified", "has no runnable"]
                     .iter().any(|w| t.why.to_lowercase().contains(w)) {
                (t.why.clone(), 0)
            } else { return false };
            failure = json!({"provider":p,"model":t.model,"account":s(&binding,"id"),"reason":reason,"reset":reset});
        }
        let status = if terminal { "The worker stopped." } else if event["kind"] == "quota" {
            "The worker is paused."
        } else { "The worker is waiting for a reset and may resume automatically." };
        let mut status = status.to_string();
        if let Some(at) = failure["resumeAt"].as_u64().filter(|at| failure["reset"] != *at) {
            status.push_str(&format!(" Next retry at {at} (Unix seconds)."));
        }
        self.provider_notice(child, &failure, &status, terminal).await;
        true
    }

    /// This replaces the ordinary end report for a provider failure. A wait or switch is
    /// progress information only. The task still owes its eventual result.
    pub(crate) async fn provider_notice(self: &Arc<Self>, child: &str, failure: &Value, status: &str, terminal: bool) {
        let (by, task) = {
            let w = self.world().await;
            if let Some((by, _)) = w.launched.get(child) { (by.clone(), None) }
            else if let Some((id, k)) = w.tasks.iter().find(|(_, k)| k.child == child && !k.terminal()) {
                (k.parent.clone(), Some((id.clone(), k.clone())))
            } else { return }
        };
        if by.is_empty() || by == child { return }
        let a = Availability::read(self).await;
        let info = a.refusal(s(failure, "provider"), s(failure, "model"), s(failure, "account"),
            (s(failure, "reason").to_string(), failure["reset"].as_u64().unwrap_or(0)));
        let summary = format!("Worker {child}. {status} {}", s(&info, "error"));
        let text = if let Some((id, k)) = &task {
            if terminal {
                self.commit_events(vec![json!({"$":"TaskStateSet","task":id,"state":"failed","summary":summary,"at":now_s()})]).await;
                let text = super::tasks::note(id, &k.provider, &k.model, "failed", &summary);
                self.deliver_result(id, &by, child, &text, "provider_unavailable").await;
                return
            }
            format!("[Backplane] Delegated task {id}. {summary}")
        } else { format!("[Backplane] Launched thread {child}. {status} {}", s(&info, "error")) };
        if crate::net::far::is(&by) {
            self.send_far_report(child, &by, &text, true);
        } else {
            self.unavailable_report(child, &by, &text).await;
        }
    }

    pub(crate) async fn unavailable_report(self: &Arc<Self>, child: &str, by: &str, text: &str) {
        let to = match self.mailroom() { Some(m) => m.dest(&m.launcher(by).await).await, None => by.to_string() };
        let msg = format!("t:{child}:lr-{}", super::hub_id("r", now_s(), self.seq_n()));
        if let Err(e) = self.inbound("user", &to, &msg, text, (child.into(), "launch".into(), "provider_unavailable".into()), vec![]).await {
            eprintln!("agents: provider report for {child} to {to} failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Availability {
        Availability {
            now: 100, settings: BTreeMap::new(), profiles: vec![], logins: json!({}),
            models: Arc::new(json!({"probed":true,"claude":["opus","sonnet"],"codex":["gpt-6"],"grok":["grok-4"],
                "about":{"claude":{"cli":"1"},"codex":{"cli":"1"}}})),
            policy: crate::enterprise::policy::PolicyState::Unenrolled,
        }
    }

    #[test]
    fn exhausted_launch_account_scope_expiry_and_fallback_filtering() {
        let mut a = snapshot();
        a.profiles = vec![json!({"id":"a","epoch":2,"state":"connected","provider":"claude","sameAsDefault":true}),
                          json!({"id":"b","epoch":3,"state":"connected","provider":"claude"})];
        a.logins = json!({"codex":{"state":"signed-out"}});
        let hold = json!({"scope":"claude/opus","reset":200,"reason":"limited"}).to_string();
        a.settings.insert(fb::hold_model_key("claude","a",2,"opus"), hold);
        assert_eq!(a.blocked("claude","opus","",0), Some(("limited".into(),200)));
        assert_eq!(a.blocked("claude","sonnet","a",2), None);
        assert!(a.blocked("claude","opus","a",1).is_some());
        assert!(a.blocked("grok","grok-4","",0).is_some());
        assert_eq!(a.alternatives("claude","opus",""), vec![json!({"provider":"claude","model":"opus","account":"b"})]);
        a.now = 200;
        assert!(a.blocked("claude","opus","a",2).is_none());
        a.logins = json!({"codex":{"state":"unknown"}});
        assert!(a.blocked("codex","gpt-6","",0).is_none());
    }

    #[test]
    fn exhausted_launch_full_and_stale_windows_respect_model_and_reset() {
        let mut a = snapshot();
        a.settings.insert("allowance.claude".into(), json!({"state":"stale","at":50,"windows":[
            {"scope":"seven_day_opus","used_percent":100,"resets_at":101}]}).to_string());
        assert_eq!(a.blocked("claude","opus","",0).unwrap().1, 101);
        assert!(a.blocked("claude","sonnet","",0).is_none());
        a.now = 101;
        assert!(a.blocked("claude","opus","",0).is_none());
    }

    #[test]
    fn exhausted_launch_new_login_reading_releases_a_credentials_hold() {
        let mut a = snapshot();
        a.settings.insert(fb::hold_key("codex","",0), json!({"scope":"codex","auth":true,"at":80,"reason":"unauthenticated"}).to_string());
        assert!(a.blocked("codex","gpt-6","",0).is_some());
        a.settings.insert("allowance.codex".into(), json!({"state":"ok","at":99,"windows":[]}).to_string());
        assert!(a.blocked("codex","gpt-6","",0).is_none());
    }

    #[test]
    fn exhausted_launch_classifies_error_envelopes_only() {
        for e in [json!({"status":429}), json!({"code":"insufficient_quota"}), json!({"message":"out of capacity"}),
                  json!({"message":"credit balance is too low"}), json!({"message":"rate-limited"})] {
            let l = fb::classify("codex","x",&json!({"type":"turn.failed","error":e})).unwrap();
            assert!(!l.reason.is_empty());
            assert!(fb::classify("codex","x",&json!({"type":"assistant","message":e})).is_none());
        }
        assert!(fb::auth_failure("codex",&json!({"type":"turn.failed","error":{"status":401}})).unwrap().auth);
        assert!(fb::from_stderr("codex","x","missing credentials").unwrap().auth);
        assert!(fb::from_stderr("codex","x","request cancelled: HTTP 429").is_none());
    }
}
