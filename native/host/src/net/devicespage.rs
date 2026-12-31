//! Settings → Devices on a phone (data/1 feature `devices`): `devices.page {state?}` and `devices.page.act {action, value, state?}`,
//! each answering `{rows, state}`. The rows are the desktop's (`present::settings::devices`), so the phone draws what the hub decides:
//! the address choice, the link with its QR code and short code, the local network offer, the paired devices and the open links.
//! `state` is the page's own drafts (the invitation made here, the address shown), handed to the phone and back as one opaque string,
//! so the hub keeps nothing per phone. A data/1 socket holds the hub's token or a paired device's (full access), so the invitation in it
//! is that device's own to hand on.
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::sync::Arc;

/// The drafts a state may carry (anything else in it is dropped).
const KEYS: &[&str] = &["@invite", "@pair.url", "@lan.err", "@share.err"];
/// A state string back as a session (`{"drafts": {...}}`): only the page's own drafts, strings of a bounded size.
pub fn session_of(state: &str) -> Value {
    let v: Value = serde_json::from_str(state).unwrap_or(Value::Null);
    let mut d = serde_json::Map::new();
    for k in KEYS { if let Some(x) = v[*k].as_str().filter(|x| x.len() <= 16384) { d.insert(k.to_string(), json!(x)); } }
    json!({"drafts": d})
}
fn state_of(session: &Value) -> String {
    let mut d = serde_json::Map::new();
    for k in KEYS { if let Some(x) = session["drafts"][*k].as_str().filter(|x| !x.is_empty()) { d.insert(k.to_string(), json!(x)); } }
    Value::Object(d).to_string()
}
fn devices_info(extra_info: Option<&Value>) -> Value {
    let mut info = json!({"devices": super::start::routes().map_or(Value::Null, |r| r.devices()), "shares": crate::files::share::listed_now()});
    if let Some(extra) = extra_info {
        for key in ["tailscale.serve401", "web.status"] {
            if let Some(v) = extra.get(key) {
                info[key] = v.clone();
            }
        }
    }
    info
}

/// The page for a session: `{rows, state}`.
pub fn page_with_info(session: &Value, extra_info: Option<&Value>) -> Value {
    let info = devices_info(extra_info);
    let rows = crate::statehost::policies().and_then(|p| p.with_state(|st| crate::present::settings::devices(st, session, &info))).unwrap_or_default();
    json!({"rows": rows, "state": state_of(session)})
}

/// Browser-only projection. Build rows from the device list so native approval
/// codes, invitations, action buttons and session drafts never enter the reply.
pub fn browser_page(reg: &super::pairing::Registry, current_id: &str) -> Value {
    browser_rows(&reg.list(), current_id)
}

fn browser_rows(list: &Value, current_id: &str) -> Value {
    let rows: Vec<Value> = list["devices"].as_array().into_iter().flatten()
        .filter(|d| !super::pairing::truthy(&d["revoked"]))
        .map(|d| {
            let name = d["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Paired device");
            let detail = if d["id"] == current_id { "This browser" }
                else if d["kind"] == "browser" { "Paired browser" } else { "Paired device" };
            json!({"title":name,"detail":detail})
        }).collect();
    json!({"rows":rows})
}

/// Browser access was turned off: who is waiting to pair is forgotten and every browser's connection closed (the forwarding goes with the setting:
/// listener::webprovision).
pub fn browsers_off(hub: &Hub) {
    let Some(reg) = super::start::registry(&hub.cfg.home) else { return };
    reg.browser_clear_pending();
    hub.close_clients(&reg.browser_clients());
}

async fn browser_action(hub: &Arc<Hub>, action: &str, value: &str) -> Result<(), &'static str> {
    if action == "device-web-setup" {
        return super::listener::webprovision::request_setup(&hub.cfg.home, value);
    }
    let reg = super::start::registry(&hub.cfg.home).ok_or("registry unavailable")?;
    if matches!(action, "device-machine-allow" | "device-machine-deny") {
        reg.set_browser_machine_setup(value, action == "device-machine-allow")?;
        hub.close_clients(&reg.browser_clients().into_iter().filter(|c| reg.device_of(*c).as_deref() == Some(value)).collect::<Vec<_>>());
        return Ok(())
    }
    if action == "device-web-access" {
        if !matches!(value, "0" | "1") { return Err("invalid access setting") }
        let at = crate::hub::now_ms() / 1000;
        let batch = crate::settings::set::prepare(hub, "web.enabled", value, at, &[]).await.map_err(|_| "invalid access setting")?;
        hub.commit_many(&batch).await.map_err(|_| "could not save browser access")?;
        crate::settings::set::applied(hub, &[("web.enabled".into(), value.into())]).await;
    } else if hub.setting("web.enabled").await.as_deref() != Some("1") || !reg.browser_decide(value, action == "device-web-approve") {
        return Err("browser request expired or already answered")
    }
    Ok(())
}

pub struct DevicesPage;
impl RpcHandler for DevicesPage {
    fn methods(&self) -> &'static [&'static str] { &["devices.page", "devices.page.act", "tailscale.serve.fix"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            if method == "tailscale.serve.fix" {
                let mode = s("mode");
                return vec![match super::listener::fix_serve_root_required(hub, &super::listener::Cli, &mode).await {
                    Ok(res) => json!({"t":"reply","id":id,"ok":true,"result":res}),
                    Err(msg) => json!({"t":"reply","id":id,"ok":false,"error":msg}),
                }];
            }
            let mut session = session_of(&s("state"));
            if method == "devices.page.act" {
                let action = s("action");
                if !action.starts_with("device-") { return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown action"})] }
                let (a, v) = (action.clone(), s("value"));
                if a == "device-tailscale-fix" {
                    return vec![match super::listener::fix_serve_root_required(hub, &super::listener::Cli, &v).await {
                        Ok(_) => {
                            let info2 = hub.info_now();
                            let mut reply = page_with_info(&session, Some(&info2));
                            reply["t"] = json!("reply"); reply["id"] = id.clone(); reply["ok"] = json!(true); reply
                        }
                        Err(msg) => json!({"t":"reply","id":id,"ok":false,"error":msg}),
                    }];
                }
                if matches!(a.as_str(), "device-machine-allow" | "device-machine-deny" | "device-web-setup" | "device-web-access" | "device-web-approve" | "device-web-deny") {
                    let result = browser_action(hub, &a, &v).await;
                    let info = hub.info_now();
                    return vec![match result {
                        Ok(()) => { let mut reply = page_with_info(&session, Some(&info)); reply["t"] = json!("reply"); reply["id"] = id.clone(); reply["ok"] = json!(true); reply }
                        Err(msg) => json!({"t":"reply","id":id,"ok":false,"error":msg})
                    }]
                }
                // the registry and the listener are written to disk: off the async threads
                let patch = if matches!(a.as_str(), "device-revoke" | "device-uninvite") {
                    let h = hub.clone();
                    match tokio::task::spawn_blocking(move || super::start::revoke_on(&h, &a, &v)).await.unwrap_or(Err("Could not revoke access.")) {
                        Ok(()) => Some(json!({})),
                        Err(msg) => return vec![json!({"t":"reply","id":id,"ok":false,"error":msg})],
                    }
                } else { tokio::task::spawn_blocking(move || crate::present::settings::device_act(&a, &v)).await.ok().flatten() };
                match patch { Some(patch) => crate::session::patch::merge(&mut session, &patch), None => return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown action"})] }
            }
            let mut r = json!({"t":"reply","id":id,"ok":true});
            let info = hub.info_now();
            let pg = page_with_info(&session, Some(&info));
            r["rows"] = pg["rows"].clone(); r["state"] = pg["state"].clone();
            vec![r]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_projection_contains_only_paired_names_and_status() {
        let list = json!({
            "devices":[{"id":"me","kind":"browser","name":"Work browser","login":"hidden"},
                       {"id":"revoked","name":"Old","revoked":true},{"id":"phone","name":"Phone"}],
            "invitations":[{"link":"private"}],"browserPending":[{"code":"123456"}]
        });
        assert_eq!(browser_rows(&list, "me"), json!({"rows":[
            {"title":"Work browser","detail":"This browser"},{"title":"Phone","detail":"Paired device"}
        ]}));
    }
}
