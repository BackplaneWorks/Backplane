//! The settings of the registry the hub keeps or does outside its log: the Web UI's Tailscale forwarding, listening on the local network, which
//! Blender renders, a phone's mute and each shortcut. What each is now, whether a value can be taken here, and the change itself, which is always
//! the call Settings makes for the same press (`devices.page.act`, `blender.runtime`, `notify.page.act`, `keybinds.set`), never a second way in.
use super::registry::{self, BLENDER, FORWARDING, LAN};
use crate::{api::Caller, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

/// How long an accepted forwarding waits for Tailscale: Browser access may have been turned on by the same answer, and the hub looks at Tailscale
/// again a few seconds later.
const FORWARD_WAIT: Duration = Duration::from_secs(90);

fn info(hub: &Hub, key: &str) -> Value { hub.info_now()[key].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null) }
pub fn web_status(hub: &Hub) -> Value { info(hub, "web.status") }
fn listening() -> Vec<String> {
    crate::net::start::routes().map(|r| r.devices()["lan"].as_array().into_iter().flatten().filter(|x| x["listening"] == true).filter_map(|x| x["ip"].as_str().map(str::to_string)).collect()).unwrap_or_default()
}
/// This computer's local network addresses, the ones `lan.listen` takes.
pub fn lan_addresses() -> Vec<String> { crate::net::plan::lan(&crate::net::lan::interfaces()) }
pub fn phones(hub: &Hub) -> Vec<Value> { info(hub, "push.devices").as_array().cloned().unwrap_or_default() }
pub async fn shortcuts(hub: &Arc<Hub>) -> Vec<Value> {
    call(hub, "keybinds.list", json!({})).await.ok().and_then(|r| r["result"]["rows"].as_array().cloned()).unwrap_or_default().into_iter().filter(|r| r["fixed"] != true).collect()
}
async fn call(hub: &Arc<Hub>, m: &'static str, p: Value) -> Result<Value, String> {
    let h = hub.rpc_for(m).ok_or("this hub cannot do that")?;
    let r = h.call(hub, &Caller { gen: "settings".into(), client: 0 }, &json!(0), m, &p).await.into_iter().next().unwrap_or(Value::Null);
    if r["ok"] == true { Ok(r) } else { Err(r["error"].as_str().unwrap_or("this hub cannot do that").to_string()) }
}

/// What `key` is now; None when there is no such phone or shortcut (any more).
pub async fn now(hub: &Arc<Hub>, key: &str) -> Option<String> {
    match key {
        FORWARDING => return Some(if web_status(hub)["available"] == true { "on" } else { "off" }.into()),
        LAN => { let on = listening(); return Some(if on.is_empty() { "off".into() } else { on.join(", ") }) }
        BLENDER => return Some(crate::agents::blender::runtime::selection(&hub.cfg.home.join("blender"))),
        _ => {}
    }
    let (_, id, of) = registry::find(key)?;
    match of? {
        registry::Of::Phone => phones(hub).iter().find(|d| d["h"] == id).map(|d| if d["mute"] == true { "muted" } else { "hears" }.into()),
        registry::Of::Shortcut => shortcuts(hub).await.iter().find(|r| r["id"] == id).map(|r| match r["key"].as_str().unwrap_or("") { "" => "none".into(), k => k.to_string() }),
        _ => None,
    }
}
/// Its name on the card, for one of a family.
pub async fn name(hub: &Arc<Hub>, of: registry::Of, id: &str) -> Option<String> {
    match of {
        registry::Of::Phone => phones(hub).iter().find(|d| d["h"] == id).map(|d| d["name"].as_str().unwrap_or(id).to_string()),
        registry::Of::Shortcut => shortcuts(hub).await.iter().find(|r| r["id"] == id).map(|r| r["title"].as_str().unwrap_or(id).to_string()),
        registry::Of::Machine => crate::net::start::peering()?.table.with(|t| t.peer(id).filter(|p| !p.revoked).map(|p| p.name.clone())),
        registry::Of::Project => hub.model().await.projects.get(id).filter(|p| !p.removed).map(|p| p.title.clone()),
    }
}
/// Whether this hub can take the value at all, in words for whoever proposes it. Changes nothing.
pub async fn can(hub: &Arc<Hub>, key: &str, value: &str) -> Result<(), String> {
    match key {
        // (its other needs are the proposal's to check: Browser access on, and Tailscale's own answer comes when it is set up)
        FORWARDING if web_status(hub).is_null() => Err("This hub does not look after Tailscale forwarding.".into()),
        LAN if value != "off" && !lan_addresses().iter().any(|a| a == value) => Err(format!("{value} is not one of this computer's local network addresses now.")),
        k if k.starts_with("shortcut.") => set_shortcut(hub, k, value, true).await,
        _ => Ok(()),
    }
}
async fn set_shortcut(hub: &Arc<Hub>, key: &str, value: &str, check: bool) -> Result<(), String> {
    let mut p = json!({"id": key.trim_start_matches("shortcut."), "mac": cfg!(target_os = "macos")});
    match value { "default" => {} "none" => p["key"] = json!(""), k => p["key"] = json!(k) }
    if check { p["check"] = json!(true); }
    call(hub, "keybinds.set", p).await.map(|_| ())
}
/// Make the change. Forwarding is asked for and followed on its own (`forward`).
pub async fn apply(hub: &Arc<Hub>, key: &str, value: &str) -> Result<(), String> {
    if key == LAN {
        let (v, was) = (value.to_string(), listening());
        // as the page's presses do it, off the async threads' way only for the file: listening needs the runtime
        let said = |p: Option<Value>| { let e = p.and_then(|p| p["drafts"]["@lan.err"].as_str().map(str::to_string)); match e { Some(e) if e.is_empty() => Ok(()), Some(e) => Err(e), None => Err("The hub's devices are not running.".to_string()) } };
        if v != "off" && !was.contains(&v) { said(crate::present::settings::device_act("device-lan-on", &v))?; }
        for ip in was.iter().filter(|ip| **ip != v) { said(crate::present::settings::device_act("device-lan-off", ip))?; }
        return Ok(())
    }
    if key == BLENDER { return call(hub, "blender.runtime", json!({"action": "select", "runtime": value})).await.map(|_| ()) }
    if key.starts_with("shortcut.") { return set_shortcut(hub, key, value, false).await }
    if let Some((_, id, Some(registry::Of::Phone))) = registry::find(key) {
        return call(hub, "notify.page.act", json!({"action": "notify-mute", "value": format!("{id}={}", if value == "muted" { "on" } else { "off" })})).await.map(|_| ())
    }
    Err("this hub cannot do that".into())
}

/// What the wait for forwarding does next, from the web status it reads.
#[derive(Debug, PartialEq)]
pub enum Forward { Done(String), Ask(String), Wait, Stop(String) }
/// `asked`: the command given to Tailscale already, if any; `on`: Browser access is on.
pub fn forward_step(status: &Value, on: bool, asked: Option<&str>) -> Forward {
    let s = |k: &str| status[k].as_str().unwrap_or("").to_string();
    if !on { return Forward::Stop("Browser access was turned off, so forwarding was not set up.".into()) }
    if status["available"] == true { return Forward::Done(s("address")) }
    if status["operatorRequired"] == true { return Forward::Stop(format!("{} Run once in your terminal: {}", s("reason"), s("operatorCommand"))) }
    match (s("command"), asked) {
        (c, _) if c.is_empty() => Forward::Wait,
        (c, Some(a)) if c == a => Forward::Wait,
        (c, _) => Forward::Ask(c),
    }
}
/// Set up forwarding as Settings' own button does: the hub's plan for Tailscale is given back to it word for word (webprovision::request_setup), once
/// there is one. Answers with what the thread says of it.
pub async fn forward(hub: &Arc<Hub>, wait: Duration) -> Result<String, String> {
    let (end, mut asked) = (tokio::time::Instant::now() + wait, None::<String>);
    loop {
        let on = hub.setting(registry::WEB).await.as_deref() == Some("1");
        let status = web_status(hub);
        match forward_step(&status, on, asked.as_deref()) {
            Forward::Done(a) => return Ok(if a.is_empty() { "The Web UI is on your tailnet.".into() } else { format!("The Web UI is on your tailnet at {a}") }),
            Forward::Stop(why) => return Err(why),
            Forward::Ask(plan) => match crate::net::listener::webprovision::request_setup(&hub.cfg.home, &plan) {
                Ok(()) => asked = Some(plan),
                Err("setup already pending") => {} // asked for in Settings a moment ago: that one is waited for
                Err(why) => return Err(format!("Forwarding was not set up: {why}.")),
            },
            Forward::Wait => {}
        }
        if tokio::time::Instant::now() >= end {
            let why = status["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or("Tailscale did not answer in time.");
            return Err(format!("Forwarding is not set up yet. {why} Settings, Machines shows how it stands."))
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
/// `forward` on its own, its outcome said in the thread that asked.
pub fn forward_in_background(hub: &Arc<Hub>, thread: &str, ask: &str) {
    let (hub, thread, ask) = (hub.clone(), thread.to_string(), ask.to_string());
    tokio::spawn(async move {
        let (tone, text) = match forward(&hub, FORWARD_WAIT).await { Ok(t) => ("info", t), Err(t) => ("error", t) };
        let _ = hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("settings:{ask}:web"),"tone":tone,"kind":"settings","summary":text,"at":now_ms()/1000})).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn forwarding_goes_from_waiting_to_asked_to_done_and_stops_when_it_cannot() {
        let plan = json!({"command":"tailscale serve x"});
        assert_eq!(forward_step(&Value::Null, true, None), Forward::Wait, "Tailscale was not looked at yet");
        assert_eq!(forward_step(&plan, true, None), Forward::Ask("tailscale serve x".into()));
        assert_eq!(forward_step(&plan, true, Some("tailscale serve x")), Forward::Wait, "asked once");
        assert_eq!(forward_step(&plan, true, Some("an older plan")), Forward::Ask("tailscale serve x".into()));
        assert_eq!(forward_step(&json!({"available":true,"address":"https://desk.example.ts.net"}), true, None), Forward::Done("https://desk.example.ts.net".into()));
        assert!(matches!(forward_step(&plan, false, None), Forward::Stop(_)), "Browser access was turned off meanwhile");
        assert!(matches!(forward_step(&json!({"operatorRequired":true,"operatorCommand":"sudo tailscale set","reason":"Needs an operator."}), true, None), Forward::Stop(w) if w.contains("sudo tailscale set")));
    }
}
