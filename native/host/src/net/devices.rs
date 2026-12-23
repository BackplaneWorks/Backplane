//! `device.register` / `device.drop`: a phone registers the push token it holds for
//! alerts, Live Activities and activity starts; the events carry the token, and no client ever gets one (the wire
//! form blanks it, `Hub::wire_item`: laws `device_token_never_sent`, `device_drop_never_sent`; any line a net route gives a
//! client goes through it too). Pure
//! rules here; the handler commits the event hub commits.
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::sync::Arc;

/// Device.char: a push token or bundle id is letters, digits and . _ : - only (APNs tokens are hex, FCM tokens
/// base64url with a colon), so neither can bend a URL or a header.
fn ch(c: char) -> bool { c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-') }
/// Device.safe: not empty, at most 512 characters, only those.
pub fn safe(s: &str) -> bool { !s.is_empty() && s.chars().count() <= 512 && s.chars().all(ch) }
// Endpoint URLs are bearer capabilities. Permit only an operator-configured
// authority and an opaque HTTPS path. No credentials, fragments or curl options.
pub fn safe_endpoint(token: &str) -> bool {
    endpoint_allowed(token, &std::env::var("BACKPLANE_UNIFIEDPUSH_HOSTS").unwrap_or_default())
}
fn endpoint_allowed(token: &str, hosts: &str) -> bool {
    let Some((authority,path)) = token.strip_prefix("https://").and_then(|s| s.split_once('/')) else { return false };
    token.len() <= 2048 && !authority.is_empty() && authority.chars().all(|c| ch(c) && c != '_')
        && hosts.split(',').any(|h| h.trim().eq_ignore_ascii_case(authority))
        && !path.is_empty() && !path.starts_with('?')
        && path.chars().all(|c| ch(c) || "/%?&=+~".contains(c))
}
#[test]
fn distributor_allowlist() {
    assert!(endpoint_allowed("https://push.example.com/topic/1?k=2", "push.example.com"));
    for value in ["http://push.example.com/topic","https://push.example.com@localhost/x","https://push.example.com/x\ny","https://localhost/t"] {
        assert!(!endpoint_allowed(value, "push.example.com"));
    }
}
fn one_of(names: &[&str], s: &str) -> bool { names.contains(&s) }
fn get<'a>(p: &'a Value, k: &str, d: &'a str) -> &'a str { p.get(k).and_then(Value::as_str).unwrap_or(d) }
/// Device.ok: a safe token and bundle, a known platform and kind, and a known APNs environment (production by default).
pub fn ok(p: &Value) -> bool {
    (safe(get(p, "token", "")) || (p["platform"] == "android" && p["kind"] == "alert" && safe_endpoint(get(p,"token","")))) && safe(get(p, "bundle", "")) && one_of(&["ios", "android"], get(p, "platform", ""))
        && one_of(&["alert", "activity", "start"], get(p, "kind", "")) && one_of(&["sandbox", "production"], get(p, "env", "production"))
}
/// Device.register's event: None for "bad device". Preserves optional display `name` (or `deviceName`) when non-empty.
pub fn registered(p: &Value, now: u64) -> Option<Value> {
    if !ok(p) { return None }
    let mut ev = json!({"$":"DeviceRegistered","token":get(p,"token",""),"platform":get(p,"platform",""),"kind":get(p,"kind",""),
        "thread":get(p,"thread",""),"env":get(p,"env","production"),"bundle":get(p,"bundle",""),"at":now});
    if safe(get(p,"installation","")) {
        ev["installation"] = json!(get(p,"installation",""));
        ev["hubKey"] = json!(get(p,"hubKey","").chars().filter(|c| !c.is_control()).take(180).collect::<String>());
    }
    let raw_name = p.get("name").or_else(|| p.get("deviceName")).and_then(Value::as_str).unwrap_or("").trim();
    if !raw_name.is_empty() {
        let clean: String = raw_name.chars().filter(|c| !c.is_control()).take(120).collect();
        if !clean.is_empty() { ev["name"] = json!(clean); }
    }
    Some(ev)
}
/// device.drop's event.
pub fn dropped(p: &Value, now: u64) -> Value { json!({"$":"DeviceDropped","token":get(p,"token",""),"at":now}) }

/// device.prefs' event: this phone's mute, by its token, and whether a Focus on it hides names (`private`, by its token and its installation). Only what is given changes;
/// neither given is the older apps' "not muted".
pub fn prefs(p: &Value, now: u64) -> Option<Value> {
    let (token, installation) = (get(p, "token", ""), get(p, "installation", ""));
    let private = p["private"].as_bool();
    if !(safe(token) || safe_endpoint(token) || (private.is_some() && safe(installation))) { return None }
    let mut ev = json!({"$":"DevicePrefs","token":token,"at":now});
    if safe(installation) { ev["installation"] = json!(installation); }
    if let Some(on) = private { ev["private"] = json!(on); }
    if private.is_none() || p["mute"].is_boolean() { ev["mute"] = json!(p["mute"] == true); }
    Some(ev)
}

pub struct Devices;
impl RpcHandler for Devices {
    fn methods(&self) -> &'static [&'static str] { &["device.register", "device.drop", "device.prefs"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let now = crate::hub::now_ms() / 1000;
            let made = match method { "device.register" => registered(p, now), "device.prefs" => prefs(p, now), _ => Some(dropped(p, now)) };
            let Some(ev) = made else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"bad device"})] };
            match hub.commit(&ev).await { Ok(_) => vec![json!({"t":"reply","id":id,"ok":true})], Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})] }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn good() -> Value { json!({"token":"ab12:CD-3_4.5","platform":"ios","kind":"alert","bundle":"dev.backplane.works","env":"sandbox","thread":"t1"}) }
    #[test] fn prefs_change_only_what_is_given() {
        assert_eq!(prefs(&json!({"token":"a","mute":true}), 1), Some(json!({"$":"DevicePrefs","token":"a","mute":true,"at":1})));
        assert_eq!(prefs(&json!({"token":"a"}), 1).unwrap()["mute"], false);
        assert_eq!(prefs(&json!({"token":"a","private":true}), 1), Some(json!({"$":"DevicePrefs","token":"a","private":true,"at":1})), "a Focus leaves the mute alone");
        assert_eq!(prefs(&json!({"installation":"i-1","private":false}), 1), Some(json!({"$":"DevicePrefs","token":"","installation":"i-1","private":false,"at":1})));
        assert_eq!((prefs(&json!({"private":true}), 1), prefs(&json!({"installation":"i-1","mute":true}), 1)), (None, None));
    }
    #[test] fn device_register_checks_every_field() {
        assert!(ok(&good()));
        let mut p = good(); p["env"] = json!("staging"); assert!(!ok(&p));
        for (k, v) in [("token", ""), ("token", "a b"), ("token", "a/b"), ("bundle", ""), ("bundle", "x;y"), ("platform", "web"), ("kind", "push"), ("platform", "")] {
            let mut p = good(); p[k] = json!(v); assert!(!ok(&p), "{k}={v:?}");
        }
        let mut p = good(); p["token"] = json!("a".repeat(513)); assert!(!ok(&p)); p["token"] = json!("a".repeat(512)); assert!(ok(&p));
        let mut p = good(); p.as_object_mut().unwrap().remove("env"); assert!(ok(&p), "production is the default");
        p["kind"] = json!("start"); assert!(ok(&p)); p["kind"] = json!("activity"); assert!(ok(&p));
    }
}
