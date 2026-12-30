//! Accounts for agents and bots: `account_list` (each account with what it has left) and the `account` argument of thread_launch, delegate_task and thread_update, by id, email or label.
//! The person's own choice stands: a thread they pinned (settings/accounts.rs `pinned_to`) is moved only when their own latest message names the account. An agent cannot write that
//! message for them: what it sends to a thread carries a `MessageFrom` that says so. Who chose is kept beside the binding and said on the timeline.
use super::{lines::s, mcp::fail, now_s, Agents};
use crate::settings::{accounts as ac, fallback as fb};
use serde_json::{json, Value};
use std::sync::Arc;

/// An account named for a new thread: the provider it is of, the binding, and what the timeline calls it.
#[derive(Debug, Clone, PartialEq)]
pub struct Chosen { pub provider: String, pub id: String, pub epoch: u64, pub label: String }

/// Model ID to evaluate holds and model-scoped allowance windows for `row_provider`:
/// uses explicit `asked_model` when given (canonicalized against `models_info` so case-sensitive hold keys match,
/// and scoped to matching provider(s) if `want_provider` is empty and `asked_model` is listed under specific
/// provider(s) in `models_info`), else `thread_model` only when `row_provider == thread_provider` so a Claude
/// thread never evaluates Codex accounts against a Claude model ID.
pub fn effective_model_for_provider(
    asked_model: &str,
    want_provider: &str,
    thread_provider: &str,
    thread_model: &str,
    row_provider: &str,
    models_info: Option<&Value>,
) -> String {
    let asked = asked_model.trim();
    let canonical_for = |provider: &str| -> Option<String> {
        models_info
            .and_then(Value::as_object)
            .and_then(|map| map.get(provider))
            .and_then(Value::as_array)
            .and_then(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .find(|id| id.eq_ignore_ascii_case(asked))
                    .map(str::to_string)
            })
    };
    if !asked.is_empty() {
        if !want_provider.is_empty() {
            return if row_provider == want_provider {
                canonical_for(row_provider).unwrap_or_else(|| asked.to_string())
            } else {
                String::new()
            };
        }
        if let Some(map) = models_info.and_then(Value::as_object) {
            let known_somewhere = map.values().any(|v| {
                v.as_array()
                    .is_some_and(|a| a.iter().filter_map(Value::as_str).any(|id| id.eq_ignore_ascii_case(asked)))
            });
            if known_somewhere {
                return canonical_for(row_provider).unwrap_or_default();
            }
        }
        asked.to_string()
    } else if row_provider == thread_provider {
        thread_model.to_string()
    } else {
        String::new()
    }
}

/// What `account_list` says of one login. `get` reads a setting. No credential or store path: label, email, plan, state and the provider's own windows.
/// `all`: every profile (a login's holds count for the others of its identity, `fb::same_logins`).
pub fn account_json(p: &Value, all: &[Value], get: &dyn Fn(&str) -> String, now: u64, model: &str, current: Option<(&str, u64)>, default: bool) -> Value {
    let (id, provider, epoch) = (p["id"].as_str().unwrap_or(""), p["provider"].as_str().unwrap_or(""), p["epoch"].as_u64().unwrap_or(0));
    let held = fb::login_held(get, all, provider, id, epoch, model, now);
    let until = |i: &str, e: u64| if fb::hold_current(get, provider, i, e, model, now) { fb::hold_until(get, provider, i, e, model) } else { 0 };
    let held_until = std::iter::once((id.to_string(), epoch)).chain(fb::same_logins(all, provider, id, epoch)).map(|(i, e)| until(&i, e)).max().unwrap_or(0);
    let windows: Vec<Value> = p["allowance"]["windows"].as_array().into_iter().flatten().map(|w| {
        let label = w["label"].as_str().filter(|l| !l.is_empty()).map(str::to_string).unwrap_or_else(|| crate::settings::accounts_phone::window_name(w));
        json!({"scope":w["scope"],"label":label,"usedPercent":w["used_percent"],"resetsAt":w["resets_at"]})
    }).collect();
    json!({"id":id,"label":p["label"].as_str().unwrap_or(if id.is_empty() { "Default account" } else { "" }),"provider":provider,"email":p["identity"]["email"],"plan":p["identity"]["plan"],"state":p["state"],
        "remainingPercent":fb::usage_score(p, now, model).map(|x| x as f64 / 1000.0),"held":held,"heldUntil":if held { held_until } else { 0 },"windows":windows,
        "current":current == Some((id, epoch)),"default":default,"sameAsDefault":p["sameAsDefault"] == true})
}

impl Agents {
    /// The accounts as they are now (the manager's snapshot; the log's copy on a hub without one).
    async fn accounts_now(&self) -> Vec<Value> { self.accounts_snapshot().await.0 }
    /// The profiles, who each provider's CLI login is (`default_login`), and their live default allowances (`claude`, `codex`).
    pub(super) async fn accounts_snapshot(&self) -> (Vec<Value>, Value, Value, Value) {
        if let Some(m) = self.accounts.get() {
            let s = m.snapshot();
            return (s["profiles"].as_array().cloned().unwrap_or_default(), s["default_login"].clone(), s["default_allowance"].clone(), s["default_allowance_codex"].clone());
        }
        let v = serde_json::from_str::<Value>(&self.hub.setting("accounts.inventory").await.unwrap_or_default()).unwrap_or(Value::Null);
        (v["profiles"].as_array().cloned().unwrap_or_default(), v["defaultLogin"].clone(), Value::Null, Value::Null)
    }
    /// Who is choosing: a bot by its name, else the agent of a thread, named by the thread.
    pub(crate) async fn chooser(&self, thread: &str) -> (String, String) {
        let w = self.world().await; let bot = w.bot(thread);
        if !bot.is_empty() { let name = w.bots.get(bot).map(|b| b.0.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| bot.to_string()); return ("bot".into(), name) }
        ("agent".into(), format!("The agent of \"{}\"", w.threads.get(thread).map(|t| t.title.clone()).unwrap_or_else(|| thread.to_string())))
    }
    /// `account` of a tool call: None when it names none. A saved sign-in not checked since the hub started is checked now, no model turn.
    pub(crate) async fn account_arg(&self, a: &Value, provider: &str) -> Result<Option<Chosen>, String> {
        let name = s(a, "account"); if name.trim().is_empty() { return Ok(None) }
        let profiles = self.accounts_now().await;
        let Some(p) = ac::find(&profiles, provider, name)? else {
            if !ac::supported(provider) { return Err("name the provider too: the default account is one per provider (claude, codex)".into()) }
            return Ok(Some(Chosen { provider: provider.to_string(), id: String::new(), epoch: 0, label: "Default account".into() }))
        };
        let (id, prov) = (p["id"].as_str().unwrap_or("").to_string(), p["provider"].as_str().unwrap_or("").to_string());
        let mut p = p.clone();
        if p["state"] == "unchecked" { if let Some(m) = self.accounts.get() { let snap = m.request(&json!({"op":"status","profile":id})).await; if let Some(x) = snap["profiles"].as_array().and_then(|v| v.iter().find(|x| x["id"] == id.as_str())) { p = x.clone() } } }
        let epoch = p["epoch"].as_u64().unwrap_or(0);
        if !ac::ready(&p, &prov, epoch) { return Err(ac::unavailable(&p, epoch).to_string()) }
        Ok(Some(Chosen { provider: prov, id, epoch, label: p["label"].as_str().unwrap_or("account").to_string() }))
    }
    /// The events a new thread's account takes: the one named, recorded with who named it, else the provider's default frozen as for any new thread.
    pub(crate) async fn thread_account(&self, launcher: &str, th: &str, provider: &str, chosen: Option<&Chosen>, at: u64) -> Vec<Value> {
        if !ac::supported(provider) { return vec![] }
        let set = |k: String, v: String| json!({"$":"SettingSet","key":k,"value":v,"at":at});
        let Some(c) = chosen else {
            let d = self.hub.setting(&format!("account.default.{provider}")).await.filter(|d| !d.is_empty()).unwrap_or_else(|| ac::binding_show("", 0));
            return vec![set(ac::binding_key(th, provider), d)]
        };
        let (by, who) = self.chooser(launcher).await;
        vec![set(ac::binding_key(th, provider), ac::binding_show(&c.id, c.epoch)), set(ac::chosen_key(th, provider), ac::chosen_show(&c.id, c.epoch, &by, &who, at)),
            json!({"$":"ActivityLogged","thread":th,"act":format!("account{at}-{th}"),"tone":"info","kind":"account","summary":format!("{who} started this thread on {}", c.label),"at":at})]
    }
    /// The newest message in `thread` that a person wrote, by the log's own record: what any thread, bot or the hub sends there carries a `MessageFrom` of another kind.
    async fn person_said(&self, thread: &str) -> String {
        let rows: Vec<_> = self.hub.page(thread, 0, 64).await.map(|p| p.rows).unwrap_or_default();
        let mut rows: Vec<_> = rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user" && r.thread == thread && r.src.is_empty()).collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.seq));
        for r in rows {
            let near = self.hub.store.range(r.seq as usize, r.seq as usize + 3).unwrap_or_default();
            let from = near.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|e| e["$"] == "MessageFrom" && e["msg"] == r.id.as_str());
            if from.map_or(true, |e| e["kind"] == "person") { return r.text }
        }
        String::new()
    }
    /// thread_update {account}: `accounts.choose`, the same step as the person's own pick, as this caller.
    pub(crate) async fn tool_update_account(&self, thread: &str, target: &str, a: &Value) -> (bool, Value) {
        let provider = { let w = self.world().await; match w.threads.get(target) { Some(t) => t.provider.clone(), None => return fail("No such thread.") } };
        if !ac::supported(&provider) { return fail(&format!("{provider} threads have no named accounts")) }
        let c = match self.account_arg(a, &provider).await { Ok(Some(c)) => c, Ok(None) => return fail("name the account"), Err(e) => return fail(&e) };
        let profiles = self.accounts_now().await; let p = profiles.iter().find(|p| p["id"] == c.id.as_str()).cloned().unwrap_or(json!({"label":"default"}));
        // the person may ask in the thread itself, or in the one that is asking on their behalf
        let asked = ac::asked_for(&self.person_said(target).await, &p) || (thread != target && ac::asked_for(&self.person_said(thread).await, &p));
        let (by, who) = self.chooser(thread).await;
        let Some(h) = self.hub.rpc_for("accounts.choose") else { return fail("accounts are not available") };
        let r = h.call(&self.hub, &crate::api::Caller { gen: "agents".into(), client: 0 }, &json!(0), "accounts.choose", &json!({"thread":target,"profile":c.id,"epoch":c.epoch,"by":by,"who":who,"asked":asked})).await.into_iter().next().unwrap_or(Value::Null);
        if r["ok"] == true { (true, json!({"threadId":target,"account":c.label,"provider":c.provider,"by":by})) } else { fail(r["error"].as_str().unwrap_or("the account could not be selected")) }
    }
    /// The tool account_list {provider?, threadId?, model?}: every login with what it has left, and which of them `threadId` (default: this thread) is on.
    pub async fn tool_accounts(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let target = if s(a, "threadId").is_empty() { thread } else { s(a, "threadId") };
        let (tprov, model) = { let w = self.world().await; w.threads.get(target).map(|t| (t.provider.clone(), t.model.clone())).unwrap_or_default() };
        let binding: Value = serde_json::from_str(&self.hub.setting(&ac::binding_key(target, &tprov)).await.unwrap_or_default()).unwrap_or(json!({"id":"","epoch":0}));
        let current = (binding["id"].as_str().unwrap_or("").to_string(), binding["epoch"].as_u64().unwrap_or(0));
        let chosen: Value = serde_json::from_str(&self.hub.setting(&ac::chosen_key(target, &tprov)).await.unwrap_or_default()).unwrap_or(Value::Null);
        let settings = self.hub.settings_batch(&["account.limit."], &["account.default.claude", "account.default.codex"]).await;
        let get = |k: &str| settings.get(k).cloned().unwrap_or_default();
        let default_for = |p: &str| serde_json::from_str::<Value>(&get(&format!("account.default.{p}"))).unwrap_or_default();
        let want = s(a, "provider"); let asked_model = s(a, "model"); let now = now_s();
        let models_info = (!asked_model.trim().is_empty()).then(crate::settings::models::info_value);
        let mut out = vec![]; let (all, logins, live_claude, live_codex) = self.accounts_snapshot().await;
        for prov in ["claude", "codex"] { // the CLI's own login first, as the menus list it
            if !want.is_empty() && want != prov { continue }
            let live = if prov == "claude" { &live_claude } else { &live_codex };
            let al: Value = if !live.is_null() { live.clone() } else { serde_json::from_str(&self.hub.setting(&format!("allowance.{prov}")).await.unwrap_or_default()).unwrap_or(Value::Null) };
            // the CLI's own login says who it is when its CLI could; with no reading of its own, an added account of the same identity has the same windows
            let al = if al["windows"].as_array().map_or(true, Vec::is_empty) {
                all.iter().find(|p| p["provider"] == prov && p["sameAsDefault"] == true).map(|p| p["allowance"].clone()).unwrap_or(al)
            } else { al };
            let who = &logins[prov];
            let state = if who["state"] == "signed-out" { "disconnected" } else { "connected" };
            let own = json!({"id":"","epoch":0,"provider":prov,"label":"Default account","state":state,"allowance":al,"identity":{"email":who["email"],"plan":who["plan"]}});
            let eff_model = effective_model_for_provider(asked_model, want, &tprov, &model, prov, models_info.as_deref());
            let mut row = account_json(&own, &all, &get, now, &eff_model, (prov == tprov).then_some(("", 0)).filter(|_| current.0.is_empty()), s(&default_for(prov), "id").is_empty());
            if who["state"] != "known" { row["whoUnknown"] = json!(who["reason"].as_str().unwrap_or(if who["state"] == "signed-out" { "the CLI is signed out" } else { "not checked yet" })) }
            out.push(row);
        }
        // the providers without accounts (Antigravity, Grok, Muse, Oh My Pi, Pi, OpenCode): their own login's reading, or that they report none, and what the hub saw (#1337)
        let others = crate::settings::provider_usage::others_of(&self.hub, now).await;
        for o in others.as_array().into_iter().flatten() {
            let prov = o["provider"].as_str().unwrap_or(""); if !want.is_empty() && want != prov { continue }
            let eff_model = effective_model_for_provider(asked_model, want, &tprov, &model, prov, models_info.as_deref());
            out.push(crate::settings::provider_usage::account_row(o, &eff_model, prov == tprov, now));
        }
        for p in all.iter() {
            let prov = p["provider"].as_str().unwrap_or(""); if !want.is_empty() && want != prov { continue }
            let on = (prov == tprov).then_some((current.0.as_str(), current.1));
            let d = default_for(prov);
            let named = d["id"] == p["id"];
            let default = named && d["epoch"] == p["epoch"];
            let eff_model = effective_model_for_provider(asked_model, want, &tprov, &model, prov, models_info.as_deref());
            let mut row = account_json(p, &all, &get, now, &eff_model, on, default);
            if named && !default { row["defaultStale"] = json!(true) }
            out.push(row);
        }
        (true, json!({"accounts":out,"threadId":target,"pinnedByPerson":chosen["by"] == "person"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_model_for_provider_prevents_cross_provider_leak() {
        let info = json!({
            "claude": ["claude-opus-5-6", "claude-sonnet-5-6"],
            "codex": ["gpt-6.3-astra"],
        });
        // Without explicit model: caller thread model only applies to its own provider
        assert_eq!(effective_model_for_provider("", "", "claude", "claude-opus-5-6", "claude", Some(&info)), "claude-opus-5-6");
        assert_eq!(effective_model_for_provider("", "", "claude", "claude-opus-5-6", "codex", Some(&info)), "");
        // Explicit provider + model applies to the queried provider and canonicalizes known IDs
        assert_eq!(effective_model_for_provider("gpt-6.3-astra", "codex", "claude", "claude-opus-5-6", "codex", Some(&info)), "gpt-6.3-astra");
        assert_eq!(effective_model_for_provider("  GPT-6.3-ASTRA  ", "codex", "claude", "claude-opus-5-6", "codex", Some(&info)), "gpt-6.3-astra");
        // Explicit known model without provider filter only applies to the owning provider (canonicalized)
        assert_eq!(effective_model_for_provider("GPT-6.3-ASTRA", "", "claude", "claude-opus-5-6", "codex", Some(&info)), "gpt-6.3-astra");
        assert_eq!(effective_model_for_provider("GPT-6.3-ASTRA", "", "claude", "claude-opus-5-6", "claude", Some(&info)), "");
        // Unknown/custom model without provider filter passes through
        assert_eq!(effective_model_for_provider("custom-model", "", "claude", "claude-opus-5-6", "codex", Some(&info)), "custom-model");
    }
}

