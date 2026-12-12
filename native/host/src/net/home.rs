//! The home as a client draws it (docs/PHONE-DATA.md, The home; docs/remote-architecture.md section 9): where the person's uberbot and bots live,
//! seen from this hub. `{kind, id, name, online, awaySince?, queuedCount, canMoveHere, moving?}`, made from what the hub already keeps: the home's
//! place (`home.at`, net/homemove.rs; "" when it is here), the always-on Boat's link (`alwayson.boat`), whether that machine answers (`Mirrors`),
//! what waits for it (the held sends, net/farsend.rs) and a move in progress (`home.moving` on the machine coming home, the move's job on the one sending).
//! Clients decide nothing from it; they draw it.
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::Arc;

/// What the home object is made of, read from the hub (`read`), so the rules (`home_of`) are pure and tested.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Facts {
    /// `home.at`: the machine that holds the home, `{link, name, url, at}`; null when this one does
    pub at: Value,
    /// the always-on Boat's link (`alwayson.boat` `link`), "" for none
    pub boat_link: String,
    /// this machine: its id (the mesh's mid) and name
    pub me_id: String, pub me_name: String,
    /// the home machine's id, when the mesh knows it
    pub home_id: String,
    /// since when the home's link has not answered (unix ms); None while it answers
    pub away_since: Option<u64>,
    /// what this hub holds for the home's link
    pub queued: usize,
    /// a move: the machine coming home's `home.moving` (`{to, state, at, why}`), else the sending side's job (`{state, step, note}`) while it runs or failed
    pub moving: Value,
}

/// The home object from its facts.
pub fn home_of(f: &Facts) -> Value {
    let link = f.at["link"].as_str().unwrap_or("");
    let local = link.is_empty();
    let kind = if local { "local" } else if !f.boat_link.is_empty() && link == f.boat_link { "boat" } else { "peer" };
    let online = local || f.away_since.is_none();
    let moving = moving_of(&f.moving);
    let mut o = json!({
        "kind": kind,
        "id": if local { f.me_id.clone() } else { f.home_id.clone() },
        "name": if local { f.me_name.clone() } else { f.at["name"].as_str().unwrap_or("").to_string() },
        "online": online,
        "queuedCount": if local { 0 } else { f.queued },
        "canMoveHere": !local && online && moving.is_null(),
    });
    if let (false, Some(t)) = (online, f.away_since) { o["awaySince"] = json!(t); }
    if !moving.is_null() { o["moving"] = moving; }
    o
}
/// A move as the client draws it, `{to, state, step?, note?, done?, total?}`, from either side's record; null when none runs and none just failed.
fn moving_of(m: &Value) -> Value {
    let state = m["state"].as_str().unwrap_or("");
    if state != "moving" && state != "failed" { return Value::Null }
    let mut o = json!({"to": m["to"].as_str().unwrap_or(""), "state": state});
    if let Some(s) = m["step"].as_str().filter(|s| !s.is_empty()) { o["step"] = json!(s); }
    if let Some(n) = m["note"].as_str().or(m["why"].as_str()).filter(|s| !s.is_empty()) { o["note"] = json!(n); }
    if let (Some(done), Some(total)) = (m["done"].as_u64(), m["total"].as_u64().filter(|&t| t > 0)) {
        o["done"] = json!(done);
        o["total"] = json!(total);
    }
    o
}
/// Combine the persisted `home.moving` setting (`here`) with the in-memory move job (`job`) so the sending side's live `step`/`note`/`done`/`total`
/// always ride on top of `home.moving`'s `to` instead of being shadowed by it.
pub(crate) fn merge_moving(here: Option<Value>, job: Value) -> Value {
    match here {
        Some(mut h) if h["state"] == "moving" && job["state"] == "moving" => {
            if let Some(s) = job["step"].as_str().filter(|s| !s.is_empty()) { h["step"] = json!(s); }
            if let Some(n) = job["note"].as_str().filter(|s| !s.is_empty()) { h["note"] = json!(n); }
            if h["to"].as_str().unwrap_or("").is_empty() {
                if let Some(t) = job["to"].as_str().filter(|s| !s.is_empty()) { h["to"] = json!(t); }
            }
            if let (Some(done), Some(total)) = (job["done"].as_u64(), job["total"].as_u64().filter(|&t| t > 0)) {
                h["done"] = json!(done);
                h["total"] = json!(total);
            }
            h
        }
        Some(h) => h,
        None => job,
    }
}

/// This machine's name, read once (`botnet::name` runs `hostname`; the home is read every few seconds per connection).
static NAME: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
/// The facts as this hub has them now.
pub async fn read(hub: &Arc<Hub>) -> Facts {
    let at_raw = hub.setting_lean("home.at").await.unwrap_or_default();
    let boat_raw = hub.setting_lean(crate::net::alwayson::SETTING).await.unwrap_or_default();
    let moving_raw = hub.setting_lean("home.moving").await.unwrap_or_default();
    read_with_settings(hub, &at_raw, &boat_raw, &moving_raw).await
}
/// Same as `read`, using pre-fetched setting values so callers that already hold a single policy snapshot avoid repeated `state.read` locks.
pub(crate) async fn read_with_settings(hub: &Arc<Hub>, at_raw: &str, boat_raw: &str, moving_raw: &str) -> Facts {
    let at: Value = if at_raw.is_empty() { Value::Null } else { serde_json::from_str(at_raw).unwrap_or(Value::Null) };
    let link = at["link"].as_str().unwrap_or("").to_string();
    let boat: Value = if boat_raw.is_empty() { Value::Null } else { serde_json::from_str(boat_raw).unwrap_or(Value::Null) };
    let bots = crate::bots::api::of(hub);
    let me_id = bots.as_ref().map(|b| b.my_mid()).unwrap_or_default();
    let home_id = at["mid"].as_str().filter(|id| !id.is_empty()).map(str::to_string)
        .or_else(|| bots.as_ref().and_then(|b| b.mid_known(&link))).unwrap_or_default();
    let queued = if link.is_empty() { 0 } else { crate::net::farsend::global().map_or(0, |o| o.items().iter().filter(|h| h.link == link).count()) };
    let now = crate::hub::now_ms() / 1000;
    // the machine coming home says so in `home.moving`; the one sending has the live job (step, note, done, total) in `job_at(now)`
    let here: Value = if moving_raw.is_empty() { Value::Null } else { serde_json::from_str(moving_raw).unwrap_or(Value::Null) };
    let moving = merge_moving(crate::net::homemove::active_move(&here, now), crate::net::homemove::job_at(hub, now));
    Facts { away_since: if link.is_empty() { None } else { hub.mirrors().away_since(&link) }, at, boat_link: boat["link"].as_str().unwrap_or("").to_string(),
        me_id, me_name: NAME.get_or_init(crate::net::botnet::name).await.clone(), home_id, queued, moving }
}
/// The home object now (`hello.home`, `k:"home"`, `shown.home`).
/// With the Machines page's read-only mirror for a browser (`steps`, `machines`: net/machinespage.rs `mirror`), which is refused the page itself.
pub async fn now(hub: &Arc<Hub>) -> Value {
    let mut h = home_of(&read(hub).await);
    if let Some(p) = crate::net::start::peering() {
        let info = hub.info_arc();
        let pd = p.page_data();
        let rows = super::machinespage::page_now(hub, &p).await;
        let (steps, machines) = super::machinespage::mirror(&rows, &pd, info.as_ref());
        if steps.as_array().is_some_and(|a| !a.is_empty()) { h["steps"] = steps }
        if machines.as_array().is_some_and(|a| !a.is_empty()) { h["machines"] = machines }
    }
    h
}
pub(crate) async fn now_with_facts(hub: &Arc<Hub>, facts: &Facts, has_local_uber: bool, bot_name: &str, info: &Value, page_data: Option<&Value>) -> Value {
    let mut h = home_of(facts);
    if let Some(pd) = page_data {
        let rows = super::machinespage::page_now_with_uber_and_data(hub, pd, info, has_local_uber, bot_name).await;
        let (steps, machines) = super::machinespage::mirror(&rows, pd, info);
        if steps.as_array().is_some_and(|a| !a.is_empty()) { h["steps"] = steps }
        if machines.as_array().is_some_and(|a| !a.is_empty()) { h["machines"] = machines }
    }
    h
}
/// Synchronous `now_with_facts` using pre-fetched settings and an already presence-enriched `page_data` (zero `state.read`, `model.read`, or `page_data.clone()`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn now_with_facts_and_settings(
    facts: &Facts,
    has_local_uber: bool,
    bot_name: &str,
    info: &Value,
    page_data: Option<&Value>,
    home_at_raw: &str,
    stays_on: bool,
    hidden: Vec<String>,
    tools: Vec<String>,
) -> Value {
    let mut h = home_of(facts);
    if let Some(pd) = page_data {
        let rows = super::machinespage::page_now_with_presence(pd, info, has_local_uber, bot_name, home_at_raw, stays_on, hidden, tools);
        let (steps, machines) = super::machinespage::mirror(&rows, pd, info);
        if steps.as_array().is_some_and(|a| !a.is_empty()) { h["steps"] = steps }
        if machines.as_array().is_some_and(|a| !a.is_empty()) { h["machines"] = machines }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    fn peer(away: Option<u64>) -> Facts { Facts { at: json!({"link":"L1","name":"desktop","url":"https://d","at":1}), me_id: "m-here".into(), me_name: "laptop".into(), home_id: "m-desk".into(), away_since: away, ..Default::default() } }
    #[test] fn this_machine_is_the_home() {
        let h = home_of(&Facts { me_id: "m1".into(), me_name: "laptop".into(), queued: 3, away_since: Some(5), ..Default::default() });
        assert_eq!(h, json!({"kind":"local","id":"m1","name":"laptop","online":true,"queuedCount":0,"canMoveHere":false}), "here: online, nothing queued, nothing to move");
    }
    #[test] fn another_machine_holds_it_answering_or_away() {
        let h = home_of(&Facts { queued: 2, ..peer(None) });
        assert_eq!(h, json!({"kind":"peer","id":"m-desk","name":"desktop","online":true,"queuedCount":2,"canMoveHere":true}));
        let h = home_of(&Facts { queued: 2, ..peer(Some(1_700_000_000_000)) });
        assert_eq!((h["online"].clone(), h["awaySince"].clone(), h["canMoveHere"].clone()), (json!(false), json!(1_700_000_000_000u64), json!(false)), "away: no move while it does not answer");
        let h = home_of(&Facts { boat_link: "L1".into(), ..peer(None) }); assert_eq!(h["kind"], "boat", "the always-on Cloud VM's link");
    }
    #[test] fn a_move_running_or_failed_is_said_and_offers_no_other() {
        let h = home_of(&Facts { moving: json!({"to":"laptop","state":"moving","at":5}), ..peer(None) });
        assert_eq!((h["moving"].clone(), h["canMoveHere"].clone()), (json!({"to":"laptop","state":"moving"}), json!(false)));
        let h = home_of(&Facts { moving: json!({"to":"laptop","state":"failed","why":"the check failed; the home stayed"}), ..peer(None) });
        assert_eq!(h["moving"], json!({"to":"laptop","state":"failed","note":"the check failed; the home stayed"}));
        let h = home_of(&Facts { moving: json!({"state":"moving","step":"log","note":"94000 events"}), ..Default::default() });
        assert_eq!(h["moving"], json!({"to":"","state":"moving","step":"log","note":"94000 events"}), "the sending side's job");
        assert!(home_of(&Facts { moving: json!({"state":"done"}), ..peer(None) }).get("moving").is_none(), "a finished move is no move");
    }
    #[test] fn live_job_progress_merges_onto_persisted_moving_setting() {
        let here = Some(json!({"to":"bot-home","state":"moving","at":10}));
        let job = json!({"state":"moving","step":"files","note":"120 / 600 files","done":120,"total":600,"at":11});
        let merged = merge_moving(here, job);
        let h = home_of(&Facts { moving: merged, ..Default::default() });
        assert_eq!(h["moving"], json!({"to":"bot-home","state":"moving","step":"files","note":"120 / 600 files","done":120,"total":600}));
    }
}
