//! Accounts: a thread may be bound to a named login ("profile") of a provider
//! (claude, codex); an empty binding is the CLI's own login and keeps every legacy session key and launch behavior. Accounts are settings
//! (`accounts.inventory`, `account.default.<provider>`, `account.thread.<thread>.<provider>`), not part of the thread's state.
//!
//! Here: the pure rules (which profile is ready, binding text, the bindings a new or forked thread freezes, the label and the unavailable reasons, who chose and what a pin
//! holds, finding an account by name), and `accounts.default` {provider, profile, epoch}: make a connected profile the default for new threads. The rest: accounts_io.rs (the
//! provider CLIs' login and identity), accounts_hub.rs (the `accounts` request), commands/plan.rs (`accounts.select`, `accounts.choose`), fallback.rs and driver.rs (running out).
use crate::{api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn supported(provider: &str) -> bool { provider == "claude" || provider == "codex" }
pub fn binding_key(thread: &str, provider: &str) -> String { format!("account.thread.{thread}.{provider}") }
/// Accounts.binding.show
pub fn binding_show(id: &str, epoch: u64) -> String { json!({"id":id,"epoch":epoch}).to_string() }
/// Tuple components have separate length prefixes; labels never enter a key (Accounts.part).
fn part(s: &str) -> String { format!("{}:{}", s.chars().count(), s) }
/// Accounts.session.key / Accounts.seen.key: the native session, and how much of the conversation the account has seen, per thread, provider, profile and epoch.
pub fn session_key(th: &str, provider: &str, id: &str, epoch: u64) -> String { format!("account.session.{}{}{}{}", part(th), part(provider), part(id), epoch) }
pub fn seen_key(th: &str, provider: &str, id: &str, epoch: u64) -> String { format!("account.seen.{}{}{}{}", part(th), part(provider), part(id), epoch) }
/// Who chose a thread's account, kept beside the binding: `{id, epoch, by, who, at}`, `by` "person", "agent" or "bot". What the person chose is the thread's pin; a failover leaves it, so
/// the pin is still what stands when the thread has moved on. A thread that has none was never chosen for: it is on its frozen default.
pub fn chosen_key(thread: &str, provider: &str) -> String { format!("account.chosen.{thread}.{provider}") }
pub fn chosen_show(id: &str, epoch: u64, by: &str, who: &str, at: u64) -> String { json!({"id":id,"epoch":epoch,"by":by,"who":who,"at":at}).to_string() }
/// The account a person's pin holds the thread to, by name, when `id`/`epoch` is another one.
pub fn pinned_to(chosen: &str, inventory: &str, id: &str, epoch: u64) -> Option<String> {
    let c: Value = serde_json::from_str(chosen).ok()?;
    if c["by"] != "person" || (c["id"].as_str() == Some(id) && c["epoch"].as_u64() == Some(epoch)) { return None }
    let pin = c["id"].as_str().unwrap_or(""); Some(label(pin, &profile(inventory, pin)))
}
pub fn pin_refusal(name: &str) -> String { format!("The person chose {name} for this thread. Only they can move it: ask them, and it goes through when their own message names the account you want.") }
/// Account.find: the account a name means: its id, its email or its label, exact and then ignoring case (`default` is the CLI's own login); of `provider` when one is named.
/// A name that fits two accounts is refused with what tells them apart.
pub fn find<'a>(profiles: &'a [Value], provider: &str, name: &str) -> Result<Option<&'a Value>, String> {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("default") { return Ok(None) }
    let xs: Vec<&Value> = profiles.iter().filter(|p| provider.is_empty() || p["provider"] == provider).collect();
    let fits = |f: &dyn Fn(&str, &str) -> bool| -> Vec<&'a Value> { xs.iter().filter(|p| ["id", "label"].iter().any(|k| f(p[*k].as_str().unwrap_or(""), name)) || f(p["identity"]["email"].as_str().unwrap_or(""), name)).map(|p| *p).collect() };
    let mut hit = fits(&|a, b| a == b);
    if hit.is_empty() { hit = fits(&|a, b| a.eq_ignore_ascii_case(b)) }
    match hit.len() {
        1 => Ok(Some(hit[0])),
        0 => Err(format!("No account is called {name}. account_list shows them.")),
        _ => Err(format!("{name} fits {} accounts: {}. Name one by its id or give the provider.", hit.len(), hit.iter().map(|p| format!("{} ({}, {})", p["label"].as_str().unwrap_or(""), p["provider"].as_str().unwrap_or(""), p["id"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("; "))),
    }
}
/// The person's own words name the account: a label, email or id, standing alone (a label "work" is not asked for by "homework").
pub fn asked_for(text: &str, p: &Value) -> bool {
    let low = text.to_lowercase();
    ["label", "id"].iter().map(|k| p[*k].as_str().unwrap_or("")).chain([p["identity"]["email"].as_str().unwrap_or("")]).filter(|n| !n.is_empty()).any(|n| {
        let n = n.to_lowercase(); let word = |c: char| c.is_alphanumeric() || c == '_';
        low.match_indices(&n).any(|(i, _)| !low[..i].chars().next_back().map_or(false, word) && !low[i + n.len()..].chars().next().map_or(false, word))
    })
}
/// Accounts.profile: the inventory's profile of that id (Null when none).
pub fn profile(inventory: &str, id: &str) -> Value {
    serde_json::from_str::<Value>(inventory).ok().and_then(|v| v["profiles"].as_array().cloned()).unwrap_or_default().into_iter().find(|p| p["id"].as_str() == Some(id)).unwrap_or(Value::Null)
}
/// Accounts.ready: the profile is the provider's, connected, and still at the epoch the caller saw.
pub fn ready(p: &Value, provider: &str, epoch: u64) -> bool { p["provider"] == provider && p["state"] == "connected" && p["epoch"].as_u64().unwrap_or(0) == epoch }
/// Accounts.label / Accounts.short
pub fn label(id: &str, p: &Value) -> String { if id.is_empty() { "Default account".into() } else { p["label"].as_str().unwrap_or("Unavailable account").to_string() } }
/// A saved binding may follow only a previous sign-in proven to have the same
/// provider account and organization. Callers match the profile ID separately.
pub fn matches_epoch(p: &Value, saved: &Value) -> bool {
    saved.is_u64() && (p["epoch"] == *saved || p["sameEpochs"].as_array().is_some_and(|a| a.contains(saved)))
}
pub const SIGN_IN_CHANGED: &str = "This account's sign-in changed. Reopen the account menu and select it again.";
/// Accounts.unavailable: why a profile cannot be chosen.
pub fn unavailable(p: &Value, epoch: u64) -> &'static str {
    let state = p["state"].as_str().unwrap_or("");
    if p["id"].as_str().unwrap_or("").is_empty() { "This saved account is no longer available. Choose another account." }
    else if state == "unchecked" { "This saved sign-in has not been checked yet. Reopen the account menu to refresh it." }
    else if state == "connecting" { "Finish this account's sign-in in Settings → Agents before selecting it." }
    else if state != "connected" { "This account is not connected. Use Status / Refresh or Connect / Login in Settings → Agents." }
    else if p["epoch"].as_u64().unwrap_or(0) != epoch { SIGN_IN_CHANGED }
    else { "The thread or account selection changed. Reopen the account menu and try again." }
}
/// Accounts.created: the bindings a new or forked thread freezes (old threads with none stay legacy). `get` reads a setting.
pub fn created(change: &Value, get: &dyn Fn(&str) -> String) -> Vec<Value> {
    let legacy = binding_show("", 0);
    let set = |k: String, v: String, at: u64| json!({"$":"SettingSet","key":k,"value":v,"at":at});
    match change["$"].as_str() {
        Some("ThreadCreated") if supported(change["provider"].as_str().unwrap_or("")) => {
            let (id, p, at) = (change["id"].as_str().unwrap_or(""), change["provider"].as_str().unwrap_or(""), change["at"].as_u64().unwrap_or(0));
            let d = get(&format!("account.default.{p}")); vec![set(binding_key(id, p), if d.is_empty() { legacy } else { d }, at)]
        }
        Some("ThreadForked") => {
            let (id, src, at) = (change["id"].as_str().unwrap_or(""), change["source"].as_str().unwrap_or(""), change["at"].as_u64().unwrap_or(0));
            ["claude", "codex"].iter().map(|p| { let b = get(&binding_key(src, p)); set(binding_key(id, p), if b.is_empty() { legacy.clone() } else { b }, at) }).collect()
        }
        _ => vec![],
    }
}

/// `accounts.default` is granted to a view session that declares `accountProfiles: 1`
/// (including GPUI). It is independent of the provider of the currently open thread.
pub struct AccountsDefault;
pub const GATE: &str = "This thread uses a named account. Use updated Backplane web or desktop to continue; your draft is preserved.";
impl RpcHandler for AccountsDefault {
    fn methods(&self) -> &'static [&'static str] { &["accounts.default"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if !super::accounts_hub::is_granted(who) { return vec![json!({"t":"reply","id":id,"ok":false,"error":GATE})] }
            // The onboarding star chooses the provider as well. Use the settings
            // writer so model invalidation and settings sync follow the usual path.
            if p["agentDefault"] == true {
                let Some(writer) = hub.rpc_for("setting.set") else {
                    return vec![json!({"t":"reply","id":id,"ok":false,"error":"Settings are unavailable."})]
                };
                let params = json!({"key":"agent.provider", "value":p["provider"], "account":p});
                return writer.call(hub, who, id, "setting.set", &params).await
            }
            vec![make_default(hub, id, p).await]
        })
    }
}
pub(super) const RECONNECT: &str = "Check and reconnect this account before making it the default.";

pub(super) async fn default_event(hub: &Hub, p: &Value, at: u64) -> Option<Value> {
    let provider = p["provider"].as_str()?;
    let prof = p["profile"].as_str().unwrap_or("");
    let epoch = p["epoch"].as_u64().unwrap_or(0);
    let inventory = hub.setting("accounts.inventory").await.unwrap_or_default();
    let valid = if prof.is_empty() { epoch == 0 } else { ready(&profile(&inventory, prof), provider, epoch) };
    if !supported(provider) || !valid { return None }
    Some(json!({"$":"SettingSet","key":format!("account.default.{provider}"),"value":binding_show(prof, epoch),"at":at}))
}

/// AccountsRpc.default.step: make a connected profile (or the CLI's own login) the default for new threads.
pub async fn make_default(hub: &Arc<Hub>, id: &Value, p: &Value) -> Value {
    let Some(event) = default_event(hub, p, now_ms() / 1000).await else {
        return json!({"t":"reply","id":id,"ok":false,"error":RECONNECT})
    };
    match hub.commit(&event).await {
        Ok(_) => json!({"t":"reply","id":id,"ok":true}), Err(e) => json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hub::Cfg, presenter::Canned};
    fn inv() -> String { json!({"version":1,"revision":1,"profiles":[{"id":"w","provider":"claude","state":"connected","epoch":3,"label":"Work"},{"id":"x","provider":"codex","state":"connecting","epoch":1,"label":"X"}]}).to_string() }
    #[test] fn an_account_is_found_by_its_id_email_or_label_and_an_unclear_name_is_refused() {
        let xs = vec![json!({"id":"w1","provider":"claude","label":"Work","identity":{"email":"me@work.com"}}), json!({"id":"c1","provider":"codex","label":"Work","identity":{"email":"me@work.com"}}), json!({"id":"p1","provider":"claude","label":"Personal","identity":{"email":"Me@Home.org"}})];
        let id = |p: &str, n: &str| find(&xs, p, n).map(|x| x.map(|v| v["id"].as_str().unwrap().to_string()));
        assert_eq!(id("", "p1").unwrap().unwrap(), "p1"); assert_eq!(id("", "personal").unwrap().unwrap(), "p1", "ignoring case"); assert_eq!(id("", "me@home.org").unwrap().unwrap(), "p1", "by email");
        assert_eq!(id("codex", "Work").unwrap().unwrap(), "c1", "the provider narrows it"); assert!(id("", "work").unwrap_err().contains("fits 2 accounts"), "the same label on two providers is not guessed at");
        assert_eq!(id("", "default").unwrap(), None); assert_eq!(id("", "").unwrap(), None); assert!(id("", "nobody").unwrap_err().contains("account_list"));
    }
    #[test] fn a_new_thread_freezes_the_default_and_a_fork_copies_its_source() {
        let get = |k: &str| match k { "account.default.claude" => binding_show("w", 3), "account.thread.src.claude" => binding_show("w", 3), _ => String::new() };
        let c = created(&json!({"$":"ThreadCreated","id":"t1","provider":"claude","at":5}), &get); assert_eq!(c.len(), 1); assert_eq!((c[0]["key"].clone(), c[0]["value"].clone()), (json!("account.thread.t1.claude"), json!(binding_show("w", 3))));
        assert_eq!(created(&json!({"$":"ThreadCreated","id":"t2","provider":"codex","at":5}), &get)[0]["value"], json!(binding_show("", 0)), "no default: legacy");
        assert!(created(&json!({"$":"ThreadCreated","id":"t3","provider":"grok","at":5}), &get).is_empty());
        let f = created(&json!({"$":"ThreadForked","id":"t4","source":"src","at":6}), &get); assert_eq!(f.len(), 2); assert_eq!(f[0]["value"], json!(binding_show("w", 3))); assert_eq!(f[1]["value"], json!(binding_show("", 0)));
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_client_without_the_accounts_capability_is_refused_as_the_js_hub_refuses_it() {
        let home = crate::plat::tmp::dir("acct2");
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let r = AccountsDefault.call(&hub, &Caller { gen: "1".into(), client: 1 }, &json!(2), "accounts.default", &json!({"provider":"claude","profile":"","epoch":0})).await.remove(0);
        assert_eq!(r["error"], GATE); assert_eq!(hub.setting("account.default.claude").await, None);
    }
    #[tokio::test(flavor = "multi_thread")] async fn only_a_connected_profile_or_the_legacy_login_becomes_the_default() {
        let home = crate::plat::tmp::dir("acct");
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        hub.commit(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv(),"at":1})).await.unwrap();
        let call = |p: Value| { let hub = hub.clone(); async move { make_default(&hub, &json!(2), &p).await } };
        let bad = "Check and reconnect this account before making it the default.";
        assert_eq!(call(json!({"provider":"claude","profile":"x","epoch":1})).await["error"], bad, "not that provider's"); assert_eq!(call(json!({"provider":"claude","profile":"w","epoch":2})).await["error"], bad, "stale epoch"); assert_eq!(call(json!({"provider":"grok","profile":"","epoch":0})).await["error"], bad);
        assert_eq!(call(json!({"provider":"claude","profile":"w","epoch":3})).await["ok"], true); assert_eq!(hub.setting("account.default.claude").await.as_deref(), Some(binding_show("w", 3).as_str()));
        assert_eq!(call(json!({"provider":"claude","profile":"","epoch":0})).await["ok"], true); assert_eq!(hub.setting("account.default.claude").await.as_deref(), Some(r#"{"id":"","epoch":0}"#), "back to the CLI's own login");
        let _ = std::fs::remove_dir_all(&home);
    }
}
